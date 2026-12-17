//! Whether Claude Code is installed and signed in, using the CLI's own checks.
//!
//! `claude --version` is the binary check; `claude auth status` is the CLI's
//! documented sign-in check (exit 0 when logged in, 1 when not; `authMethod`
//! is `none` when nothing is stored). Monkey never reads or copies the token.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use monkey_app::EngineStatus;

use crate::curated_env;

/// The oldest documented Claude Code with the flags this adapter uses
/// (`--permission-prompts none` requires v2.1.259; stream-json and
/// `--include-partial-messages` are older).
pub const MIN_VERSION: (u64, u64, u64) = (2, 1, 259);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub status: EngineStatus,
    pub version: Option<String>,
    pub detail: Option<String>,
}

enum Failure {
    Missing,
    Timeout,
    Error(String),
}

fn run(bin: &Path, args: &[&str], timeout: Duration) -> Result<(bool, String), Failure> {
    let mut output = tempfile::tempfile().map_err(|_| Failure::Error("no temp file".into()))?;
    let copy = output
        .try_clone()
        .map_err(|_| Failure::Error("no temp file".into()))?;
    let mut command = Command::new(bin);
    command
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::from(copy))
        .stderr(Stdio::null());
    for (name, value) in curated_env(bin) {
        command.env(name, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(Failure::Missing),
        Err(error) => return Err(Failure::Error(error.to_string())),
    };
    let deadline = Instant::now() + timeout;
    loop {
        if !output
            .metadata()
            .is_ok_and(|metadata| metadata.len() <= 64 * 1024)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure::Error("command output was too large".into()));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if output.seek(SeekFrom::Start(0)).is_err() {
                    return Err(Failure::Error("cannot read command output".into()));
                }
                let mut text = String::new();
                if output.take(64 * 1024).read_to_string(&mut text).is_err() {
                    return Err(Failure::Error("command output was not UTF-8".into()));
                }
                return Ok((status.success(), text));
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(Failure::Error(error.to_string())),
        }
    }
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let token = text.split_whitespace().next()?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts
        .next()
        .and_then(|patch| patch.split('-').next())
        .and_then(|patch| patch.parse().ok())
        .unwrap_or(0);
    Some((major, minor, patch))
}

pub fn probe(bin: &Path, timeout: Duration) -> Probe {
    let version_text = match run(bin, &["--version"], timeout) {
        Ok((true, text)) => text.lines().next().unwrap_or_default().trim().to_string(),
        Ok((false, _)) => {
            return Probe {
                status: EngineStatus::Error,
                version: None,
                detail: Some(format!("{} --version exited non-zero", bin.display())),
            };
        }
        Err(Failure::Missing) => {
            return Probe {
                status: EngineStatus::MissingBinary,
                version: None,
                detail: Some(format!(
                    "claude was not found at {} or on PATH",
                    bin.display()
                )),
            };
        }
        Err(Failure::Timeout) => {
            return Probe {
                status: EngineStatus::Timeout,
                version: None,
                detail: Some("claude --version timed out".to_string()),
            };
        }
        Err(Failure::Error(reason)) => {
            return Probe {
                status: EngineStatus::Error,
                version: None,
                detail: Some(format!("claude --version failed: {reason}")),
            };
        }
    };
    let version = (!version_text.is_empty()).then(|| version_text.clone());
    if let Some(parsed) = parse_version(&version_text)
        && parsed < MIN_VERSION
    {
        return Probe {
            status: EngineStatus::Incompatible,
            version,
            detail: Some(format!(
                "Claude Code {}.{}.{} or newer is required; found {version_text}",
                MIN_VERSION.0, MIN_VERSION.1, MIN_VERSION.2
            )),
        };
    }
    match run(bin, &["auth", "status"], timeout) {
        Ok((true, text)) => {
            let method = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|value| {
                    value
                        .get("authMethod")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                });
            if method.as_deref() == Some("none") {
                Probe {
                    status: EngineStatus::LoggedOut,
                    version,
                    detail: Some(
                        "Claude Code is not signed in; run `claude auth login`".to_string(),
                    ),
                }
            } else {
                Probe {
                    status: EngineStatus::Ok,
                    version,
                    detail: method.map(|method| format!("signed in with {method}")),
                }
            }
        }
        Ok((false, _)) => Probe {
            status: EngineStatus::LoggedOut,
            version,
            detail: Some("Claude Code is not signed in; run `claude auth login`".to_string()),
        },
        Err(Failure::Missing) => Probe {
            status: EngineStatus::MissingBinary,
            version,
            detail: Some(format!("claude was not found at {}", bin.display())),
        },
        Err(Failure::Timeout) => Probe {
            status: EngineStatus::Timeout,
            version,
            detail: Some("claude auth status timed out".to_string()),
        },
        Err(Failure::Error(reason)) => Probe {
            status: EngineStatus::Error,
            version,
            detail: Some(format!("claude auth status failed: {reason}")),
        },
    }
}
