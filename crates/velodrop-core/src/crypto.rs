//! End-to-end encrypted transport over TCP using ephemeral X25519 ECDH +
//! ChaCha20-Poly1305 AEAD framing (protocol upgrade magic `VD2E`).
//!
//! Every transfer generates fresh ephemeral X25519 keypairs for forward
//! secrecy and derives separate client->server and server->client keys via
//! SHA-256. Each frame carries a 4-byte length prefix followed by authenticated
//! ciphertext with a monotonically increasing 96-bit nonce.
//!
//! The server transparently detects legacy plaintext v1.0 clients (whose first
//! byte is `{`) so older peers remain interoperable.

use crate::error::{Error, Result};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand_core::OsRng;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use x25519_dalek::{EphemeralSecret, PublicKey};

const MAGIC: &[u8; 4] = b"VD2E";
const MAX_FRAME_PLAINTEXT: usize = 64 * 1024;
const TAG_LEN: usize = 16;

fn derive_key(shared: &[u8; 32], label: &[u8], client_pub: &[u8; 32], server_pub: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(shared);
    h.update(label);
    h.update(client_pub);
    h.update(server_pub);
    let out = h.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

fn make_nonce(counter: u64) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[4..12].copy_from_slice(&counter.to_be_bytes());
    *Nonce::from_slice(&bytes)
}

pub struct CryptoReader {
    inner: TcpStream,
    cipher: ChaCha20Poly1305,
    counter: u64,
    buf: Vec<u8>,
    pos: usize,
}

impl CryptoReader {
    fn new(inner: TcpStream, key_bytes: [u8; 32]) -> Self {
        Self {
            inner,
            cipher: ChaCha20Poly1305::new(Key::from_slice(&key_bytes)),
            counter: 0,
            buf: Vec::new(),
            pos: 0,
        }
    }

    fn read_next_frame(&mut self) -> io::Result<bool> {
        let mut len_buf = [0u8; 4];
        match self.inner.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e),
        }
        let ct_len = u32::from_be_bytes(len_buf) as usize;
        if ct_len < TAG_LEN || ct_len > MAX_FRAME_PLAINTEXT + TAG_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid encrypted frame length: {ct_len}"),
            ));
        }
        let mut ct = vec![0u8; ct_len];
        self.inner.read_exact(&mut ct)?;
        let nonce = make_nonce(self.counter);
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "nonce overflow"))?;
        let pt = self
            .cipher
            .decrypt(&nonce, ct.as_ref())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "AEAD decryption failed"))?;
        self.buf = pt;
        self.pos = 0;
        Ok(true)
    }
}

impl Read for CryptoReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            if !self.read_next_frame()? {
                return Ok(0);
            }
        }
        let avail = &self.buf[self.pos..];
        let n = avail.len().min(out.len());
        out[..n].copy_from_slice(&avail[..n]);
        self.pos += n;
        Ok(n)
    }
}

pub struct CryptoWriter {
    inner: TcpStream,
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl CryptoWriter {
    fn new(inner: TcpStream, key_bytes: [u8; 32]) -> Self {
        Self {
            inner,
            cipher: ChaCha20Poly1305::new(Key::from_slice(&key_bytes)),
            counter: 0,
        }
    }
}

impl Write for CryptoWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let chunk = &buf[..buf.len().min(MAX_FRAME_PLAINTEXT)];
        let nonce = make_nonce(self.counter);
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "nonce overflow"))?;
        let ct = self
            .cipher
            .encrypt(&nonce, chunk)
            .map_err(|_| io::Error::new(io::ErrorKind::Other, "AEAD encryption failed"))?;
        let len = (ct.len() as u32).to_be_bytes();
        self.inner.write_all(&len)?;
        self.inner.write_all(&ct)?;
        Ok(chunk.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Reader that supports either encrypted v2 or legacy plaintext v1.0 streams.
pub enum TransportReader {
    Encrypted(CryptoReader),
    Plain {
        prefix: Option<u8>,
        inner: TcpStream,
    },
}

impl Read for TransportReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            TransportReader::Encrypted(r) => r.read(out),
            TransportReader::Plain { prefix, inner } => {
                if out.is_empty() {
                    return Ok(0);
                }
                if let Some(b) = prefix.take() {
                    out[0] = b;
                    return Ok(1);
                }
                inner.read(out)
            }
        }
    }
}

/// Writer that supports either encrypted v2 or legacy plaintext v1.0 streams.
pub enum TransportWriter {
    Encrypted(CryptoWriter),
    Plain(TcpStream),
}

impl Write for TransportWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            TransportWriter::Encrypted(w) => w.write(buf),
            TransportWriter::Plain(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            TransportWriter::Encrypted(w) => w.flush(),
            TransportWriter::Plain(s) => s.flush(),
        }
    }
}

/// Perform client-side X25519 handshake and return an encrypted reader/writer pair.
pub fn client_handshake(mut stream: TcpStream) -> Result<(TransportReader, TransportWriter)> {
    let secret = EphemeralSecret::random_from_rng(OsRng);
    let client_pub = PublicKey::from(&secret);

    let mut hello = [0u8; 36];
    hello[..4].copy_from_slice(MAGIC);
    hello[4..36].copy_from_slice(client_pub.as_bytes());
    stream.write_all(&hello)?;
    stream.flush()?;

    let mut resp = [0u8; 36];
    stream.read_exact(&mut resp)?;
    if &resp[..4] != MAGIC {
        return Err(Error::Protocol("peer did not accept encrypted handshake".into()));
    }
    let mut server_pub_bytes = [0u8; 32];
    server_pub_bytes.copy_from_slice(&resp[4..36]);
    let server_pub = PublicKey::from(server_pub_bytes);

    let shared = secret.diffie_hellman(&server_pub);
    let c2s = derive_key(shared.as_bytes(), b"velodrop-v2-c2s", client_pub.as_bytes(), server_pub.as_bytes());
    let s2c = derive_key(shared.as_bytes(), b"velodrop-v2-s2c", client_pub.as_bytes(), server_pub.as_bytes());

    let writer_stream = stream.try_clone()?;
    Ok((
        TransportReader::Encrypted(CryptoReader::new(stream, s2c)),
        TransportWriter::Encrypted(CryptoWriter::new(writer_stream, c2s)),
    ))
}

/// Perform server-side handshake detection: upgrades to E2E encryption on `VD2E`,
/// or falls back to legacy v1.0 plaintext when the first byte is `{`.
/// Returns `(reader, writer, encrypted)`.
pub fn server_handshake(mut stream: TcpStream) -> Result<(TransportReader, TransportWriter, bool)> {
    let mut first = [0u8; 1];
    stream.read_exact(&mut first)?;
    if first[0] == b'{' {
        let writer_stream = stream.try_clone()?;
        return Ok((
            TransportReader::Plain {
                prefix: Some(first[0]),
                inner: stream,
            },
            TransportWriter::Plain(writer_stream),
            false,
        ));
    }

    let mut rest_magic = [0u8; 3];
    stream.read_exact(&mut rest_magic)?;
    let magic = [first[0], rest_magic[0], rest_magic[1], rest_magic[2]];
    if &magic != MAGIC {
        return Err(Error::Protocol("unknown protocol header".into()));
    }

    let mut client_pub_bytes = [0u8; 32];
    stream.read_exact(&mut client_pub_bytes)?;
    let client_pub = PublicKey::from(client_pub_bytes);

    let secret = EphemeralSecret::random_from_rng(OsRng);
    let server_pub = PublicKey::from(&secret);

    let mut resp = [0u8; 36];
    resp[..4].copy_from_slice(MAGIC);
    resp[4..36].copy_from_slice(server_pub.as_bytes());
    stream.write_all(&resp)?;
    stream.flush()?;

    let shared = secret.diffie_hellman(&client_pub);
    let c2s = derive_key(shared.as_bytes(), b"velodrop-v2-c2s", client_pub.as_bytes(), server_pub.as_bytes());
    let s2c = derive_key(shared.as_bytes(), b"velodrop-v2-s2c", client_pub.as_bytes(), server_pub.as_bytes());

    let writer_stream = stream.try_clone()?;
    Ok((
        TransportReader::Encrypted(CryptoReader::new(stream, c2s)),
        TransportWriter::Encrypted(CryptoWriter::new(writer_stream, s2c)),
        true,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn encrypted_roundtrip_large_payload() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let payload: Vec<u8> = (0..(200_000usize)).map(|i| (i % 251) as u8).collect();
        let expected = payload.clone();

        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let (mut r, mut w, encrypted) = server_handshake(sock).unwrap();
            assert!(encrypted);
            let mut got = vec![0u8; expected.len()];
            r.read_exact(&mut got).unwrap();
            assert_eq!(got, expected);
            w.write_all(b"pong").unwrap();
            w.flush().unwrap();
        });

        let sock = TcpStream::connect(addr).unwrap();
        let (mut r, mut w) = client_handshake(sock).unwrap();
        w.write_all(&payload).unwrap();
        w.flush().unwrap();
        let mut reply = [0u8; 4];
        r.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"pong");
        server.join().unwrap();
    }
}
