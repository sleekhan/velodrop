//! Background daemon: advertises this device via mDNS, continuously
//! publishes `peers.json`, and turns incoming offers into
//! `pending/<id>.json` files that the GUI (or `velodrop approve`) answers
//! via `decisions/<id>.json`.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use velodrop_core::config::AppConfig;
use velodrop_core::discovery;
use velodrop_core::error::{Error, Result};
use velodrop_core::protocol::Offer;
use velodrop_core::state;
use velodrop_core::transfer::{serve_listener, Approver, SharedProgress};

/// Is a process with this pid alive? (best effort, per-platform)
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("tasklist");
        cmd.args(["/FI", &format!("PID eq {pid}"), "/NH"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd.output()
            .map(|o| {
                let text = String::from_utf8_lossy(&o.stdout);
                text.contains(&pid.to_string())
            })
            .unwrap_or(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

pub fn kill_pid(pid: u32) -> Result<()> {
    #[cfg(unix)]
    {
        let status = std::process::Command::new("kill")
            .args([&pid.to_string()])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Protocol(format!("kill {pid} failed")))
        }
    }
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/F"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let status = cmd.status()?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Protocol(format!("taskkill {pid} failed")))
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        Err(Error::Protocol("unsupported platform".into()))
    }
}

/// Approver backed by the pending/decisions files (GUI or CLI answers).
pub struct FileApprover {
    home: PathBuf,
    auto_accept: bool,
    timeout_secs: u64,
    expected_pin: Option<String>,
}

impl Approver for FileApprover {
    fn approve(&mut self, offer: &Offer, from: &str) -> bool {
        if let Some(expected) = &self.expected_pin {
            if offer.pin.as_deref() != Some(expected.as_str()) {
                eprintln!(
                    "rejected transfer {} from {}: PIN mismatch",
                    offer.id, offer.device_name
                );
                return false;
            }
        }
        let total: u64 = if offer.files.is_empty() {
            offer.text.as_ref().map(|t| t.len() as u64).unwrap_or(0)
        } else {
            offer.files.iter().map(|f| f.size).sum()
        };
        let text_preview = offer.text.as_ref().map(|t| {
            let trimmed = t.trim();
            if trimmed.chars().count() > 200 {
                let mut s: String = trimmed.chars().take(200).collect();
                s.push('…');
                s
            } else {
                trimmed.to_string()
            }
        });
        if self.auto_accept {
            state::write_progress(
                &self.home,
                &state::ProgressInfo {
                    transfer_id: offer.id.clone(),
                    current_file: String::new(),
                    done_bytes: 0,
                    total_bytes: total,
                    state: "receiving".into(),
                    speed_bps: 0,
                },
            );
            return true;
        }
        state::write_pending(
            &self.home,
            &state::PendingRequest {
                id: offer.id.clone(),
                from_name: offer.device_name.clone(),
                from_addr: from.to_string(),
                files: offer.files.clone(),
                total_bytes: total,
                received_at: state::now_secs(),
                text_preview,
            },
        );
        eprintln!(
            "incoming transfer {} from {} ({} files, {} bytes) — waiting for approval (see GUI or `velodrop approve {}`)",
            offer.id, offer.device_name, offer.files.len(), total, offer.id
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(self.timeout_secs.max(1));
        let accepted = loop {
            if let Some(decision) = state::read_decision(&self.home, &offer.id) {
                break decision;
            }
            if std::time::Instant::now() >= deadline {
                break false; // timed out: reject
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        state::remove_pending(&self.home, &offer.id);
        state::write_progress(
            &self.home,
            &state::ProgressInfo {
                transfer_id: offer.id.clone(),
                current_file: String::new(),
                done_bytes: 0,
                total_bytes: total,
                state: if accepted { "receiving" } else { "rejected" }.into(),
                speed_bps: 0,
            },
        );
        accepted
    }
}

/// Run the daemon in the foreground (the `daemon start` command spawns this
/// detached with `--run`).
pub fn run(home: &Path, config: &AppConfig) -> Result<()> {
    if let Some(info) = state::read_daemon_info(home) {
        if pid_alive(info.pid) {
            return Err(Error::Protocol(format!(
                "daemon already running (pid {}) on port {}",
                info.pid, info.port
            )));
        }
        state::clear_daemon_info(home);
    }

    let listener = TcpListener::bind(("0.0.0.0", config.port)).map_err(|e| {
        Error::Protocol(format!("bind port {} failed (already in use?): {e}", config.port))
    })?;
    state::write_daemon_info(
        home,
        &state::DaemonInfo {
            pid: std::process::id(),
            port: config.port,
            device_name: config.device_name.clone(),
            started_at: state::now_secs(),
        },
    );

    match discovery::advertise(&config.device_name, config.port) {
        Ok(_advertiser) => {
            // Intentionally leaked into a static-ish guard: dropping it
            // would withdraw the mDNS service. Park it in a thread.
            std::thread::spawn(move || {
                let _keep = _advertiser;
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            });
        }
        Err(e) => eprintln!("warning: mDNS advertisement failed: {e}"),
    }

    let browse_home = home.to_path_buf();
    let own_name = config.device_name.clone();
    std::thread::spawn(move || discovery::run_browse_loop(&browse_home, &own_name));

    eprintln!(
        "VeloDrop daemon listening on port {} as {:?} (downloads: {})",
        config.port, config.device_name, config.downloads_dir
    );
    let _ = std::io::stdout().flush();

    let home_buf = home.to_path_buf();
    let auto_accept = config.auto_accept;
    let timeout = config.approval_timeout_secs;
    let progress_home = home.to_path_buf();
    let speed_map: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, u64, f64)>>,
    > = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let on_progress: SharedProgress = {
        let speed_map = speed_map.clone();
        std::sync::Arc::new(move |id, file, done, total| {
            let now = std::time::Instant::now();
            let speed_bps: u64 = {
                let mut map = speed_map.lock().unwrap();
                let entry = map.entry(id.to_string()).or_insert((now, done, 0.0));
                let elapsed = now.duration_since(entry.0).as_secs_f64();
                if elapsed >= 0.25 && done >= entry.1 {
                    let inst = (done - entry.1) as f64 / elapsed;
                    entry.2 = if entry.2 == 0.0 { inst } else { entry.2 * 0.7 + inst * 0.3 };
                    entry.0 = now;
                    entry.1 = done;
                }
                entry.2 as u64
            };
            state::write_progress(
                &progress_home,
                &state::ProgressInfo {
                    transfer_id: id.to_string(),
                    current_file: file.to_string(),
                    done_bytes: done,
                    total_bytes: total,
                    state: if total > 0 && done >= total {
                        "done".into()
                    } else {
                        "receiving".into()
                    },
                    speed_bps,
                },
            );
        })
    };
    let history_home = home_buf.clone();
    let expected_pin = config.pairing_pin.clone();
    serve_listener(
        listener,
        Path::new(&config.downloads_dir),
        Some(history_home),
        move || {
            Box::new(FileApprover {
                home: home_buf.clone(),
                auto_accept,
                timeout_secs: timeout,
                expected_pin: expected_pin.clone(),
            }) as Box<dyn Approver>
        },
        on_progress,
    );
    Ok(())
}

pub fn start_detached(home: &Path) -> Result<i32> {
    let exe = std::env::current_exe()?;
    // Send the daemon's stderr to ~/.velodrop/daemon.log so bind/advertise
    // failures are diagnosable after the fact (GUI users have no terminal).
    std::fs::create_dir_all(home)?;
    let _log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("daemon.log"))?;
    let log_err = _log.try_clone()?;
    let mut cmd = std::process::Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window for the long-lived daemon, even when the parent
        // CLI itself was launched window-less from the GUI.
        cmd.creation_flags(0x0800_0008); // CREATE_NO_WINDOW | DETACHED_PROCESS
    }
    cmd.args(["daemon", "--run"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log_err);
    // No setsid(): a freshly spawned child may already be a process-group
    // leader, where setsid() fails with EINVAL. Null stdio is enough for the
    // daemon to outlive this CLI invocation on macOS/Windows.
    let child = cmd.spawn()?;
    Ok(child.id() as i32)
}

pub fn stop(home: &Path) -> Result<String> {
    let Some(info) = state::read_daemon_info(home) else {
        return Err(Error::NotFound("no running daemon (daemon.json missing)".into()));
    };
    if !pid_alive(info.pid) {
        state::clear_daemon_info(home);
        return Err(Error::NotFound(format!(
            "daemon pid {} is not running; cleared stale daemon.json",
            info.pid
        )));
    }
    kill_pid(info.pid)?;
    state::clear_daemon_info(home);
    Ok(format!("daemon stopped (pid {})", info.pid))
}

pub fn status(home: &Path) -> String {
    match state::read_daemon_info(home) {
        Some(info) if pid_alive(info.pid) => format!(
            "running: pid={}, port={}, name={:?}, since={}",
            info.pid, info.port, info.device_name, info.started_at
        ),
        Some(info) => format!("not running (stale daemon.json for pid {})", info.pid),
        None => "not running".to_string(),
    }
}
