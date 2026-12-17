//! A tiny client for the daemon socket, used by the CLI and by tests.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::http;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("monkeyd is not running at {path}: {source}")]
    Connect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("monkeyd refused the request ({status}): {message}")]
    Refused { status: u16, message: String },
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("monkeyd answered with invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

pub struct Client {
    socket: PathBuf,
}

impl Client {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Client {
            socket: socket.into(),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, ClientError> {
        self.call("GET", path, None)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, ClientError> {
        self.call("POST", path, Some(body.to_string()))
    }

    fn call(&self, method: &str, path: &str, body: Option<String>) -> Result<Value, ClientError> {
        let (status, text) = http::request(&self.socket, method, path, body.as_deref()).map_err(
            |source| match source.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ClientError::Connect {
                    path: self.socket.clone(),
                    source,
                },
                _ => ClientError::Io(source),
            },
        )?;
        let value: Value = serde_json::from_str(&text)?;
        if status != 200 && status != 201 {
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("no reason given")
                .to_string();
            return Err(ClientError::Refused { status, message });
        }
        Ok(value)
    }
}

/// Where a daemon for this state root listens.
pub fn socket_for(state_root: &Path) -> PathBuf {
    monkey_fs::FsStore::open(state_root)
        .map(|store| store.socket_path())
        .unwrap_or_else(|_| state_root.join("monkey.sock"))
}

/// The same path without opening the store: a client that must not write to the
/// state root, and must not create it, still knows where the daemon listens.
pub fn socket_in(state_root: &Path) -> PathBuf {
    state_root.join("monkey.sock")
}
