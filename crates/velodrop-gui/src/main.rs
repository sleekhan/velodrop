#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
//! VeloDrop GUI (egui).
//!
//! A single native executable with no runtime dependencies — on Windows it
//! links only against system DLLs. The actual discovery/transfer work is in
//! velodrop-core (linked in-process for sending); the background daemon is
//! the sibling `velodrop.exe`, started on demand. GUI commands are written
//! to the same ~/.velodrop files the CLI uses (pending/decisions/config).

mod icons;

use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use velodrop_core::config::{velodrop_home, AppConfig};
use velodrop_core::state::{self, PeerInfo, PendingRequest};
use velodrop_core::transfer::{send_files, send_text};

const BLUE: egui::Color32 = egui::Color32::from_rgb(37, 99, 235);
const BLUE_SOFT: egui::Color32 = egui::Color32::from_rgb(239, 246, 255);
const BLUE_BORDER: egui::Color32 = egui::Color32::from_rgb(147, 197, 253);
const BG: egui::Color32 = egui::Color32::from_rgb(244, 246, 250);
const CARD_BORDER: egui::Color32 = egui::Color32::from_rgb(226, 232, 240);
const TEXT_MUTED: egui::Color32 = egui::Color32::from_rgb(100, 116, 139);
const TEXT_PRIMARY: egui::Color32 = egui::Color32::from_rgb(15, 23, 42);
const RED_SOFT: egui::Color32 = egui::Color32::from_rgb(254, 242, 242);
const RED_BORDER: egui::Color32 = egui::Color32::from_rgb(252, 165, 165);
const RED_TEXT: egui::Color32 = egui::Color32::from_rgb(185, 28, 28);
const PURPLE: egui::Color32 = egui::Color32::from_rgb(124, 58, 237);
const PURPLE_SOFT: egui::Color32 = egui::Color32::from_rgb(245, 243, 255);

fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(egui::Color32::WHITE)
        .stroke(egui::Stroke::new(1.0_f32, CARD_BORDER))
        .rounding(egui::Rounding::same(14.0))
        .inner_margin(egui::Margin::same(16.0))
}

#[derive(Default)]
struct App {
    app_icon: Option<egui::TextureHandle>,
    home: PathBuf,
    config: Option<AppConfig>,
    peers: Vec<PeerInfo>,
    pending: Vec<PendingRequest>,
    daemon_running: bool,
    selected_peer: Option<String>,
    ip_input: String,
    update_info: Option<velodrop_core::updater::ReleaseInfo>,
    update_dismissed: bool,
    update_notice: Option<String>,
    update_rx: Option<Receiver<std::result::Result<Option<velodrop_core::updater::ReleaseInfo>, String>>>,
    update_manual: bool,
    install_rx: Option<Receiver<(String, Option<PathBuf>)>>,
    update_stage: Arc<Mutex<String>>,
    installing_update: bool,
    staged: Vec<PathBuf>,
    text_input: String,
    log: Vec<String>,
    sending: bool,
    send_progress: Arc<Mutex<(u64, u64, String, f64)>>,
    send_pin: String,
    edit_pin: String,
    history: Vec<state::HistoryEntry>,
    send_rx: Option<Receiver<String>>,
    show_settings: bool,
    edit_name: String,
    edit_dir: String,
    edit_auto: bool,
    last_refresh: Option<Instant>,
}

impl App {
    fn new(cc: &egui::Context) -> Self {
        setup_style(cc);
        let app_icon = eframe::icon_data::from_png_bytes(include_bytes!(
            "../../../apps/linux/velodrop-gui.png"
        ))
        .ok()
        .map(|icon| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            cc.load_texture("velodrop-app-icon", image, egui::TextureOptions::LINEAR)
        });
        let home = velodrop_home();
        let mut app = App {
            app_icon,
            home,
            last_refresh: None,
            ..Default::default()
        };
        // Files passed on the command line (Explorer context menu) start pre-staged.
        for arg in std::env::args().skip(1) {
            let path = PathBuf::from(arg);
            if path.exists() && !app.staged.contains(&path) {
                app.staged.push(path);
            }
        }
        app.refresh();
        if !app.daemon_running {
            app.ensure_daemon();
        }
        app.check_for_updates(false);
        app
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.log.push(msg.into());
        if self.log.len() > 300 {
            self.log.drain(.. self.log.len() - 300);
        }
    }

    fn refresh(&mut self) {
        self.last_refresh = Some(Instant::now());
        self.config = Some(AppConfig::load(&self.home));
        if let Some(peers) = state::try_read_peers(&self.home) {
            self.peers = peers;
        }
        self.history = state::read_history(&self.home);
        self.pending = state::list_pending(&self.home);
        self.daemon_running = state::read_daemon_info(&self.home)
            .map(|info| pid_alive(info.pid))
            .unwrap_or(false);
        if let Some(sel) = &self.selected_peer {
            if !self.peers.iter().any(|p| &p.name == sel) {
                self.selected_peer = self.peers.first().map(|p| p.name.clone());
            }
        } else {
            self.selected_peer = self.peers.first().map(|p| p.name.clone());
        }
    }

    fn velodrop_exe(&self) -> PathBuf {
        let exe_name = if cfg!(windows) { "velodrop.exe" } else { "velodrop" };
        if let Ok(current) = std::env::current_exe() {
            if let Some(dir) = current.parent() {
                let candidate = dir.join(exe_name);
                if candidate.exists() {
                    return candidate;
                }
            }
        }
        PathBuf::from(exe_name)
    }

    fn ensure_daemon(&mut self) {
        let exe = self.velodrop_exe();
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["daemon", "start"]);
        no_window(&mut cmd);
        match cmd.spawn() {
            Ok(_) => self.log("데몬 시작을 요청했습니다."),
            Err(e) => self.log(format!("데몬 시작 실패 ({exe:?}): {e}")),
        }
        self.last_refresh = None;
    }

    fn stop_daemon(&mut self) {
        let exe = self.velodrop_exe();
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["daemon", "stop"]);
        no_window(&mut cmd);
        match cmd.status() {
            Ok(s) if s.success() => {
                self.daemon_running = false;
                self.log("데몬을 중지했습니다.");
            }
            Ok(s) => self.log(format!("데몬 중지 응답 코드: {s}")),
            Err(e) => self.log(format!("데몬 중지 실패 ({exe:?}): {e}")),
        }
        self.last_refresh = None;
    }

    fn restart_daemon(&mut self) {
        let exe = self.velodrop_exe();
        let mut stop_cmd = std::process::Command::new(&exe);
        stop_cmd.args(["daemon", "stop"]);
        no_window(&mut stop_cmd);
        let _ = stop_cmd.status();
        let mut start_cmd = std::process::Command::new(&exe);
        start_cmd.args(["daemon", "start"]);
        no_window(&mut start_cmd);
        match start_cmd.spawn() {
            Ok(_) => self.log("설정 적용을 위해 데몬을 재시작했습니다."),
            Err(e) => self.log(format!("데몬 재시작 실패: {e}")),
        }
        self.last_refresh = None;
    }

    fn decide(&mut self, id: &str, accept: bool) {
        let _ = state::write_decision(&self.home, id, accept);
        self.log(if accept { "수신을 승인했습니다." } else { "전송을 거절했습니다." });
        self.last_refresh = None;
    }

    fn open_settings(&mut self) {
        self.config = Some(AppConfig::load(&self.home));
        if let Some(cfg) = &self.config {
            self.edit_name = cfg.device_name.clone();
            self.edit_dir = cfg.downloads_dir.clone();
            self.edit_auto = cfg.auto_accept;
            self.edit_pin = cfg.pairing_pin.clone().unwrap_or_default();
        }
        self.show_settings = true;
    }

    fn save_settings(&mut self) {
        let mut cfg = AppConfig::load(&self.home);
        cfg.device_name = self.edit_name.trim().to_string();
        cfg.downloads_dir = self.edit_dir.trim().to_string();
        cfg.auto_accept = self.edit_auto;
        cfg.pairing_pin = {
            let pin = self.edit_pin.trim();
            if pin.is_empty() { None } else { Some(pin.to_string()) }
        };
        match cfg.save(&self.home) {
            Ok(_) => {
                self.log("설정을 저장했습니다.");
                self.config = Some(cfg);
                if self.daemon_running {
                    self.restart_daemon();
                }
            }
            Err(e) => self.log(format!("설정 저장 실패: {e}")),
        }
        self.show_settings = false;
    }

    fn pick_files(&mut self) {
        if let Some(paths) = rfd::FileDialog::new().pick_files() {
            for p in paths {
                if !self.staged.contains(&p) {
                    self.staged.push(p);
                }
            }
        }
    }

    fn start_send(&mut self) {
        let Some(peer_name) = self.selected_peer.clone() else {
            self.log("보낼 기기를 선택하세요.");
            return;
        };
        let Some(peer) = self.peers.iter().find(|p| p.name == peer_name).cloned() else {
            self.log("선택한 기기를 찾을 수 없습니다.");
            return;
        };
        let Some(addr) = peer
            .addrs
            .first()
            .and_then(|a| a.parse::<std::net::IpAddr>().ok())
        else {
            self.log("기기 주소를 확인할 수 없습니다.");
            return;
        };
        let target = std::net::SocketAddr::new(addr, peer.port);
        self.start_send_to(target, peer_name);
    }

    /// Send staged files to an explicit socket address (peer or typed IP).
    fn start_send_to(&mut self, target: std::net::SocketAddr, label: String) {
        let device = self
            .config
            .as_ref()
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| "VeloDrop".to_string());
        let paths = self.staged.clone();
        let pin: Option<String> = {
            let trimmed = self.send_pin.trim();
            if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
        };
        let history_home = self.home.clone();
        let progress = self.send_progress.clone();
        let (tx, rx): (Sender<String>, Receiver<String>) = channel();
        self.sending = true;
        self.send_rx = Some(rx);
        self.log(format!("전송 중 → {label} ({target}): {}개 항목", paths.len()));
        std::thread::spawn(move || {
            let mut last_instant = std::time::Instant::now();
            let mut last_done: u64 = 0;
            let mut ema_speed: f64 = 0.0;
            let mut cb = |_id: &str, done: u64, total: u64, file: &str| {
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(last_instant).as_secs_f64();
                if elapsed >= 0.25 && done >= last_done {
                    let inst = (done - last_done) as f64 / elapsed;
                    ema_speed = if ema_speed == 0.0 { inst } else { ema_speed * 0.7 + inst * 0.3 };
                    last_instant = now;
                    last_done = done;
                }
                if let Ok(mut guard) = progress.lock() {
                    *guard = (done, total, file.to_string(), ema_speed);
                }
            };
            let msg = match send_files(target, &device, &paths, pin.as_deref(), &history_home, &mut cb) {
                Ok(report) => {
                    format!("전송 완료: {}개 파일, {} bytes", report.files, report.total_bytes)
                }
                Err(e) => format!("전송 실패: {e}"),
            };
            let _ = tx.send(msg);
        });
    }

    fn resolve_active_target(&self) -> Option<(std::net::SocketAddr, String)> {
        let default_port = self.config.as_ref().map(|c| c.port).unwrap_or(53317);
        if let Some(addr) = parse_target(&self.ip_input, default_port) {
            return Some((addr, self.ip_input.trim().to_string()));
        }
        if let Some(sel) = &self.selected_peer {
            if let Some(peer) = self.peers.iter().find(|p| &p.name == sel) {
                if let Some(ip_str) = peer.addrs.first() {
                    if let Ok(ip) = ip_str.parse::<std::net::IpAddr>() {
                        return Some((std::net::SocketAddr::new(ip, peer.port), peer.name.clone()));
                    }
                }
            }
        }
        None
    }

    fn start_send_text(&mut self) {
        let text = self.text_input.clone();
        if text.trim().is_empty() || self.sending {
            return;
        }
        let Some((target, label)) = self.resolve_active_target() else {
            self.log("보낼 기기를 선택하거나 IP를 입력하세요.");
            return;
        };
        let device = self
            .config
            .as_ref()
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| "VeloDrop".to_string());
        let pin: Option<String> = {
            let trimmed = self.send_pin.trim();
            if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
        };
        let history_home = self.home.clone();
        let (tx, rx): (Sender<String>, Receiver<String>) = channel();
        self.sending = true;
        self.send_rx = Some(rx);
        self.log(format!("텍스트 전송 중 → {label} ({target})"));
        std::thread::spawn(move || {
            let msg = match send_text(target, &device, &text, pin.as_deref(), &history_home) {
                Ok(report) => format!("텍스트 전송 완료: {} bytes", report.total_bytes),
                Err(e) => format!("텍스트 전송 실패: {e}"),
            };
            let _ = tx.send(msg);
        });
    }

    fn check_for_updates(&mut self, manual: bool) {
        if self.update_rx.is_some() {
            return;
        }
        self.update_manual = manual;
        if manual {
            self.update_notice = None;
        }
        let (tx, rx) = channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let result = velodrop_core::updater::check_latest_release_sync(!manual)
                .map_err(|e| e.to_string());
            let _ = tx.send(result);
        });
    }

    fn poll_updates(&mut self) {
        if let Some(rx) = &self.update_rx {
            match rx.try_recv() {
                Ok(Ok(Some(info))) => {
                    self.log(format!("새 버전 v{} 사용 가능", info.version));
                    self.update_info = Some(info);
                    self.update_dismissed = false;
                    self.update_notice = None;
                    self.update_rx = None;
                }
                Ok(Ok(None)) => {
                    if self.update_manual {
                        let msg = format!(
                            "최신 버전입니다 (v{}).",
                            velodrop_core::updater::CURRENT_VERSION
                        );
                        self.log(msg.clone());
                        self.update_notice = Some(msg);
                    }
                    self.update_rx = None;
                }
                Ok(Err(e)) => {
                    if self.update_manual {
                        let msg = format!("업데이트 확인 실패: {e}");
                        self.log(msg.clone());
                        self.update_notice = Some(msg);
                    }
                    self.update_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.update_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.install_rx {
            match rx.try_recv() {
                Ok((message, relaunch)) => {
                    self.log(message.clone());
                    self.installing_update = false;
                    self.install_rx = None;
                    if relaunch.is_none() && message.starts_with("업데이트 실패") {
                        self.update_notice = Some(message);
                    } else {
                        self.update_info = None;
                    }
                    if let Some(exe) = relaunch {
                        // New GUI binary is in place: relaunch and exit.
                        let args: Vec<String> = std::env::args().skip(1).collect();
                        let mut relaunch = std::process::Command::new(&exe);
                        relaunch.args(&args);
                        no_window(&mut relaunch);
                        let _ = relaunch.spawn();
                        std::process::exit(0);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.installing_update = false;
                    self.install_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn install_update_clicked(&mut self) {
        let Some(info) = self.update_info.clone() else { return };
        if self.installing_update {
            return;
        }
        // Stop the background daemon before replacing binaries so the relaunched
        // GUI starts the newly installed daemon instead of keeping the old one.
        if self.daemon_running {
            self.stop_daemon();
        }
        let (tx, rx) = channel();
        self.install_rx = Some(rx);
        self.installing_update = true;
        let stage = self.update_stage.clone();
        if let Ok(mut guard) = stage.lock() {
            *guard = "업데이트 준비 중...".to_string();
        }
        std::thread::spawn(move || {
            use velodrop_core::updater::InstallOutcome;
            let mut cb = |msg: &str| {
                if let Ok(mut guard) = stage.lock() {
                    *guard = msg.to_string();
                }
            };
            let (message, relaunch) = match velodrop_core::updater::install_update(&info, &mut cb) {
                Ok(InstallOutcome::Replaced(paths)) => {
                    let gui = paths.iter().find(|p| {
                        p.file_name()
                            .map(|n| n.to_string_lossy().contains("gui"))
                            .unwrap_or(false)
                    }).cloned();
                    ("업데이트 설치 완료. 새 버전으로 다시 시작합니다.".to_string(), gui)
                }
                Ok(InstallOutcome::OpenedDmg(path)) => {
                    (format!("DMG를 열었습니다: {}", path.display()), None)
                }
                Ok(InstallOutcome::RelaunchPrepared) => {
                    ("앱 교체 후 자동으로 다시 실행됩니다.".to_string(), None)
                }
                Err(e) => (format!("업데이트 실패: {e}"), None),
            };
            let _ = tx.send((message, relaunch));
        });
    }

    fn poll_send(&mut self) {
        let Some(rx) = &self.send_rx else { return };
        match rx.try_recv() {
            Ok(msg) => {
                self.log(msg.clone());
                self.sending = false;
                self.send_rx = None;
                if msg.starts_with("전송 완료") {
                    self.staged.clear();
                } else if msg.starts_with("텍스트 전송 완료") {
                    self.text_input.clear();
                }
                self.last_refresh = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.sending = false;
                self.send_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // File drop (Finder/Explorer/drag from any window)
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for p in dropped {
            if !self.staged.contains(&p) {
                self.staged.push(p);
            }
        }

        if self.last_refresh.map_or(true, |t| t.elapsed() >= Duration::from_millis(800)) {
            self.refresh();
        }
        self.poll_send();
        self.poll_updates();

        egui::TopBottomPanel::top("header")
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::WHITE)
                    .stroke(egui::Stroke::new(1.0_f32, CARD_BORDER))
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if let Some(tex) = &self.app_icon {
                        ui.add(
                            egui::Image::new(tex)
                                .fit_to_exact_size(egui::vec2(38.0, 38.0))
                                .rounding(egui::Rounding::same(9.0)),
                        );
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("VeloDrop")
                                    .size(17.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.label(
                                egui::RichText::new(format!("v{}", velodrop_core::updater::CURRENT_VERSION))
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                            icons::e2e_pill(ui);
                        });
                        ui.label(
                            egui::RichText::new("근처 기기와 파일·텍스트 주고받기")
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui.button("설정").clicked() {
                            self.open_settings();
                        }
                        let check_label = if self.update_rx.is_some() {
                            "확인 중…"
                        } else {
                            "업데이트"
                        };
                        if ui
                            .add_enabled(self.update_rx.is_none() && !self.installing_update, egui::Button::new(check_label))
                            .clicked()
                        {
                            self.check_for_updates(true);
                        }
                        if self.daemon_running {
                            let stop_btn = egui::Button::new(
                                egui::RichText::new("데몬 중지").size(12.0).color(RED_TEXT),
                            )
                            .fill(RED_SOFT)
                            .stroke(egui::Stroke::new(1.0_f32, RED_BORDER));
                            if ui.add(stop_btn).clicked() {
                                self.stop_daemon();
                            }
                        } else {
                            let start_btn = egui::Button::new(
                                egui::RichText::new("데몬 시작").size(12.0).color(egui::Color32::WHITE),
                            )
                            .fill(BLUE);
                            if ui.add(start_btn).clicked() {
                                self.ensure_daemon();
                            }
                        }
                        icons::status_pill(ui, self.daemon_running);
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::same(18.0)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.update_banner_ui(ui);
                    self.pending_ui(ui);
                    self.dropzone_ui(ui);
                    ui.add_space(12.0);
                    self.text_share_ui(ui);
                    ui.add_space(16.0);
                    self.devices_ui(ui);
                    ui.add_space(14.0);
                    self.progress_ui(ui);
                    self.send_button_ui(ui);
                    if let Some(dir) = self.config.as_ref().map(|c| c.downloads_dir.clone()) {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            icons::folder(ui, 14.0, TEXT_MUTED);
                            ui.label(
                                egui::RichText::new(format!("다운로드 폴더: {dir}"))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("폴더 열기").clicked() {
                                    let path = std::path::PathBuf::from(&dir);
                                    let _ = std::fs::create_dir_all(&path);
                                    velodrop_core::updater::open_path(&path);
                                }
                            });
                        });
                    }
                    ui.add_space(8.0);
                    self.history_ui(ui);
                    ui.add_space(10.0);
                    egui::CollapsingHeader::new(
                        egui::RichText::new("활동 로그").size(12.5).color(TEXT_MUTED),
                    )
                    .default_open(false)
                    .show(ui, |ui| {
                        card_frame().inner_margin(egui::Margin::same(10.0)).show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(110.0)
                                .show(ui, |ui| {
                                    if self.log.is_empty() {
                                        ui.label(
                                            egui::RichText::new("아직 활동이 없어요")
                                                .size(11.5)
                                                .color(TEXT_MUTED),
                                        );
                                    }
                                    for line in &self.log {
                                        ui.label(
                                            egui::RichText::new(line)
                                                .monospace()
                                                .size(11.0)
                                                .color(TEXT_PRIMARY),
                                        );
                                    }
                                });
                        });
                    });
                });
            });

        if self.show_settings {
            self.settings_modal(ctx);
        }

        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

impl App {
    fn update_banner_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(notice) = self.update_notice.clone() {
            let is_err = notice.contains("실패");
            let (fill, border, fg) = if is_err {
                (RED_SOFT, RED_BORDER, RED_TEXT)
            } else {
                (BLUE_SOFT, BLUE_BORDER, TEXT_PRIMARY)
            };
            egui::Frame::none()
                .fill(fill)
                .stroke(egui::Stroke::new(1.0_f32, border))
                .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                .rounding(egui::Rounding::same(12.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(notice).size(12.5).color(fg));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("닫기").clicked() {
                                self.update_notice = None;
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }
        if self.update_dismissed {
            return;
        }
        let Some(info) = self.update_info.clone() else { return };
        egui::Frame::none()
            .fill(PURPLE_SOFT)
            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(221, 214, 254)))
            .inner_margin(egui::Margin::same(14.0))
            .rounding(egui::Rounding::same(14.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    icons::arrow_circle(ui, 30.0, false, PURPLE, egui::Color32::from_rgb(237, 233, 254));
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(format!("새 버전 v{} 사용 가능", info.version))
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        if !info.name.is_empty() {
                            ui.label(egui::RichText::new(info.name.clone()).size(12.0).color(TEXT_MUTED));
                        }
                        if self.installing_update {
                            let stage = self.update_stage.lock().map(|g| g.clone()).unwrap_or_default();
                            ui.label(egui::RichText::new(stage).size(11.0).color(TEXT_MUTED));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.installing_update,
                                egui::Button::new(
                                    egui::RichText::new("지금 업데이트").color(egui::Color32::WHITE),
                                )
                                .fill(PURPLE),
                            )
                            .clicked()
                        {
                            self.install_update_clicked();
                        }
                        if ui.button("릴리스 페이지").clicked() {
                            velodrop_core::updater::open_url(&info.html_url);
                        }
                        if ui.button("나중에").clicked() {
                            self.update_dismissed = true;
                        }
                    });
                });
            });
        ui.add_space(12.0);
    }

    fn pending_ui(&mut self, ui: &mut egui::Ui) {
        let pending = self.pending.clone();
        for req in pending {
            let names: Vec<String> = req.files.iter().map(|f| f.rel_path.clone()).collect();
            egui::Frame::none()
                .fill(BLUE_SOFT)
                .stroke(egui::Stroke::new(1.0_f32, BLUE_BORDER))
                .inner_margin(egui::Margin::same(14.0))
                .rounding(egui::Rounding::same(14.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        icons::arrow_circle(ui, 32.0, true, BLUE, egui::Color32::from_rgb(219, 234, 254));
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}님이 전송을 요청했어요",
                                    req.from_name
                                ))
                                .strong()
                                .color(TEXT_PRIMARY),
                            );
                            if let Some(preview) = &req.text_preview {
                                ui.horizontal(|ui| {
                                    icons::chat(ui, 13.0, BLUE);
                                    ui.label(egui::RichText::new(preview).size(12.5).color(TEXT_PRIMARY));
                                });
                                ui.label(
                                    egui::RichText::new(format!("텍스트 · {}", format_bytes(req.total_bytes)))
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new(names.join(", "))
                                        .size(12.5)
                                        .color(TEXT_PRIMARY),
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}개 파일 · {}",
                                        req.files.len(),
                                        format_bytes(req.total_bytes)
                                    ))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                                );
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("수신").strong().color(egui::Color32::WHITE),
                                    )
                                    .fill(BLUE),
                                )
                                .clicked()
                            {
                                self.decide(&req.id, true);
                            }
                            if ui.button("거절").clicked() {
                                self.decide(&req.id, false);
                            }
                        });
                    });
                });
            ui.add_space(12.0);
        }
    }

    fn dropzone_ui(&mut self, ui: &mut egui::Ui) {
        let hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let frame = if hovering_files {
            card_frame()
                .fill(BLUE_SOFT)
                .stroke(egui::Stroke::new(1.5_f32, BLUE))
        } else {
            card_frame()
        };
        frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if self.staged.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    icons::drop_tray(ui, 44.0, BLUE, BLUE_SOFT);
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("파일이나 폴더를 여기에 끌어다 놓으세요")
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        egui::RichText::new("드래그 앤 드롭하거나 아래 버튼으로 선택할 수 있어요")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(6.0);
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("선택된 항목 ({}개)", self.staged.len()))
                            .size(12.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("모두 지우기").clicked() {
                            self.staged.clear();
                        }
                    });
                });
                ui.add_space(4.0);
                let staged = self.staged.clone();
                let mut remove: Option<usize> = None;
                for (idx, path) in staged.iter().enumerate() {
                    egui::Frame::none()
                        .fill(BG)
                        .rounding(egui::Rounding::same(8.0))
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if path.is_dir() {
                                    icons::folder(ui, 15.0, BLUE);
                                } else {
                                    icons::file(ui, 15.0, TEXT_MUTED);
                                }
                                ui.label(
                                    egui::RichText::new(
                                        path.file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| path.display().to_string()),
                                    )
                                    .size(12.5)
                                    .color(TEXT_PRIMARY),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("제거").clicked() {
                                            remove = Some(idx);
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(4.0);
                }
                if let Some(idx) = remove {
                    self.staged.remove(idx);
                }
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                if ui.button("파일 추가…").clicked() {
                    self.pick_files();
                }
                if ui.button("폴더 추가…").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        if !self.staged.contains(&folder) {
                            self.staged.push(folder);
                        }
                    }
                }
            });
        });
    }

    fn devices_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("근처 기기")
                    .size(13.5)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                egui::RichText::new(format!("({}대)", self.peers.len()))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        });
        ui.add_space(6.0);
        if self.peers.is_empty() {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    icons::device_badge(ui, 36.0, TEXT_MUTED, BG);
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("근처에 탐색된 기기가 없어요")
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        egui::RichText::new("같은 네트워크에서 VeloDrop을 실행하거나 아래에 IP를 직접 입력하세요")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                });
            });
        } else {
            let peers = self.peers.clone();
            for peer in &peers {
                let selected = self.selected_peer.as_deref() == Some(peer.name.as_str());
                let addr = peer.addrs.first().cloned().unwrap_or_else(|| peer.host.clone());
                let (fill, stroke) = if selected {
                    (BLUE_SOFT, egui::Stroke::new(1.5_f32, BLUE))
                } else {
                    (egui::Color32::WHITE, egui::Stroke::new(1.0_f32, CARD_BORDER))
                };
                let (os_label, os_fg, os_bg) = match peer.os.as_str() {
                    "macos" => ("macOS", egui::Color32::from_rgb(51, 65, 85), egui::Color32::from_rgb(241, 245, 249)),
                    "windows" => ("Windows", BLUE, BLUE_SOFT),
                    "linux" => ("Linux", egui::Color32::from_rgb(180, 83, 9), egui::Color32::from_rgb(254, 243, 199)),
                    other => (other, TEXT_MUTED, BG),
                };
                let resp = egui::Frame::none()
                    .fill(fill)
                    .stroke(stroke)
                    .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                    .rounding(egui::Rounding::same(12.0))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            icons::device_badge(ui, 36.0, os_fg, os_bg);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(&peer.name)
                                            .size(13.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    egui::Frame::none()
                                        .fill(os_bg)
                                        .rounding(egui::Rounding::same(99.0))
                                        .inner_margin(egui::Margin::symmetric(7.0, 1.5))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(os_label)
                                                    .size(10.5)
                                                    .strong()
                                                    .color(os_fg),
                                            );
                                        });
                                });
                                ui.label(
                                    egui::RichText::new(format!("{addr}:{}", peer.port))
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if selected {
                                    icons::check_circle(ui, 20.0, BLUE);
                                }
                            });
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if resp.clicked() {
                    self.selected_peer = Some(peer.name.clone());
                }
                ui.add_space(6.0);
            }
        }
        self.ip_input_ui(ui);
    }

    fn ip_input_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        card_frame().inner_margin(egui::Margin::same(14.0)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                egui::RichText::new("IP 직접 입력 · 페어링 PIN")
                    .size(12.5)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(6.0);
            let default_port = self.config.as_ref().map(|c| c.port).unwrap_or(53317);
            let parsed = parse_target(&self.ip_input, default_port);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.ip_input)
                        .hint_text("192.168.0.10 또는 192.168.0.10:53317")
                        .desired_width((ui.available_width() - 210.0).max(160.0)),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.send_pin)
                        .hint_text("PIN (선택)")
                        .desired_width(96.0),
                );
                let enabled = !self.sending && !self.staged.is_empty() && parsed.is_some();
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(
                            egui::RichText::new("IP로 전송").color(egui::Color32::WHITE),
                        )
                        .fill(BLUE),
                    )
                    .clicked()
                {
                    if let Some(addr) = parsed {
                        let label = self.ip_input.trim().to_string();
                        self.start_send_to(addr, label);
                    }
                }
            });
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new("같은 네트워크의 기기 IP와 포트(기본 53317)를 입력하세요. 수신 측에 PIN이 있으면 함께 입력합니다.")
                    .size(11.0)
                    .color(TEXT_MUTED),
            );
        });
    }

    fn text_share_ui(&mut self, ui: &mut egui::Ui) {
        card_frame().inner_margin(egui::Margin::same(14.0)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::chat(ui, 15.0, BLUE);
                ui.label(
                    egui::RichText::new("텍스트 / 클립보드 빠른 전송")
                        .size(13.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
            });
            ui.add_space(6.0);
            let has_target = self.resolve_active_target().is_some();
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.text_input)
                        .hint_text("보낼 텍스트나 링크를 붙여넣으세요 (Ctrl+V)")
                        .desired_width((ui.available_width() - 108.0).max(160.0)),
                );
                let enabled = !self.sending && !self.text_input.trim().is_empty() && has_target;
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(
                            egui::RichText::new("텍스트 전송").color(egui::Color32::WHITE),
                        )
                        .fill(BLUE),
                    )
                    .clicked()
                {
                    self.start_send_text();
                }
            });
        });
    }

    fn history_ui(&mut self, ui: &mut egui::Ui) {
        if self.history.is_empty() {
            return;
        }
        let mut copied_msg: Option<String> = None;
        egui::CollapsingHeader::new(
            egui::RichText::new(format!("전송 기록 ({}개)", self.history.len()))
                .size(12.5)
                .color(TEXT_MUTED),
        )
        .default_open(false)
        .show(ui, |ui| {
            card_frame().inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("최근 {}개", self.history.len()))
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("전체 지우기").clicked() {
                            state::clear_history(&self.home);
                            self.history.clear();
                        }
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(170.0).show(ui, |ui| {
                    let entries: Vec<state::HistoryEntry> = self.history.iter().rev().take(30).cloned().collect();
                    for entry in &entries {
                        ui.horizontal(|ui| {
                            let is_recv = entry.direction == "receive";
                            if is_recv {
                                icons::arrow_circle(ui, 22.0, true, BLUE, BLUE_SOFT);
                            } else {
                                icons::arrow_circle(ui, 22.0, false, PURPLE, PURPLE_SOFT);
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                let title = if let Some(txt) = &entry.text {
                                    let snippet: String = txt.trim().chars().take(60).collect();
                                    format!("{} · [텍스트] {}", entry.peer, snippet)
                                } else {
                                    format!("{} · {}", entry.peer, entry.files.join(", "))
                                };
                                ui.label(egui::RichText::new(title).size(12.5).color(TEXT_PRIMARY));
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {} · {}",
                                        format_ts(entry.at),
                                        if is_recv { "수신" } else { "송신" },
                                        format_bytes(entry.total_bytes)
                                    ))
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                                );
                            });
                            if entry.ok {
                                if let Some(txt) = &entry.text {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("복사").clicked() {
                                            ui.ctx().copy_text(txt.clone());
                                            copied_msg = Some("클립보드에 복사했습니다.".to_string());
                                        }
                                    });
                                } else if let Some(dest) = &entry.dest_dir {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("폴더 열기").clicked() {
                                            let path = std::path::PathBuf::from(dest);
                                            let _ = std::fs::create_dir_all(&path);
                                            velodrop_core::updater::open_path(&path);
                                        }
                                    });
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
            });
        });
        if let Some(msg) = copied_msg {
            self.log(msg);
        }
    }

    fn progress_ui(&self, ui: &mut egui::Ui) {
        // (title, caption, fraction)
        let mut card: Option<(String, String, f32)> = None;
        if self.sending {
            let (done, total, file, speed) = self
                .send_progress
                .lock()
                .map(|g| (*g).clone())
                .unwrap_or_default();
            let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
            let speed_txt = if speed >= 1024.0 { format!(" · {}", format_speed(speed)) } else { String::new() };
            card = Some((
                "전송 중".to_string(),
                format!("{file} · {} / {}{speed_txt}", format_bytes(done), format_bytes(total)),
                frac,
            ));
        } else if let Some(p) = latest_progress(&self.home) {
            if (p.state == "receiving" || p.state == "sending")
                && p.total_bytes > 0
                && p.done_bytes < p.total_bytes
            {
                let speed_txt = if p.speed_bps > 0 {
                    format!(" · {}", format_speed(p.speed_bps as f64))
                } else {
                    String::new()
                };
                card = Some((
                    "수신 중".to_string(),
                    format!(
                        "{} · {} / {}{speed_txt}",
                        p.current_file,
                        format_bytes(p.done_bytes),
                        format_bytes(p.total_bytes)
                    ),
                    p.done_bytes as f32 / p.total_bytes as f32,
                ));
            }
        }
        if let Some((title, caption, frac)) = card {
            let pct = (frac * 100.0) as u32;
            card_frame().inner_margin(egui::Margin::same(14.0)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(title).strong().color(TEXT_PRIMARY));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{pct}%")).strong().color(BLUE));
                    });
                });
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(frac).desired_width(f32::INFINITY));
                ui.add_space(4.0);
                ui.label(egui::RichText::new(caption).size(11.5).color(TEXT_MUTED));
            });
            ui.add_space(10.0);
        }
    }

    fn send_button_ui(&mut self, ui: &mut egui::Ui) {
        let title = if self.sending {
            "전송 중…".to_string()
        } else if self.staged.is_empty() {
            "파일을 먼저 놓으세요".to_string()
        } else if let Some(name) = &self.selected_peer {
            format!("{name}에게 보내기")
        } else {
            "기기를 선택하세요".to_string()
        };
        let enabled = !self.sending && self.selected_peer.is_some() && !self.staged.is_empty();
        let button = egui::Button::new(
            egui::RichText::new(title)
                .size(14.5)
                .strong()
                .color(egui::Color32::WHITE),
        )
        .fill(if enabled { BLUE } else { egui::Color32::from_rgb(148, 163, 184) })
        .rounding(egui::Rounding::same(10.0))
        .min_size(egui::vec2(ui.available_width(), 44.0));
        if ui.add_enabled(enabled, button).clicked() {
            self.start_send();
        }
    }

    fn settings_modal(&mut self, ctx: &egui::Context) {
        egui::Window::new("설정")
            .id(egui::Id::new("settings-dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.label(egui::RichText::new("기기 이름").size(11.0).color(egui::Color32::GRAY));
                ui.add(egui::TextEdit::singleline(&mut self.edit_name).desired_width(f32::INFINITY));
                ui.add_space(10.0);
                ui.label(egui::RichText::new("다운로드 폴더").size(11.0).color(egui::Color32::GRAY));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.edit_dir).desired_width(240.0));
                    if ui.button("선택…").clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            self.edit_dir = folder.display().to_string();
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(egui::RichText::new("페어링 PIN (선택)").size(11.0).color(egui::Color32::GRAY));
                ui.add(egui::TextEdit::singleline(&mut self.edit_pin).hint_text("비워 두면 PIN 없이 받습니다").desired_width(f32::INFINITY));
                ui.label(
                    egui::RichText::new("PIN을 설정하면 보내는 쪽이 같은 PIN을 입력해야만 전송됩니다")
                        .size(11.0)
                        .color(egui::Color32::GRAY),
                );
                ui.add_space(10.0);
                ui.checkbox(&mut self.edit_auto, "수신 요청 자동 승인 (신뢰하는 네트워크에서만)");
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("저장하면 데몬이 자동으로 재시작됩니다.")
                        .size(11.0)
                        .color(egui::Color32::GRAY),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("저장").strong().color(egui::Color32::WHITE),
                                )
                                .fill(BLUE),
                            )
                            .clicked()
                        {
                            self.save_settings();
                        }
                        if ui.button("취소").clicked() {
                            self.show_settings = false;
                        }
                    });
                });
            });
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn format_speed(bps: f64) -> String {
    if bps >= 1024.0 * 1024.0 {
        format!("{:.1} MiB/s", bps / 1048576.0)
    } else if bps >= 1024.0 {
        format!("{:.0} KiB/s", bps / 1024.0)
    } else {
        format!("{bps:.0} B/s")
    }
}

/// Format a unix timestamp as `YYYY-MM-DD HH:MM` (civil-from-days algorithm).
fn format_ts(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (hh, mm) = (rem / 3600, (rem % 3600) / 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

fn latest_progress(home: &std::path::Path) -> Option<state::ProgressInfo> {
    let dir = home.join("progress");
    let mut best: Option<(std::time::SystemTime, state::ProgressInfo)> = None;
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let modified = entry.metadata().and_then(|m| m.modified()).ok()?;
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(info) = serde_json::from_str::<state::ProgressInfo>(&text) else {
            continue;
        };
        if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
            best = Some((modified, info));
        }
    }
    best.map(|(_, info)| info)
}

/// Spawn helper: on Windows, run child processes with no console window
/// (CREATE_NO_WINDOW) so a GUI-subsystem parent never flashes a cmd window.
fn no_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        // OpenProcess + GetExitCodeProcess — no child process, so nothing can
        // flash a console window on the 800ms refresh tick.
        extern "system" {
            fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *const core::ffi::c_void;
            fn GetExitCodeProcess(process: *const core::ffi::c_void, exit_code: *mut u32) -> i32;
            fn CloseHandle(handle: *const core::ffi::c_void) -> i32;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE
        }
    }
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
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        true
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = BG;
    visuals.window_fill = egui::Color32::WHITE;
    visuals.window_rounding = egui::Rounding::same(14.0);
    visuals.window_stroke = egui::Stroke::new(1.0_f32, CARD_BORDER);
    visuals.extreme_bg_color = egui::Color32::from_rgb(248, 250, 252);
    visuals.selection.bg_fill = BLUE;
    visuals.hyperlink_color = BLUE;

    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(248, 250, 252);
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(248, 250, 252);
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, CARD_BORDER);
    visuals.widgets.inactive.rounding = egui::Rounding::same(8.0);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(241, 245, 249);
    visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(241, 245, 249);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, BLUE_BORDER);
    visuals.widgets.hovered.rounding = egui::Rounding::same(8.0);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.active.bg_fill = BLUE_SOFT;
    visuals.widgets.active.weak_bg_fill = BLUE_SOFT;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5_f32, BLUE);
    visuals.widgets.active.rounding = egui::Rounding::same(8.0);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, TEXT_PRIMARY);

    let mut style = egui::Style::default();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.interact_size.y = 30.0;
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(13.5, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(13.0, egui::FontFamily::Proportional),
    );
    ctx.set_style(style);
    load_system_cjk_font(ctx);
}

/// egui's bundled font has no CJK glyphs, so load the OS Korean font when
/// present (Malgun Gothic on Windows, AppleGothic on macOS) and put it first
/// in the fallback chain. Purely a runtime read of a system font file.
fn load_system_cjk_font(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\malgun.ttf",
        "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansKR-Regular.ttf",
    ];
    for (i, path) in candidates.iter().enumerate() {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let name = format!("system-cjk-{i}");
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            name.clone(),
            egui::FontData::from_owned(bytes).into(),
        );
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, name.clone());
        defs.families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push(name.clone());
        ctx.set_fonts(defs);
        return;
    }
}


/// Parse a user-typed target: `ip`, `ip:port` or `host:port`.
/// Bare IPs get the configured/default VeloDrop port.
fn parse_target(input: &str, default_port: u16) -> Option<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(addr) = s.parse::<std::net::SocketAddr>() {
        return Some(addr);
    }
    if let Ok(ip) = s.parse::<std::net::IpAddr>() {
        return Some(std::net::SocketAddr::new(ip, default_port));
    }
    s.to_socket_addrs().ok().and_then(|mut it| it.next())
}

#[cfg(test)]
mod tests {
    use super::parse_target;
    use std::net::{IpAddr, SocketAddr};

    #[test]
    fn bare_ip_uses_default_port() {
        let got = parse_target("192.168.0.10", 53317).unwrap();
        assert_eq!(got, SocketAddr::new("192.168.0.10".parse::<IpAddr>().unwrap(), 53317));
    }

    #[test]
    fn ip_with_port() {
        let got = parse_target("192.168.0.10:53318", 53317).unwrap();
        assert_eq!(got.port(), 53318);
    }

    #[test]
    fn loopback_and_invalid() {
        assert!(parse_target("127.0.0.1", 53317).is_some());
        assert!(parse_target("", 53317).is_none());
        assert!(parse_target("not an ip", 53317).is_none());
    }
}

/// Append a line to `velodrop-gui-error.log` next to the executable.
/// With the Windows GUI subsystem there is no console to print to, so this
/// file (plus a MessageBox) is how startup failures become visible.
fn log_error(message: &str) {
    let path = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("velodrop-gui-error.log")));
    if let Some(path) = path {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write;
            let _ = writeln!(file, "{message}");
        }
    }
    eprintln!("{message}");
}

#[cfg(windows)]
fn show_error(message: &str) {
    // MessageBoxA from user32.dll — declared directly to avoid a windows-sys
    // dependency just for this.
    extern "system" {
        fn MessageBoxA(hwnd: *const core::ffi::c_void, text: *const u8, caption: *const u8, utype: u32) -> i32;
    }
    let text = std::ffi::CString::new(message).unwrap_or_default();
    let caption = std::ffi::CString::new("VeloDrop GUI 실행 오류").unwrap_or_default();
    unsafe {
        MessageBoxA(
            core::ptr::null(),
            text.as_ptr() as *const u8,
            caption.as_ptr() as *const u8,
            0x10, // MB_ICONERROR
        );
    }
}

#[cfg(not(windows))]
fn show_error(message: &str) {
    eprintln!("{message}");
}

fn main() {
    // Record panics to the log file instead of vanishing into a GUI-subsystem
    // process with no console.
    std::panic::set_hook(Box::new(|info| {
        log_error(&format!("panic: {info}"));
    }));

    let make_options = |renderer: eframe::Renderer| {
        let mut viewport = egui::ViewportBuilder::default()
            .with_title("VeloDrop")
            .with_inner_size([760.0, 620.0])
            .with_min_inner_size([560.0, 460.0])
            .with_drag_and_drop(true);
        if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
            "../../../apps/linux/velodrop-gui.png"
        )) {
            viewport = viewport.with_icon(std::sync::Arc::new(icon));
        }
        eframe::NativeOptions {
            renderer,
            viewport,
            ..Default::default()
        }
    };

    // Primary: OpenGL (glow). Fallback: wgpu (DX12/DX11 on Windows), which
    // also works in VMs without OpenGL GPU acceleration.
    match eframe::run_native(
        "VeloDrop",
        make_options(eframe::Renderer::Glow),
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    ) {
        Ok(()) => {}
        Err(glow_err) => {
            log_error(&format!("glow renderer failed, falling back to wgpu: {glow_err}"));
            if let Err(wgpu_err) = eframe::run_native(
                "VeloDrop",
                make_options(eframe::Renderer::Wgpu),
                Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
            ) {
                let message = format!(
                    "GUI를 시작할 수 없습니다.\n\nOpenGL(wgpu 폴백 포함) 초기화 실패: {wgpu_err}\n\n자세한 내용은 velodrop-gui-error.log 를 확인하세요."
                );
                log_error(&message);
                show_error(&message);
            }
        }
    }
}
