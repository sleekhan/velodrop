//! VeloDrop CLI — the piece the native GUIs and shell extensions drive.
//!
//! ```text
//! velodrop daemon start|stop|status   background receiver + mDNS discovery (foreground: `daemon --run`)
//! velodrop send <peer|ip[:port]> <file|dir...>   send to a device or directly to an address
//! velodrop receive [--auto-accept]     foreground receiver with an interactive prompt
//! velodrop peers [--timeout N]         list devices found via mDNS
//! velodrop pending                     list transfers waiting for approval
//! velodrop approve <id> | reject <id>  answer a pending transfer (same file the GUI writes)
//! velodrop config [--name X] [--dir D] [--port N] [--auto-accept|--no-auto-accept]
//! velodrop shell-install|shell-uninstall   Finder Sync / Explorer context menu
//! velodrop open-send <paths...>        open the native GUI with files pre-selected (Explorer verb)
//! ```

mod daemon;
mod shell;

use std::io::{BufRead, Read, Write};
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use velodrop_core::config::{velodrop_home, AppConfig};
use velodrop_core::discovery;
use velodrop_core::error::{Error, Result};
use velodrop_core::protocol::{new_transfer_id, Offer, DEFAULT_PORT};
use velodrop_core::state;
use velodrop_core::transfer::{send_files, send_text, serve_listener, Approver, SharedProgress};

const HELP: &str = "\
VeloDrop — send files to nearby Macs and Windows PCs on your LAN

Usage:
  velodrop daemon start|stop|status [--run]
  velodrop send [--pin PIN] <peer-name|ip[:port]> <file-or-dir...>
  velodrop send-text [--pin PIN] <peer-name|ip[:port]> <text... | ->
  velodrop receive [--auto-accept] [--output DIR]
  velodrop peers [--timeout SECONDS]
  velodrop pending
  velodrop approve <id> | reject <id>
  velodrop config [--name NAME] [--dir DIR] [--port N] [--auto-accept|--no-auto-accept]
  velodrop shell-install | shell-uninstall
  velodrop update [--check]          check for / install the latest GitHub release
  velodrop open                      open the received-files folder
  velodrop open-send <paths...>
  velodrop status

State lives in ~/.velodrop (override with VELODROP_HOME).";

struct InteractiveApprover {
    auto_accept: bool,
    expected_pin: Option<String>,
}
impl Approver for InteractiveApprover {
    fn approve(&mut self, offer: &Offer, from: &str) -> bool {
        println!(
            "\nIncoming from {} ({}, {}):",
            offer.device_name,
            from,
            offer.os
        );
        if let Some(text) = &offer.text {
            println!("  [text] ({} bytes): {}", text.len(), text.trim());
        }
        for f in &offer.files {
            println!("  {}  ({} bytes)", f.rel_path, f.size);
        }
        if let Some(expected) = &self.expected_pin {
            if offer.pin.as_deref() != Some(expected.as_str()) {
                println!("PIN mismatch — rejecting transfer");
                return false;
            }
            println!("PIN OK");
        }
        if self.auto_accept {
            println!("auto-accepting (--auto-accept)");
            return true;
        }
        print!("Accept? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).is_err() {
            return false;
        }
        matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    }
}

fn resolve_target(target: &str, home: &Path, config: &AppConfig) -> Result<SocketAddr> {
    // 1) explicit ip[:port] or host:port
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(mut addrs) = target.to_socket_addrs() {
        if let Some(a) = addrs.next() {
            // Bare IP without a port: to_socket_addrs needs a port, so this
            // only succeeds for "host:port" forms.
            return Ok(a);
        }
    }
    if target.parse::<std::net::IpAddr>().is_ok() {
        return Ok(SocketAddr::new(target.parse().unwrap(), config.port));
    }
    // 2) peer name from the daemon's peers.json (fast path)
    for peer in state::read_peers(home) {
        if peer.name.eq_ignore_ascii_case(target) {
            if let Some(ip) = peer.addrs.first() {
                if let Ok(parsed) = ip.parse::<std::net::IpAddr>() {
                    return Ok(SocketAddr::new(parsed, peer.port));
                }
            }
        }
    }
    // 3) live mDNS browse
    let peers = discovery::browse_collect(Duration::from_secs(4))?;
    for peer in &peers {
        if peer.name.eq_ignore_ascii_case(target) {
            if let Some(ip) = peer.addrs.first() {
                if let Ok(parsed) = ip.parse::<std::net::IpAddr>() {
                    return Ok(SocketAddr::new(parsed, peer.port));
                }
            }
        }
    }
    let names: Vec<String> = peers.iter().map(|p| p.name.clone()).collect();
    Err(Error::NotFound(format!(
        "peer {target:?} not found via mDNS (visible: {:?}). Start VeloDrop on the other device, or pass an explicit ip:port.",
        names
    )))
}

fn command_send(args: &[String], home: &Path, config: &AppConfig) -> Result<i32> {
    // Extract `--pin <code>` / `--pin=<code>` wherever it appears.
    let mut pin: Option<String> = None;
    let mut filtered: Vec<String> = Vec::new();
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg == "--pin" {
            pin = iter.next().cloned();
        } else if let Some(value) = arg.strip_prefix("--pin=") {
            pin = Some(value.to_string());
        } else {
            filtered.push(arg.clone());
        }
    }
    if filtered.len() < 2 {
        return Err(Error::Protocol("usage: velodrop send [--pin PIN] <peer|ip:port> <file...>".into()));
    }
    let target = resolve_target(&filtered[0], home, config)?;
    let paths: Vec<PathBuf> = filtered[1..].iter().map(PathBuf::from).collect();
    let mut last_pct = 0u64;
    let mut last_sample = std::time::Instant::now();
    let mut last_done: u64 = 0;
    let mut speed_bps: f64 = 0.0;
    let mut progress = |_id: &str, done: u64, total: u64, _file: &str| {
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(last_sample).as_secs_f64();
        if elapsed >= 0.25 && done >= last_done {
            let inst = (done - last_done) as f64 / elapsed;
            speed_bps = if speed_bps == 0.0 { inst } else { speed_bps * 0.7 + inst * 0.3 };
            last_sample = now;
            last_done = done;
        }
        let pct = if total == 0 { 100 } else { done * 100 / total };
        if pct != last_pct {
            last_pct = pct;
            print!(
                "\r{sent_label}",
                sent_label = format!(
                    "sending… {pct}% ({done}/{total} bytes{}@{})",
                    if speed_bps >= 1024.0 * 1024.0 { format!(" {:.1} MiB/s ", speed_bps / 1048576.0) } else if speed_bps >= 1024.0 { format!(" {:.0} KiB/s ", speed_bps / 1024.0) } else { String::new() },
                    ""
                )
            );
            let _ = std::io::stdout().flush();
        }
    };
    println!("sending {} file(s) to {target} …", paths.len());
    let report = send_files(target, &config.device_name, &paths, pin.as_deref(), home, &mut progress)?;
    println!(
        "\ndone: {} file(s), {} bytes delivered to {} (device {:?})",
        report.files, report.total_bytes, report.peer, config.device_name
    );
    let _ = new_transfer_id; // transfer id generation lives in core; kept referenced for docs/tests
    Ok(0)
}

fn command_send_text(args: &[String], home: &Path, config: &AppConfig) -> Result<i32> {
    let mut pin: Option<String> = None;
    let mut filtered: Vec<String> = Vec::new();
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg == "--pin" {
            pin = iter.next().cloned();
        } else if let Some(value) = arg.strip_prefix("--pin=") {
            pin = Some(value.to_string());
        } else {
            filtered.push(arg.clone());
        }
    }
    if filtered.len() < 2 {
        return Err(Error::Protocol(
            "usage: velodrop send-text [--pin PIN] <peer|ip:port> <text... | ->".into(),
        ));
    }
    let target = resolve_target(&filtered[0], home, config)?;
    let text = if filtered.len() == 2 && filtered[1] == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        buf
    } else {
        filtered[1..].join(" ")
    };
    let report = send_text(target, &config.device_name, &text, pin.as_deref(), home)?;
    println!(
        "done: text ({} bytes) delivered to {} (encrypted)",
        report.total_bytes, report.peer
    );
    Ok(0)
}

fn command_receive(
    args: &[String],
    home: &Path,
    config: &AppConfig,
    advertise: bool,
) -> Result<i32> {
    let mut auto_accept = config.auto_accept;
    let mut output = PathBuf::from(&config.downloads_dir);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--auto-accept" => auto_accept = true,
            "--output" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| Error::Protocol("--output needs a directory".into()))?;
                output = PathBuf::from(v);
            }
            other => return Err(Error::Protocol(format!("unknown receive option {other:?}"))),
        }
        i += 1;
    }
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .map_err(|e| Error::Protocol(format!("bind port {}: {e}", config.port)))?;
    let _advertiser = if advertise {
        match discovery::advertise(&config.device_name, config.port) {
            Ok(a) => {
                println!(
                    "listening as {:?} on port {} — waiting for files (Ctrl+C to stop)",
                    config.device_name, config.port
                );
                Some(a)
            }
            Err(e) => {
                eprintln!("warning: mDNS advertisement failed: {e}");
                None
            }
        }
    } else {
        println!("listening on port {} (no mDNS)", config.port);
        None
    };
    let on_progress: SharedProgress = std::sync::Arc::new(|_id, file, done, total| {
        if total > 0 {
            print!("\rreceiving {file} — {}% ({done}/{total})", done * 100 / total);
            let _ = std::io::stdout().flush();
        }
    });
    serve_listener(
        listener,
        &output,
        Some(home.to_path_buf()),
        move || {
            Box::new(InteractiveApprover { auto_accept, expected_pin: config.pairing_pin.clone() }) as Box<dyn Approver>
        },
        on_progress,
    );
    Ok(0)
}

fn print_peers(peers: &[state::PeerInfo]) {
    if peers.is_empty() {
        println!("no VeloDrop devices found (start VeloDrop on the other device; both must be on the same network)");
        return;
    }
    for p in peers {
        println!(
            "{:<24} {:<10} {}:{}",
            p.name,
            p.os,
            p.addrs.first().map(|s| s.as_str()).unwrap_or(&p.host),
            p.port
        );
    }
}

fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].as_str())
}

fn main() {
    std::process::exit(real_main());
}

fn real_main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let home = velodrop_home();
    let mut config = AppConfig::load(&home);
    let Some(cmd) = args.first() else {
        println!("{HELP}");
        return 2;
    };
    let rest: &[String] = &args[1..];
    let result: Result<i32> = (|| {
        match cmd.as_str() {
            "help" | "--help" | "-h" => {
                println!("{HELP}");
                Ok(0)
            }
            "daemon" => {
                match rest.first().map(|s| s.as_str()) {
                    Some("--run") => daemon::run(&home, &config).map(|_| 0),
                    Some("start") => {
                        // persist config first so the detached process sees it
                        config.save(&home)?;
                        let pid = daemon::start_detached(&home)?;
                        // Poll briefly: under load the daemon may need a
                        // moment to bind and write daemon.json.
                        let mut info = None;
                        for _ in 0..30 {
                            std::thread::sleep(Duration::from_millis(100));
                            info = state::read_daemon_info(&home);
                            if info.is_some() {
                                break;
                            }
                        }
                        match info {
                            Some(info) => {
                                println!("daemon started: pid={}, port={}, name={:?}", info.pid, info.port, info.device_name);
                                Ok(0)
                            }
                            None => {
                                eprintln!("daemon process spawned (pid {pid}) but daemon.json did not appear — see ~/.velodrop/daemon.log (is port {} already in use by another VeloDrop?)", config.port);
                                Ok(1)
                            }
                        }
                    }
                    Some("stop") => {
                        println!("{}", daemon::stop(&home)?);
                        Ok(0)
                    }
                    Some("status") | None => {
                        println!("{}", daemon::status(&home));
                        Ok(0)
                    }
                    Some(other) => Err(Error::Protocol(format!("unknown daemon subcommand {other:?} (start|stop|status)"))),
                }
            }
            "status" => {
                println!("{}", daemon::status(&home));
                Ok(0)
            }
            "send" => command_send(rest, &home, &config),
            "send-text" => command_send_text(rest, &home, &config),
            "receive" => command_receive(rest, &home, &config, true),
            "peers" => {
                let timeout_secs: u64 = flag_value(rest, "--timeout")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(3);
                // Prefer the daemon's fresh list if it is running.
                if let Some(info) = state::read_daemon_info(&home) {
                    if daemon::pid_alive(info.pid) && !state::read_peers(&home).is_empty() {
                        print_peers(&state::read_peers(&home));
                        return Ok(0);
                    }
                }
                let peers = discovery::browse_collect(Duration::from_secs(timeout_secs.max(1)))?;
                print_peers(&peers);
                Ok(0)
            }
            "pending" => {
                let list = state::list_pending(&home);
                if list.is_empty() {
                    println!("no transfers waiting for approval");
                }
                for req in list {
                    if let Some(preview) = &req.text_preview {
                        println!(
                            "{}  from {:?}  [text] {} bytes: {:?}",
                            req.id, req.from_name, req.total_bytes, preview
                        );
                    } else {
                        let total_mb = req.total_bytes as f64 / 1_048_576.0;
                        println!(
                            "{}  from {:?}  {} file(s)  {:.2} MiB",
                            req.id, req.from_name, req.files.len(), total_mb
                        );
                        for f in &req.files {
                            println!("    {}", f.rel_path);
                        }
                    }
                }
                Ok(0)
            }
            "approve" | "reject" => {
                let accept = cmd == "approve";
                let id = rest
                    .iter()
                    .find(|a| !a.starts_with('-'))
                    .ok_or_else(|| Error::Protocol(format!("usage: velodrop {cmd} <id>")))?;
                state::write_decision(&home, id, accept)?;
                println!(
                    "{} transfer {}",
                    if accept { "accepted" } else { "rejected" },
                    id
                );
                Ok(0)
            }
            "config" => {
                let mut changed = false;
                if let Some(name) = flag_value(rest, "--name") {
                    config.device_name = name.to_string();
                    changed = true;
                }
                if let Some(dir) = flag_value(rest, "--dir") {
                    config.downloads_dir = dir.to_string();
                    changed = true;
                }
                if let Some(port) = flag_value(rest, "--port") {
                    config.port = port.parse().map_err(|_| Error::Protocol(format!("bad port {port:?}")))?;
                    changed = true;
                }
                if rest.iter().any(|a| a == "--auto-accept") {
                    config.auto_accept = true;
                    changed = true;
                }
                if rest.iter().any(|a| a == "--no-auto-accept") {
                    config.auto_accept = false;
                    changed = true;
                }
                if changed {
                    config.save(&home)?;
                    println!("config saved (restart the daemon to apply port/name changes)");
                }
                println!("{}", serde_json::to_string_pretty(&config).unwrap_or_default());
                println!("config file: {}", AppConfig::path(&home).display());
                Ok(0)
            }
            "shell-install" => {
                config.save(&home)?;
                println!("{}", shell::install()?);
                Ok(0)
            }
            "shell-uninstall" => {
                println!("{}", shell::uninstall()?);
                Ok(0)
            }
            "update" => {
                let check_only = rest.iter().any(|a| a == "--check");
                match velodrop_core::updater::check_latest_release_sync(check_only) {
                    Ok(Some(info)) => {
                        println!(
                            "새 버전 v{} 사용 가능: {}",
                            info.version, info.html_url
                        );
                        if !check_only {
                            println!("업데이트 설치 중…");
                            let mut stage = |msg: &str| println!("{msg}");
                            match velodrop_core::updater::install_update(&info, &mut stage) {
                                Ok(velodrop_core::updater::InstallOutcome::OpenedDmg(path)) => {
                                    println!("DMG를 열었습니다: {} (드래그해 설치하세요)", path.display());
                                }
                                Ok(velodrop_core::updater::InstallOutcome::RelaunchPrepared) => {
                                    println!("앱을 교체하고 다시 실행합니다. 이 프로그램은 곧 종료됩니다.");
                                }
                                Ok(velodrop_core::updater::InstallOutcome::Replaced(paths)) => {
                                    println!("교체 완료: {:?}", paths);
                                    println!("새 버전을 쓰려면 프로그램을 다시 실행하세요.");
                                    if let Some(gui) = paths.iter().find(|p| p.file_name().map(|n| n.to_string_lossy().contains("gui")).unwrap_or(false)) {
                                        println!("GUI 재시작: {}", gui.display());
                                    }
                                }
                                Err(e) => eprintln!("업데이트 실패: {e}"),
                            }
                        }
                        Ok(0)
                    }
                    Ok(None) => {
                        println!("최신 버전입니다 (v{}).", velodrop_core::updater::CURRENT_VERSION);
                        Ok(0)
                    }
                    Err(e) => {
                        eprintln!("업데이트 확인 실패: {e}");
                        Ok(1)
                    }
                }
            }
            "open" => {
                let dir = PathBuf::from(&config.downloads_dir);
                std::fs::create_dir_all(&dir)?;
                velodrop_core::updater::open_path(&dir);
                println!("{}", dir.display());
                Ok(0)
            }
            "open-send" => {
                let paths: Vec<PathBuf> = rest.iter().map(PathBuf::from).collect();
                println!("{}", shell::open_send(&paths)?);
                Ok(0)
            }
            other => {
                eprintln!("unknown command {other:?}\n\n{HELP}");
                Ok(2)
            }
        }
    })();
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

// Referenced to keep DEFAULT_PORT documented next to the CLI default flow.
#[allow(dead_code)]
const _DEFAULT_PORT_REF: u16 = DEFAULT_PORT;
