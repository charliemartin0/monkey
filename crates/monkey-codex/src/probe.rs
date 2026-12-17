//! Whether Codex CLI is installed and signed in, using the CLI's own checks.
//!
//! `codex --version` is the binary check; `codex login status` is the CLI's
//! documented sign-in check (exit 0 when credentials are present, 1 when not).
//! Monkey never reads or copies the token, and never repeats a credential line
//! from the status output.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use monkey_app::EngineStatus;

use crate::curated_env;

/// The oldest documented Codex CLI with the flags this adapter uses
/// (`codex exec --json`, `--output-schema`, `--dangerously-bypass-approvals-and-sandbox`,
/// `codex exec resume <id>`, `codex login status`). The docs verified on
/// 2026-12-17 describe the 0.172+ CLI; `codex-cli 0.172.0` is the floor.
pub const MIN_VERSION: (u64, u64, u64) = (0, 172, 0);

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
    for token in text.split_whitespace() {
        let token = token.trim_start_matches('v');
        let mut parts = token.split('.');
        let Some(major) = parts
            .next()
            .filter(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
            .and_then(|part| part.parse().ok())
        else {
            continue;
        };
        let Some(minor) = parts
            .next()
            .filter(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
            .and_then(|part| part.parse().ok())
        else {
            continue;
        };
        let patch = parts
            .next()
            .and_then(|part| part.split(|ch: char| !ch.is_ascii_digit()).next())
            .and_then(|part| part.parse().ok())
            .unwrap_or(0);
        return Some((major, minor, patch));
    }
    None
}

fn login_detail(text: &str) -> String {
    if text.contains("API key") {
        "signed in with an API key".to_string()
    } else if text.contains("ChatGPT") {
        "signed in with ChatGPT".to_string()
    } else {
        "signed in".to_string()
    }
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
                    "codex was not found at {} or on PATH",
                    bin.display()
                )),
            };
        }
        Err(Failure::Timeout) => {
            return Probe {
                status: EngineStatus::Timeout,
                version: None,
                detail: Some("codex --version timed out".to_string()),
            };
        }
        Err(Failure::Error(reason)) => {
            return Probe {
                status: EngineStatus::Error,
                version: None,
                detail: Some(format!("codex --version failed: {reason}")),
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
                "Codex CLI {}.{}.{} or newer is required; found {version_text}",
                MIN_VERSION.0, MIN_VERSION.1, MIN_VERSION.2
            )),
        };
    }
    match run(bin, &["login", "status"], timeout) {
        Ok((true, text)) => {
            if text.contains("Not logged in") {
                Probe {
                    status: EngineStatus::LoggedOut,
                    version,
                    detail: Some("Codex CLI is not signed in; run `codex login`".to_string()),
                }
            } else {
                Probe {
                    status: EngineStatus::Ok,
                    version,
                    detail: Some(login_detail(&text)),
                }
            }
        }
        Ok((false, _)) => Probe {
            status: EngineStatus::LoggedOut,
            version,
            detail: Some("Codex CLI is not signed in; run `codex login`".to_string()),
        },
        Err(Failure::Missing) => Probe {
            status: EngineStatus::MissingBinary,
            version,
            detail: Some(format!("codex was not found at {}", bin.display())),
        },
        Err(Failure::Timeout) => Probe {
            status: EngineStatus::Timeout,
            version,
            detail: Some("codex login status timed out".to_string()),
        },
        Err(Failure::Error(reason)) => Probe {
            status: EngineStatus::Error,
            version,
            detail: Some(format!("codex login status failed: {reason}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parses_codex_cli_and_plain_forms() {
        assert_eq!(parse_version("codex-cli 0.172.0"), Some((0, 172, 0)));
        assert_eq!(parse_version("codex-cli 0.177.4-rc.1"), Some((0, 177, 4)));
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("no version here"), None);
    }
}
