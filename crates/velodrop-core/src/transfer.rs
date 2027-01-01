//! File transfer engine: collect files (recursively, with SHA-256), send
//! them over one TCP connection, and receive them after user approval.
//!
//! Approval is abstracted behind [`Approver`] so the same receive loop can
//! serve the interactive CLI prompt, the daemon's file-based decisions
//! (GUI clicks "accept") and tests.

use crate::error::{Error, Result};
use crate::protocol::{
    new_transfer_id, normalize_rel_path, os_name, sanitize_rel_path, Ack, Decision, FileMeta,
    FileStart, Offer,
    PROTOCOL_VERSION,
};
use sha2::{Digest, Sha256};
use crate::state;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};

const CHUNK: usize = 64 * 1024;

/// Progress callback: (transfer_id, bytes_done, bytes_total, current_file).
pub type ProgressFn<'a> = &'a mut (dyn FnMut(&str, u64, u64, &str) + Send);

#[derive(Debug, Clone)]
pub struct SendReport {
    pub transfer_id: String,
    pub files: usize,
    pub total_bytes: u64,
    pub peer: SocketAddr,
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Expand user-supplied paths (files or directories) into a flat list of
/// (absolute path, relative path) pairs. Directory trees are preserved:
/// sending `/photos` yields `photos/...` on the receiver.
pub fn collect_files(inputs: &[PathBuf]) -> Result<Vec<(PathBuf, FileMeta)>> {
    let mut out: Vec<(PathBuf, FileMeta)> = Vec::new();
    for input in inputs {
        if !input.exists() {
            return Err(Error::NotFound(input.display().to_string()));
        }
        let abs = std::fs::canonicalize(input).unwrap_or_else(|_| input.clone());
        let base_name = abs
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        if abs.is_file() {
            out.push((
                abs.clone(),
                FileMeta {
                    rel_path: normalize_rel_path(&base_name),
                    size: std::fs::metadata(&abs)?.len(),
                    sha256: sha256_file(&abs)?,
                },
            ));
        } else if abs.is_dir() {
            append_dir(&abs, &base_name, &mut out)?;
        }
        // Symlinks to files are followed by canonicalize above; dangling
        // links simply don't exist and error out earlier.
    }
    if out.is_empty() {
        return Err(Error::Protocol("no files to send".into()));
    }
    out.sort_by(|a, b| a.1.rel_path.cmp(&b.1.rel_path));
    Ok(out)
}

fn append_dir(root: &Path, rel_root: &str, out: &mut Vec<(PathBuf, FileMeta)>) -> Result<()> {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let rel = path
                .strip_prefix(root.parent().unwrap_or(root))
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let rel = if rel_root.is_empty() { rel } else { rel };
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push((
                    path.clone(),
                    FileMeta {
                        rel_path: normalize_rel_path(&rel),
                        size: std::fs::metadata(&path)?.len(),
                        sha256: sha256_file(&path)?,
                    },
                ));
            }
        }
    }
    Ok(())
}

fn write_line<W: Write>(w: &mut W, value: &impl serde::Serialize) -> Result<()> {
    let mut text = serde_json::to_string(value)
        .map_err(|e| Error::Protocol(format!("serialize: {e}")))?;
    text.push('\n');
    w.write_all(text.as_bytes())?;
    w.flush()?;
    Ok(())
}

fn read_line<R: std::io::BufRead>(r: &mut R) -> Result<String> {
    let mut line = String::new();
    let n = r.read_line(&mut line)?;
    if n == 0 {
        return Err(Error::Protocol("connection closed by peer".into()));
    }
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

/// Send `paths` to `target`. Blocks until the receiver accepts/rejects and
/// all files are acknowledged.
pub fn send_files(
    target: SocketAddr,
    device_name: &str,
    paths: &[PathBuf],
    pin: Option<&str>,
    history_home: &Path,
    progress: ProgressFn,
) -> Result<SendReport> {
    let collected = collect_files(paths)?;
    let total: u64 = collected.iter().map(|(_, m)| m.size).sum();
    let id = new_transfer_id();
    let offer = Offer {
        id: id.clone(),
        device_name: device_name.to_string(),
        os: os_name().to_string(),
        version: PROTOCOL_VERSION.to_string(),
        files: collected.iter().map(|(_, m)| m.clone()).collect(),
        pin: pin.map(|s| s.to_string()),
    };

    let stream = TcpStream::connect(target)
        .map_err(|e| Error::Protocol(format!("connect to {target}: {e}")))?;
    stream.set_nodelay(true).ok();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(300)))
        .ok();
    let mut writer = BufWriter::new(stream.try_clone()?);
    let mut reader = BufReader::new(stream);

    write_line(&mut writer, &offer)?;
    let decision_text = read_line(&mut reader)?;
    let decision: Decision = serde_json::from_str(&decision_text)
        .map_err(|e| Error::Protocol(format!("bad decision from peer: {e}")))?;
    if !decision.accept {
        return Err(Error::Rejected(
            decision.reason.unwrap_or_else(|| "user rejected the transfer".into()),
        ));
    }

    let mut done: u64 = 0;
    for (path, meta) in &collected {
        let start = FileStart {
            rel_path: meta.rel_path.clone(),
            size: meta.size,
            sha256: meta.sha256.clone(),
        };
        write_line(&mut writer, &start)?;
        let mut file = File::open(path)?;
        let mut remaining = meta.size;
        let mut buf = vec![0u8; CHUNK];
        while remaining > 0 {
            let want = remaining.min(CHUNK as u64) as usize;
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                return Err(Error::Protocol(format!("file changed size while sending: {}", path.display())));
            }
            writer.write_all(&buf[..n])?;
            remaining -= n as u64;
            done += n as u64;
            progress(&id, done, total, &meta.rel_path);
        }
        writer.flush()?;
        let ack_text = read_line(&mut reader)?;
        let ack: Ack = serde_json::from_str(&ack_text)
            .map_err(|e| Error::Protocol(format!("bad ack from peer: {e}")))?;
        if !ack.ok {
            return Err(Error::Protocol(format!(
                "receiver failed on {}: {}",
                meta.rel_path,
                ack.error.unwrap_or_else(|| "unknown".into())
            )));
        }
    }

    // {"done":true}
    writer.write_all(b"{\"done\":true}\n")?;
    writer.flush()?;
    let _ = read_line(&mut reader); // {"complete":true} — best effort

    state::append_history(
        history_home,
        state::HistoryEntry {
            id: id.clone(),
            at: state::now_secs(),
            direction: "send".to_string(),
            peer: target.to_string(),
            files: collected.iter().map(|(_, m)| m.rel_path.clone()).collect(),
            total_bytes: total,
            dest_dir: None,
            ok: true,
        },
    );
    Ok(SendReport {
        transfer_id: id,
        files: collected.len(),
        total_bytes: total,
        peer: target,
    })
}

/// Who decides whether an incoming transfer is accepted.
pub trait Approver: Send {
    fn approve(&mut self, offer: &Offer, from: &str) -> bool;
}

pub struct AutoApprover(pub bool);
impl Approver for AutoApprover {
    fn approve(&mut self, _offer: &Offer, _from: &str) -> bool {
        self.0
    }
}

/// Handle one incoming connection: read the offer, ask `approver`, then
/// stream files into `downloads_dir/<sender name>/`.
pub fn handle_connection(
    stream: TcpStream,
    downloads_dir: &Path,
    history_home: Option<&Path>,
    approver: &mut dyn Approver,
    progress: ProgressFn,
) -> Result<String> {
    stream.set_nodelay(true).ok();
    let from = stream
        .peer_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| "unknown".into());
    let mut writer = BufWriter::new(stream.try_clone()?);
    let mut reader = BufReader::new(stream);

    let offer_text = read_line(&mut reader)?;
    let offer: Offer = serde_json::from_str(&offer_text)
        .map_err(|e| Error::Protocol(format!("bad offer: {e}")))?;
    let mut offer = offer;
    for f in &mut offer.files {
        f.rel_path = normalize_rel_path(&f.rel_path);
    }
    if offer.files.is_empty() {
        let _ = write_line(&mut writer, &Decision { accept: false, reason: Some("no files".into()) });
        return Err(Error::Protocol("offer contained no files".into()));
    }

    let accept = approver.approve(&offer, &from);
    write_line(
        &mut writer,
        &Decision {
            accept,
            reason: if accept { None } else { Some("rejected by user".into()) },
        },
    )?;
    if !accept {
        return Ok(offer.id);
    }

    let sender_dir = sanitize_rel_path(&offer.device_name).unwrap_or_else(|_| PathBuf::from("unknown-device"));
    let sender_root = downloads_dir.join(sender_dir);
    std::fs::create_dir_all(&sender_root)?;

    let total: u64 = offer.files.iter().map(|f| f.size).sum();
    let mut done: u64 = 0;
    for expected in &offer.files {
        let start_text = read_line(&mut reader)?;
        let start: FileStart = serde_json::from_str(&start_text)
            .map_err(|e| Error::Protocol(format!("bad file start: {e}")))?;
        let rel = sanitize_rel_path(&start.rel_path)
            .map_err(|e| Error::Protocol(format!("refusing unsafe path: {e}")))?;
        let dest = uniquify(&sender_root.join(&rel));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&dest)?;
        let mut hasher = Sha256::new();
        let mut remaining = start.size;
        let mut buf = vec![0u8; CHUNK];
        let mut io_error: Option<String> = None;
        while remaining > 0 {
            let want = remaining.min(CHUNK as u64) as usize;
            match reader.read(&mut buf[..want]) {
                Ok(0) => {
                    io_error = Some("connection closed mid-file".into());
                    break;
                }
                Ok(n) => {
                    if let Err(e) = out.write_all(&buf[..n]) {
                        io_error = Some(format!("write failed: {e}"));
                        break;
                    }
                    hasher.update(&buf[..n]);
                    remaining -= n as u64;
                    done += n as u64;
                    progress(&offer.id, done, total, &start.rel_path);
                }
                Err(e) => {
                    io_error = Some(format!("read failed: {e}"));
                    break;
                }
            }
        }
        drop(out);
        let digest = hex(&hasher.finalize());
        let ok = io_error.is_none() && remaining == 0 && digest == start.sha256;
        if !ok {
            let _ = std::fs::remove_file(&dest);
        }
        let ack = Ack {
            ok,
            rel_path: start.rel_path.clone(),
            error: io_error.clone().or_else(|| {
                if ok { None } else { Some(format!("sha256 mismatch (expected {}, got {})", start.sha256, digest)) }
            }),
        };
        write_line(&mut writer, &ack)?;
        if !ok {
            return Err(Error::Protocol(format!(
                "transfer of {} failed: {}",
                expected.rel_path,
                ack.error.unwrap_or_default()
            )));
        }
    }

    let _ = read_line(&mut reader); // {"done":true}
    let _ = writer.write_all(b"{\"complete\":true}\n");
    progress(&offer.id, total, total, "");
    let _ = writer.flush();
    if let Some(home) = history_home {
        state::append_history(
            home,
            state::HistoryEntry {
                id: offer.id.clone(),
                at: state::now_secs(),
                direction: "receive".to_string(),
                peer: offer.device_name.clone(),
                files: offer.files.iter().map(|f| f.rel_path.clone()).collect(),
                total_bytes: total,
                dest_dir: Some(sender_root.to_string_lossy().into_owned()),
                ok: true,
            },
        );
    }
    Ok(offer.id)
}

/// Shared progress sink for the listener loop:
/// (transfer_id, current_file, done_bytes, total_bytes).
pub type SharedProgress = std::sync::Arc<dyn Fn(&str, &str, u64, u64) + Send + Sync>;

/// Run the accept loop on an already-bound listener (used by `receive` and
/// by the daemon). Each connection gets its own thread; `make_approver`
/// creates a fresh approver per connection.
pub fn serve_listener<F>(
    listener: TcpListener,
    downloads_dir: &Path,
    history_home: Option<PathBuf>,
    mut make_approver: F,
    on_progress: SharedProgress,
) where
    F: FnMut() -> Box<dyn Approver>,
{
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let downloads = downloads_dir.to_path_buf();
                let history_home = history_home.clone();
                let mut approver = make_approver();
                let on_progress = on_progress.clone();
                std::thread::spawn(move || {
                    let mut progress = |id: &str, done: u64, total: u64, file: &str| {
                        on_progress(id, file, done, total);
                    };
                    match handle_connection(stream, &downloads, history_home.as_deref(), approver.as_mut(), &mut progress) {
                        Ok(id) => eprintln!("transfer {id} finished"),
                        Err(e) => eprintln!("transfer failed: {e}"),
                    }
                });
            }
            Err(e) => eprintln!("accept error: {e}"),
        }
    }
}

/// If `path` exists, insert ` (1)`, ` (2)`, … before the extension.
pub fn uniquify(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..10000 {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_path_buf()
}
