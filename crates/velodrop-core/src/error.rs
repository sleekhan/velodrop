use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Json(serde_json::Error),
    Protocol(String),
    NotFound(String),
    Rejected(String),
    Timeout(String),
    Discovery(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Json(e) => write!(f, "JSON error: {e}"),
            Error::Protocol(m) => write!(f, "protocol error: {m}"),
            Error::NotFound(m) => write!(f, "not found: {m}"),
            Error::Rejected(m) => write!(f, "rejected by peer: {m}"),
            Error::Timeout(m) => write!(f, "timeout: {m}"),
            Error::Discovery(m) => write!(f, "discovery error: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
