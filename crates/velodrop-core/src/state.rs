//! File-based IPC between the daemon, CLI and native GUIs.
//!
//! The daemon writes `peers.json`, `pending/<id>.json` and
//! `progress/<id>.json`; the GUI/CLI reads them and writes
//! `decisions/<id>.json`. This keeps the native apps thin: they never talk
//! to the daemon over a socket, they shell out to `velodrop` only for the
//! actual send operation.

use crate::protocol::FileMeta;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInfo {
    pub name: String,
    pub host: String,
    pub addrs: Vec<String>,
    pub port: u16,
    pub os: String,
    pub version: String,
    pub last_seen: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingRequest {
    pub id: String,
    pub from_name: String,
    pub from_addr: String,
    pub files: Vec<FileMeta>,
    pub total_bytes: u64,
    pub received_at: u64,
    /// Short preview when the incoming transfer is a text/clipboard snippet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionFile {
    pub accept: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub pid: u32,
    pub port: u16,
    pub device_name: String,
    pub started_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressInfo {
    pub transfer_id: String,
    pub current_file: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub state: String, // "waiting" | "receiving" | "sending" | "done" | "rejected" | "error"
    #[serde(default)]
    pub speed_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub at: u64,
    pub direction: String, // "send" | "receive"
    pub peer: String,
    pub files: Vec<String>,
    pub total_bytes: u64,
    pub dest_dir: Option<String>,
    pub ok: bool,
    /// Present when this entry represents a text/clipboard transfer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write JSON via a temp file + rename so readers never see a torn file.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

// --- daemon.json ---------------------------------------------------------

pub fn daemon_info_path(home: &Path) -> PathBuf {
    home.join("daemon.json")
}

pub fn write_daemon_info(home: &Path, info: &DaemonInfo) {
    let _ = write_json(&daemon_info_path(home), info);
}

pub fn read_daemon_info(home: &Path) -> Option<DaemonInfo> {
    read_json(&daemon_info_path(home))
}

pub fn clear_daemon_info(home: &Path) {
    let _ = std::fs::remove_file(daemon_info_path(home));
}

// --- peers.json ----------------------------------------------------------

pub fn peers_path(home: &Path) -> PathBuf {
    home.join("peers.json")
}

pub fn write_peers(home: &Path, peers: &[PeerInfo]) {
    let _ = write_json(&peers_path(home), &peers);
}

pub fn read_peers(home: &Path) -> Vec<PeerInfo> {
    read_json(&peers_path(home)).unwrap_or_default()
}

/// Like [`read_peers`], but returns `None` if `peers.json` could not be read
/// (e.g. a transient Windows sharing violation during rename) so callers can
/// keep their previous in-memory list instead of flickering to empty.
pub fn try_read_peers(home: &Path) -> Option<Vec<PeerInfo>> {
    read_json(&peers_path(home))
}

// --- pending/ + decisions/ ----------------------------------------------

pub fn pending_dir(home: &Path) -> PathBuf {
    home.join("pending")
}

pub fn decisions_dir(home: &Path) -> PathBuf {
    home.join("decisions")
}

pub fn pending_path(home: &Path, id: &str) -> PathBuf {
    pending_dir(home).join(format!("{id}.json"))
}

pub fn decision_path(home: &Path, id: &str) -> PathBuf {
    decisions_dir(home).join(format!("{id}.json"))
}

pub fn write_pending(home: &Path, req: &PendingRequest) {
    let _ = write_json(&pending_path(home, &req.id), req);
}

pub fn remove_pending(home: &Path, id: &str) {
    let _ = std::fs::remove_file(pending_path(home, id));
    let _ = std::fs::remove_file(decision_path(home, id));
}

pub fn list_pending(home: &Path) -> Vec<PendingRequest> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(pending_dir(home)) {
        for e in entries.flatten() {
            if let Some(req) = read_json::<PendingRequest>(&e.path()) {
                out.push(req);
            }
        }
    }
    out.sort_by_key(|r| r.received_at);
    out
}

pub fn write_decision(home: &Path, id: &str, accept: bool) -> std::io::Result<PathBuf> {
    let path = decision_path(home, id);
    write_json(&path, &DecisionFile { accept })?;
    Ok(path)
}

pub fn read_decision(home: &Path, id: &str) -> Option<bool> {
    read_json::<DecisionFile>(&decision_path(home, id)).map(|d| d.accept)
}

// --- progress/<id>.json ---------------------------------------------------

pub fn write_progress(home: &Path, progress: &ProgressInfo) {
    let _ = write_json(
        &home.join("progress").join(format!("{}.json", progress.transfer_id)),
        progress,
    );
}

// --- history.json --------------------------------------------------------

pub fn history_path(home: &Path) -> PathBuf {
    home.join("history.json")
}

pub fn read_history(home: &Path) -> Vec<HistoryEntry> {
    read_json(&history_path(home)).unwrap_or_default()
}

pub fn append_history(home: &Path, entry: HistoryEntry) {
    let mut list = read_history(home);
    list.push(entry);
    if list.len() > 100 {
        let excess = list.len() - 100;
        list.drain(..excess);
    }
    let _ = write_json(&history_path(home), &list);
}

pub fn clear_history(home: &Path) {
    let _ = std::fs::remove_file(history_path(home));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_decision_roundtrip() {
        let dir = std::env::temp_dir().join(format!("velodrop-test-{}", std::process::id()));
        let req = PendingRequest {
            id: "abc".into(),
            from_name: "Other".into(),
            from_addr: "127.0.0.1:1".into(),
            files: vec![],
            total_bytes: 0,
            received_at: now_secs(),
            text_preview: None,
        };
        write_pending(&dir, &req);
        assert_eq!(list_pending(&dir).len(), 1);
        write_decision(&dir, "abc", true).unwrap();
        assert_eq!(read_decision(&dir, "abc"), Some(true));
        remove_pending(&dir, "abc");
        assert!(list_pending(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_append_read_clear() {
        let dir = std::env::temp_dir().join(format!("velodrop-hist-{}", std::process::id()));
        clear_history(&dir);
        append_history(&dir, HistoryEntry {
            id: "1".into(), at: now_secs(), direction: "receive".into(),
            peer: "Other".into(), files: vec!["a.txt".into()], total_bytes: 3,
            dest_dir: Some("/tmp/x".into()), ok: true, text: None,
        });
        let list = read_history(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].peer, "Other");
        clear_history(&dir);
        assert!(read_history(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
