//! Wire protocol spoken between a VeloDrop sender and receiver over one TCP
//! connection.
//!
//! Conversation (each control message is one JSON object terminated by `\n`,
//! file payloads are raw bytes of exactly the announced size):
//!
//! 1. sender   -> `Offer`     (transfer id, device name, file list with SHA-256)
//! 2. receiver -> `Decision`  (accept / reject — the receiver asks its user first)
//! 3. per file: sender -> `FileStart`, then raw bytes;
//!              receiver -> `Ack` (with SHA-256 verification result)
//! 4. sender   -> `{"done":true}`, receiver -> `{"complete":true}`

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// mDNS service type. Bonjour on macOS and Windows both resolve this.
pub const SERVICE_TYPE: &str = "_velodrop._tcp.local.";
pub const PROTOCOL_VERSION: &str = "2.0";
/// Default listening port (same number LocalSend uses, easy to remember).
pub const DEFAULT_PORT: u16 = 53317;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMeta {
    /// Path relative to the transfer root, always with `/` separators.
    pub rel_path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    pub device_name: String,
    pub os: String,
    pub version: String,
    pub files: Vec<FileMeta>,
    /// Pairing PIN presented by the sender (see AppConfig::pairing_pin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// Optional clipboard/text message payload (when sending plain text instead of files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decision {
    pub accept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Byte offsets for files that already have a partial `.velodrop.part` file
    /// on the receiver (`rel_path -> byte_offset`).
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub resume_offsets: std::collections::HashMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileStart {
    pub rel_path: String,
    pub size: u64,
    pub sha256: String,
    /// Byte offset from which the sender is streaming (0 for a fresh file).
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ack {
    pub ok: bool,
    pub rel_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Unique-enough transfer id without pulling in a uuid dependency.
pub fn new_transfer_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!("{:x}-{}-{}", t, std::process::id(), n)
}

/// OS name sent to the peer and shown in the GUI ("macos" / "windows" / ...).
pub fn os_name() -> &'static str {
    std::env::consts::OS
}

/// Validate a peer-supplied relative path and turn it into a safe `PathBuf`
/// under the destination directory. Rejects absolute paths, `..`, empty
/// components and NUL bytes — a malicious sender must not be able to write
/// outside the downloads folder.
/// Normalize a path string to NFC (composed form). macOS/APFS often yields
/// decomposed (NFD) Hangul filenames — jamo sequences instead of composed
/// syllables — which Windows renders as separated jamo. Normalizing on send
/// and on receive keeps names identical on every platform.
pub fn normalize_rel_path(rel: &str) -> String {
    rel.nfc().collect()
}

pub fn sanitize_rel_path(rel: &str) -> Result<PathBuf, String> {
    let rel_owned = normalize_rel_path(rel);
    let rel: &str = &rel_owned;
    if rel.is_empty() || rel.contains('\0') {
        return Err(format!("invalid path: {rel:?}"));
    }
    let mut out = PathBuf::new();
    // Accept both '/' (our protocol) and '\\' (defensive, Windows-origin names).
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(format!("unsafe path component {part:?} in {rel:?}"));
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return Err(format!("empty path: {rel:?}"));
    }
    // Last line of defence: no root/prefix components at all.
    if out
        .components()
        .any(|c| matches!(c, Component::RootDir | Component::Prefix(_)))
    {
        return Err(format!("absolute path not allowed: {rel:?}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_accepts_plain_relative_paths() {
        assert_eq!(sanitize_rel_path("photo.jpg").unwrap(), PathBuf::from("photo.jpg"));
        assert_eq!(
            sanitize_rel_path("trip/day1/photo.jpg").unwrap(),
            PathBuf::from("trip/day1/photo.jpg")
        );
    }

    #[test]
    fn sanitize_normalizes_decomposed_hangul_to_nfc() {
        // "가" as composed syllable vs decomposed jamo (\u{1100} + \u{1161})
        let decomposed = "\u{1100}\u{1161}.txt";
        let composed = "\u{AC00}.txt";
        assert_eq!(
            sanitize_rel_path(decomposed).unwrap(),
            PathBuf::from(composed)
        );
        assert_eq!(normalize_rel_path(decomposed), composed);
    }

    #[test]
    fn sanitize_rejects_traversal_and_absolute() {
        assert!(sanitize_rel_path("../etc/passwd").is_err());
        assert!(sanitize_rel_path("a/../../b").is_err());
        assert!(sanitize_rel_path("C:\\Windows\\evil.exe").is_err());
        assert!(sanitize_rel_path("").is_err());
    }

    #[test]
    fn offer_json_roundtrip() {
        let offer = Offer {
            id: "1".into(),
            device_name: "Mac".into(),
            os: "macos".into(),
            version: PROTOCOL_VERSION.into(),
            files: vec![FileMeta {
                rel_path: "a.txt".into(),
                size: 3,
                sha256: "x".into(),
            }],
            pin: None,
            text: None,
        };
        let s = serde_json::to_string(&offer).unwrap();
        let back: Offer = serde_json::from_str(&s).unwrap();
        assert_eq!(back.files[0].rel_path, "a.txt");
    }
}
