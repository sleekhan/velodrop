//! File transfer engine: collect files (recursively, with SHA-256), send
//! them over one TCP connection, and receive them after user approval.
//!
//! Approval is abstracted behind [`Approver`] so the same receive loop can
//! serve the interactive CLI prompt, the daemon's file-based decisions
//! (GUI clicks "accept") and tests.

use crate::crypto;
use crate::error::{Error, Result};
use crate::protocol::{
    new_transfer_id, normalize_rel_path, os_name, sanitize_rel_path, Ack, Decision, FileMeta,
    FileStart, Offer,
    PROTOCOL_VERSION,
};
use sha2::{Digest, Sha256};
use crate::state;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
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

/// Staging path for an in-progress (and resumable) file download.
/// Includes a 12-char prefix of the expected SHA-256 so an edited file with the
/// same name will never resume against stale partial bytes.
pub fn part_path_for(sender_root: &Path, rel: &Path, sha256: &str) -> PathBuf {
    let dest = sender_root.join(rel);
    let prefix: String = sha256
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(12)
        .collect();
    let tag = if prefix.is_empty() { "part".to_string() } else { prefix };
    let fname = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    dest.with_file_name(format!(".{fname}.{tag}.velodrop.part"))
}

/// Send `paths` to `target` over an E2E encrypted channel (X25519 +
/// ChaCha20-Poly1305). Automatically resumes partially received files if the
/// receiver reports `resume_offsets`.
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
        text: None,
    };

    let stream = TcpStream::connect(target)
        .map_err(|e| Error::Protocol(format!("connect to {target}: {e}")))?;
    stream.set_nodelay(true).ok();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(300)))
        .ok();
    let (tr_read, tr_write) = crypto::client_handshake(stream)?;
    let mut writer = BufWriter::new(tr_write);
    let mut reader = BufReader::new(tr_read);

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
        let mut offset = decision
            .resume_offsets
            .get(&meta.rel_path)
            .copied()
            .unwrap_or(0);
        if offset >= meta.size {
            offset = 0;
        }
        let start = FileStart {
            rel_path: meta.rel_path.clone(),
            size: meta.size,
            sha256: meta.sha256.clone(),
            offset,
        };
        write_line(&mut writer, &start)?;
        let mut file = File::open(path)?;
        if offset > 0 {
            file.seek(SeekFrom::Start(offset))?;
            done += offset;
            progress(&id, done, total, &meta.rel_path);
        }
        let mut remaining = meta.size - offset;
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
            text: None,
        },
    );
    Ok(SendReport {
        transfer_id: id,
        files: collected.len(),
        total_bytes: total,
        peer: target,
    })
}

/// Send a plain-text / clipboard snippet to `target` over an E2E encrypted channel.
pub fn send_text(
    target: SocketAddr,
    device_name: &str,
    text: &str,
    pin: Option<&str>,
    history_home: &Path,
) -> Result<SendReport> {
    if text.is_empty() {
        return Err(Error::Protocol("cannot send empty text".into()));
    }
    let id = new_transfer_id();
    let offer = Offer {
        id: id.clone(),
        device_name: device_name.to_string(),
        os: os_name().to_string(),
        version: PROTOCOL_VERSION.to_string(),
        files: vec![],
        pin: pin.map(|s| s.to_string()),
        text: Some(text.to_string()),
    };

    let stream = TcpStream::connect(target)
        .map_err(|e| Error::Protocol(format!("connect to {target}: {e}")))?;
    stream.set_nodelay(true).ok();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(300)))
        .ok();
    let (tr_read, tr_write) = crypto::client_handshake(stream)?;
    let mut writer = BufWriter::new(tr_write);
    let mut reader = BufReader::new(tr_read);

    write_line(&mut writer, &offer)?;
    let decision_text = read_line(&mut reader)?;
    let decision: Decision = serde_json::from_str(&decision_text)
        .map_err(|e| Error::Protocol(format!("bad decision from peer: {e}")))?;
    if !decision.accept {
        return Err(Error::Rejected(
            decision.reason.unwrap_or_else(|| "user rejected the transfer".into()),
        ));
    }

    writer.write_all(b"{\"done\":true}\n")?;
    writer.flush()?;
    let _ = read_line(&mut reader); // {"complete":true}

    let bytes = text.len() as u64;
    state::append_history(
        history_home,
        state::HistoryEntry {
            id: id.clone(),
            at: state::now_secs(),
            direction: "send".to_string(),
            peer: target.to_string(),
            files: vec!["[텍스트]".to_string()],
            total_bytes: bytes,
            dest_dir: None,
            ok: true,
            text: Some(text.to_string()),
        },
    );
    Ok(SendReport {
        transfer_id: id,
        files: 0,
        total_bytes: bytes,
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
    let (tr_read, tr_write, _encrypted) = crypto::server_handshake(stream)?;
    let mut writer = BufWriter::new(tr_write);
    let mut reader = BufReader::new(tr_read);

    let offer_text = read_line(&mut reader)?;
    let offer: Offer = serde_json::from_str(&offer_text)
        .map_err(|e| Error::Protocol(format!("bad offer: {e}")))?;
    let mut offer = offer;
    for f in &mut offer.files {
        f.rel_path = normalize_rel_path(&f.rel_path);
    }

    // Text / clipboard transfer (no files, text payload present).
    if offer.files.is_empty() {
        if let Some(ref text_payload) = offer.text {
            let accept = approver.approve(&offer, &from);
            write_line(
                &mut writer,
                &Decision {
                    accept,
                    reason: if accept { None } else { Some("rejected by user".into()) },
                    resume_offsets: HashMap::new(),
                },
            )?;
            if !accept {
                return Ok(offer.id);
            }
            let _ = read_line(&mut reader); // {"done":true}
            let _ = writer.write_all(b"{\"complete\":true}\n");
            let _ = writer.flush();
            if let Some(home) = history_home {
                state::append_history(
                    home,
                    state::HistoryEntry {
                        id: offer.id.clone(),
                        at: state::now_secs(),
                        direction: "receive".to_string(),
                        peer: offer.device_name.clone(),
                        files: vec!["[텍스트]".to_string()],
                        total_bytes: text_payload.len() as u64,
                        dest_dir: None,
                        ok: true,
                        text: Some(text_payload.clone()),
                    },
                );
            }
            return Ok(offer.id);
        }
        let _ = write_line(
            &mut writer,
            &Decision {
                accept: false,
                reason: Some("no files".into()),
                resume_offsets: HashMap::new(),
            },
        );
        return Err(Error::Protocol("offer contained no files".into()));
    }

    let accept = approver.approve(&offer, &from);
    if !accept {
        write_line(
            &mut writer,
            &Decision {
                accept: false,
                reason: Some("rejected by user".into()),
                resume_offsets: HashMap::new(),
            },
        )?;
        return Ok(offer.id);
    }

    let sender_dir = sanitize_rel_path(&offer.device_name).unwrap_or_else(|_| PathBuf::from("unknown-device"));
    let sender_root = downloads_dir.join(sender_dir);
    std::fs::create_dir_all(&sender_root)?;

    // Check for any existing `.velodrop.part` files so interrupted transfers resume seamlessly.
    let mut resume_offsets: HashMap<String, u64> = HashMap::new();
    for f in &offer.files {
        if let Ok(rel) = sanitize_rel_path(&f.rel_path) {
            let part = part_path_for(&sender_root, &rel, &f.sha256);
            if let Ok(meta) = std::fs::metadata(&part) {
                let len = meta.len();
                if len > 0 && len < f.size {
                    resume_offsets.insert(f.rel_path.clone(), len);
                }
            }
        }
    }

    write_line(
        &mut writer,
        &Decision {
            accept: true,
            reason: None,
            resume_offsets,
        },
    )?;

    let total: u64 = offer.files.iter().map(|f| f.size).sum();
    let mut done: u64 = 0;
    for expected in &offer.files {
        let start_text = read_line(&mut reader)?;
        let start: FileStart = serde_json::from_str(&start_text)
            .map_err(|e| Error::Protocol(format!("bad file start: {e}")))?;
        if start.offset > start.size {
            return Err(Error::Protocol(format!(
                "invalid resume offset {} > size {} for {}",
                start.offset, start.size, start.rel_path
            )));
        }
        let rel = sanitize_rel_path(&start.rel_path)
            .map_err(|e| Error::Protocol(format!("refusing unsafe path: {e}")))?;
        let part = part_path_for(&sender_root, &rel, &start.sha256);
        if let Some(parent) = part.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; CHUNK];
        let mut out = if start.offset > 0 && part.exists() {
            let mut f = OpenOptions::new().read(true).write(true).open(&part)?;
            let existing_len = f.metadata()?.len();
            if existing_len < start.offset {
                return Err(Error::Protocol(format!(
                    "partial file shorter than requested resume offset for {}",
                    start.rel_path
                )));
            }
            if existing_len > start.offset {
                f.set_len(start.offset)?;
            }
            // Hash the already-received prefix so full-file SHA-256 is verified end-to-end.
            f.seek(SeekFrom::Start(0))?;
            let mut to_hash = start.offset;
            while to_hash > 0 {
                let want = to_hash.min(CHUNK as u64) as usize;
                let n = f.read(&mut buf[..want])?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                to_hash -= n as u64;
            }
            f.seek(SeekFrom::Start(start.offset))?;
            done += start.offset;
            progress(&offer.id, done, total, &start.rel_path);
            f
        } else {
            File::create(&part)?
        };

        let mut remaining = start.size - start.offset;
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
        let _ = out.flush();
        drop(out);

        if let Some(err) = io_error {
            // Keep `.velodrop.part` on disk so the sender can resume on the next retry!
            let _ = write_line(
                &mut writer,
                &Ack {
                    ok: false,
                    rel_path: start.rel_path.clone(),
                    error: Some(err.clone()),
                },
            );
            return Err(Error::Protocol(format!(
                "transfer of {} interrupted (partial saved for resume): {}",
                expected.rel_path, err
            )));
        }

        let digest = hex(&hasher.finalize());
        let ok = remaining == 0 && digest == start.sha256;
        if ok {
            let dest = uniquify(&sender_root.join(&rel));
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::rename(&part, &dest)?;
        } else {
            // Checksum failed — remove corrupt partial so next retry starts clean.
            let _ = std::fs::remove_file(&part);
        }
        let ack = Ack {
            ok,
            rel_path: start.rel_path.clone(),
            error: if ok {
                None
            } else {
                Some(format!("sha256 mismatch (expected {}, got {})", start.sha256, digest))
            },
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
                text: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("velodrop-{tag}-{}", new_transfer_id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn encrypted_file_transfer_and_resume_roundtrip() {
        let root = temp_dir("resume");
        let src_file = root.join("big.bin");
        let payload: Vec<u8> = (0..(150_000usize)).map(|i| ((i * 31) % 256) as u8).collect();
        std::fs::write(&src_file, &payload).unwrap();
        let expected_sha = sha256_file(&src_file).unwrap();

        let downloads = root.join("downloads");
        let sender_home = root.join("sender_home");
        let recv_home = root.join("recv_home");
        std::fs::create_dir_all(&downloads).unwrap();

        // Pre-create a partial `.velodrop.part` with the first 70,000 bytes
        // to simulate resuming an interrupted transfer.
        let sender_dir = downloads.join("TestSender");
        std::fs::create_dir_all(&sender_dir).unwrap();
        let part = part_path_for(&sender_dir, Path::new("big.bin"), &expected_sha);
        std::fs::write(&part, &payload[..70_000]).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let dl_clone = downloads.clone();
        let rh_clone = recv_home.clone();
        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let mut approver = AutoApprover(true);
            let mut prog = |_: &str, _: u64, _: u64, _: &str| {};
            handle_connection(sock, &dl_clone, Some(&rh_clone), &mut approver, &mut prog).unwrap()
        });

        let mut first_progress_seen: Option<u64> = None;
        let mut send_prog = |_: &str, done: u64, _: u64, _: &str| {
            if first_progress_seen.is_none() {
                first_progress_seen = Some(done);
            }
        };
        let report = send_files(
            addr,
            "TestSender",
            &[src_file],
            None,
            &sender_home,
            &mut send_prog,
        )
        .unwrap();
        server.join().unwrap();

        assert_eq!(report.files, 1);
        assert_eq!(report.total_bytes, payload.len() as u64);
        // First progress callback should jump straight to the resumed offset (70,000).
        assert_eq!(first_progress_seen, Some(70_000));
        // Part file must be renamed away and final file must match byte-for-byte.
        assert!(!part.exists());
        let received = std::fs::read(sender_dir.join("big.bin")).unwrap();
        assert_eq!(received, payload);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn encrypted_text_transfer_roundtrip() {
        let root = temp_dir("text");
        let downloads = root.join("downloads");
        let sender_home = root.join("sender_home");
        let recv_home = root.join("recv_home");
        std::fs::create_dir_all(&downloads).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let dl_clone = downloads.clone();
        let rh_clone = recv_home.clone();
        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let mut approver = AutoApprover(true);
            let mut prog = |_: &str, _: u64, _: u64, _: &str| {};
            handle_connection(sock, &dl_clone, Some(&rh_clone), &mut approver, &mut prog).unwrap()
        });

        let msg = "안녕하세요 VeloDrop 클립보드 테스트! https://example.com";
        let report = send_text(addr, "MacBook", msg, None, &sender_home).unwrap();
        server.join().unwrap();

        assert_eq!(report.total_bytes, msg.len() as u64);
        let recv_hist = state::read_history(&recv_home);
        assert_eq!(recv_hist.len(), 1);
        assert_eq!(recv_hist[0].text.as_deref(), Some(msg));
        let send_hist = state::read_history(&sender_home);
        assert_eq!(send_hist.len(), 1);
        assert_eq!(send_hist[0].text.as_deref(), Some(msg));

        let _ = std::fs::remove_dir_all(&root);
    }
}
