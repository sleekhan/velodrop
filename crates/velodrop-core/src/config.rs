//! Configuration and on-disk locations.
//!
//! Everything lives under one directory so the Rust daemon, the CLI, the
//! macOS GUI, the Windows GUI and the shell extensions all agree on the
//! paths:
//!
//! ```text
//! ~/.velodrop/
//!   config.json      device name, downloads dir, port, auto-accept
//!   daemon.json      pid/port of the running daemon
//!   peers.json       devices found via mDNS (written by the daemon)
//!   pending/<id>.json    incoming transfer waiting for approval
//!   decisions/<id>.json  {"accept":true} written by GUI/CLI user
//!   progress/<id>.json   transfer progress for the GUI progress bar
//! ```
//!
//! `VELODROP_HOME` overrides the directory (used by tests to run two
//! instances on one machine, and by power users).

use crate::error::{Error, Result};
use crate::protocol::DEFAULT_PORT;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub device_name: String,
    pub downloads_dir: String,
    pub port: u16,
    pub auto_accept: bool,
    /// Seconds to wait for the user to approve an incoming transfer.
    pub approval_timeout_secs: u64,
    /// Optional pairing PIN: when set, senders must present this PIN
    /// (CLI `--pin`, GUI pin field) or the transfer is rejected outright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_pin: Option<String>,
}

fn real_home_dir() -> PathBuf {
    if let Some(h) = std::env::var("HOME").ok().filter(|s| !s.is_empty()) {
        return PathBuf::from(h);
    }
    if let Some(h) = std::env::var("USERPROFILE").ok().filter(|s| !s.is_empty()) {
        return PathBuf::from(h);
    }
    PathBuf::from(".")
}

/// The VeloDrop state directory (`~/.velodrop` unless overridden).
pub fn velodrop_home() -> PathBuf {
    if let Some(h) = std::env::var("VELODROP_HOME").ok().filter(|s| !s.is_empty()) {
        return PathBuf::from(h);
    }
    real_home_dir().join(".velodrop")
}

pub fn default_device_name() -> String {
    for var in ["VELODROP_DEVICE_NAME", "COMPUTERNAME", "HOSTNAME"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().trim_end_matches(".local").to_string();
            if !v.is_empty() {
                return v;
            }
        }
    }
    // macOS does not always set HOSTNAME; ask the system.
    let mut hostname_cmd = std::process::Command::new("hostname");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        hostname_cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    if let Ok(out) = hostname_cmd.output() {
        let name = String::from_utf8_lossy(&out.stdout)
            .trim()
            .trim_end_matches(".local")
            .to_string();
        if !name.is_empty() {
            return name;
        }
    }
    format!("{}-{}", crate::protocol::os_name(), std::process::id())
}

impl AppConfig {
    pub fn new_default() -> Self {
        let downloads = if std::env::var_os("VELODROP_HOME").is_some() {
            velodrop_home().join("downloads")
        } else {
            real_home_dir().join("Downloads").join("VeloDrop")
        };
        AppConfig {
            device_name: default_device_name(),
            downloads_dir: downloads.to_string_lossy().into_owned(),
            port: DEFAULT_PORT,
            auto_accept: false,
            pairing_pin: None,
            approval_timeout_secs: std::env::var("VELODROP_APPROVAL_TIMEOUT_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(120),
        }
    }

    pub fn path(home: &std::path::Path) -> PathBuf {
        home.join("config.json")
    }

    pub fn load(home: &std::path::Path) -> Self {
        let path = Self::path(home);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| Self::new_default()),
            Err(_) => Self::new_default(),
        }
    }

    pub fn save(&self, home: &std::path::Path) -> Result<PathBuf> {
        std::fs::create_dir_all(home)?;
        let path = Self::path(home);
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::Protocol(format!("serialize config: {e}")))?;
        std::fs::write(&path, text)?;
        Ok(path)
    }
}
