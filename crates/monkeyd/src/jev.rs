//! The Jev (TypeSafe System One) HTTP adapter.
//!
//! One `POST <base_url>/v1/systemone` with the typed request body and the Jev
//! key from its 0600 file in an `Authorization: Bearer` header. Key bytes,
//! request bodies and response bodies are never logged or included in errors;
//! transport failures map to typed [`JevError`] classes and never invent an
//! answer. Configuration is read per call from `[route.jev]` in `config.toml`.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use monkey_app::{JevError, SystemOne, SystemOneRequest, SystemOneResponse};

use crate::config::{KeyProblem, RouteConfig, read_key_at};

/// Cap on the response body; a System One answer is a few hundred bytes.
pub const MAX_RESPONSE: usize = 1024 * 1024;

#[derive(Debug)]
pub struct JevClient {
    state_root: PathBuf,
}

impl JevClient {
    pub fn new(state_root: impl Into<PathBuf>) -> JevClient {
        JevClient {
            state_root: state_root.into(),
        }
    }

    fn settings(&self) -> Result<(String, PathBuf, Duration), JevError> {
        let route = RouteConfig::load(&self.state_root).map_err(|_| JevError::NotConfigured)?;
        if !route.jev_section_present || route.jev.base_url.trim().is_empty() {
            return Err(JevError::NotConfigured);
        }
        let timeout = Duration::from_millis(route.jev.timeout_ms.max(1));
        Ok((route.jev.base_url, route.jev.key_file, timeout))
    }
}

impl SystemOne for JevClient {
    fn system_one(&self, request: &SystemOneRequest) -> Result<SystemOneResponse, JevError> {
        let (base_url, key_file, timeout) = self.settings()?;
        let key = read_key_at(&key_file).map_err(|problem| match problem {
            KeyProblem::Missing => JevError::NotConfigured,
            KeyProblem::Insecure(_) => JevError::KeyRejected("insecure"),
            KeyProblem::Empty => JevError::KeyRejected("empty"),
            KeyProblem::Io(_) => JevError::KeyRejected("unreadable"),
        })?;
        let url = format!("{}/v1/systemone", base_url.trim_end_matches('/'));
        let body = serde_json::to_string(request).map_err(|_| JevError::Malformed)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(timeout)
            .timeout(timeout)
            .build();
        let response = agent
            .post(&url)
            .set("accept", "application/json")
            .set("content-type", "application/json")
            .set("authorization", &format!("Bearer {key}"))
            .send_string(&body);
        match response {
            Ok(response) => {
                let mut text = String::new();
                let taken = response
                    .into_reader()
                    .take(MAX_RESPONSE as u64 + 1)
                    .read_to_string(&mut text);
                match taken {
                    Ok(_) if text.len() <= MAX_RESPONSE => {
                        serde_json::from_str(&text).map_err(|_| JevError::Malformed)
                    }
                    _ => Err(JevError::Malformed),
                }
            }
            Err(ureq::Error::Status(status, _)) => Err(map_status(status)),
            Err(ureq::Error::Transport(transport)) => Err(map_transport(&transport)),
        }
    }
}

/// Maps a non-success HTTP status to a sanitized typed error.
pub(crate) fn map_status(status: u16) -> JevError {
    match status {
        401 | 403 => JevError::AuthRejected,
        429 => JevError::RateLimited,
        529 => JevError::Overloaded,
        400 | 413 | 415 | 422 => JevError::RequestRejected,
        500..=599 => JevError::UpstreamError,
        400..=499 => JevError::RequestRejected,
        _ => JevError::UpstreamError,
    }
}

/// Distinguishes a bounded routing timeout from other transport failures
/// (DNS, TLS, connection refused, reset).
fn map_transport(transport: &ureq::Transport) -> JevError {
    let timed_out = std::error::Error::source(transport)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .is_some_and(|io| {
            matches!(
                io.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            )
        });
    if timed_out
        || transport
            .to_string()
            .to_ascii_lowercase()
            .contains("timed out")
    {
        JevError::Timeout
    } else {
        JevError::Unreachable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_statuses_map_to_typed_error_classes() {
        assert_eq!(map_status(401), JevError::AuthRejected);
        assert_eq!(map_status(403), JevError::AuthRejected);
        assert_eq!(map_status(400), JevError::RequestRejected);
        assert_eq!(map_status(413), JevError::RequestRejected);
        assert_eq!(map_status(415), JevError::RequestRejected);
        assert_eq!(map_status(422), JevError::RequestRejected);
        assert_eq!(map_status(429), JevError::RateLimited);
        assert_eq!(map_status(529), JevError::Overloaded);
        assert_eq!(map_status(500), JevError::UpstreamError);
        assert_eq!(map_status(503), JevError::UpstreamError);
        assert_eq!(map_status(404), JevError::RequestRejected);
    }
}
