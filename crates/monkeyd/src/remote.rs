//! The opt-in remote listener: the same HTTP wire the unix socket carries,
//! served over TCP to a window driving this daemon from another machine.
//!
//! It is a transport seam and nothing else — every route, body and status is
//! the daemon's existing API, unchanged. The one rule the seam adds is the
//! credential: the unix socket needs none because reaching the state root is
//! being the machine, while TCP is reachable from other machines, so every
//! request must carry a bearer token matching the file at `[server]
//! token_file` (0600, never logged, never echoed, compared in constant time).
//! A missing or wrong token is a bare 401 before any route runs, and the
//! listener never starts at all when the token cannot be enforced.
//!
//! Plain HTTP with a token is safe to expose only on a private network — the
//! tailnet or a LAN, per the Otter integration plan; `bind` refuses the
//! wildcard for the same reason. This slice adds no TLS deliberately. The
//! boundary is written out in docs/architecture.md.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::sync::Arc;
use std::thread;

use crate::api::Api;
use crate::config::{KeyProblem, ServerConfig};
use crate::http::{self, Response};

/// Starts the listener when `[server]` enables it, returning the address it
/// took (`None` when the section is off). A failure never takes the daemon
/// down: the unix socket keeps serving, the reason is printed for the log and
/// `monkeyd doctor` reports the listener as failed.
pub fn start(state_root: &Path, api: Arc<Api>) -> Result<Option<SocketAddr>, String> {
    let config = ServerConfig::load(state_root).map_err(|error| error.to_string())?;
    if !config.enabled {
        return Ok(None);
    }
    let token = resolve_token(&config)?;
    let listener = TcpListener::bind(config.addr())
        .map_err(|error| format!("cannot bind {}: {error}", config.addr()))?;
    let addr = listener
        .local_addr()
        .map_err(|error| format!("cannot read the bound address: {error}"))?;
    thread::spawn(move || accept(listener, api, token));
    Ok(Some(addr))
}

fn accept(listener: TcpListener, api: Arc<Api>, token: String) {
    for connection in listener.incoming() {
        let Ok(mut stream) = connection else {
            continue;
        };
        let token = token.clone();
        let api = Arc::clone(&api);
        thread::spawn(move || {
            let Some(guard) = api.dispatches.drain().enter() else {
                let _ = http::write_response(&mut stream, &Response::error(503, "daemon is restarting; retry shortly"));
                return;
            };
            // A token must be presented and must match, whatever the route:
            // the refusal happens before any use case is reached, and the
            // presented token is never echoed or logged.
            let response = match http::read_request(&mut stream) {
                Ok(Some(request)) => {
                    let sent = request
                        .authorization
                        .as_deref()
                        .and_then(http::bearer_token);
                    match sent {
                        Some(sent) if constant_time_eq(sent.as_bytes(), token.as_bytes()) => {
                            if Api::is_inbox_wait(&request) {
                                drop(guard);
                            }
                            api.handle_while_connected(&request, &|| {
                                http::tcp_peer_disconnected(&stream)
                            })
                        }
                        _ => Response::error(401, "unauthorized"),
                    }
                }
                Ok(None) => return,
                Err(error) => Response::error(400, error.to_string()),
            };
            if let Err(error) = http::write_response(&mut stream, &response) {
                eprintln!("monkeyd: could not answer: {error}");
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
    }
}

/// The token the listener demands, from the configured 0600 file. A file that
/// does not exist yet is created at first enable — written 0600 from birth via
/// a temp file and a rename, and never printed anywhere: the window's connect
/// flow reads it from the file.
fn resolve_token(config: &ServerConfig) -> Result<String, String> {
    let path = &config.token_file;
    match crate::config::read_key_at(path) {
        Ok(token) => Ok(token),
        Err(KeyProblem::Missing) => generate_token(path),
        Err(KeyProblem::Insecure(mode)) => Err(format!(
            "the token file {} is readable by other users ({mode:04o}); chmod 600 it",
            path.display()
        )),
        Err(KeyProblem::Empty) => Err(format!(
            "the token file {} is empty; write a token into it or remove it so \
             the daemon generates a fresh one",
            path.display()
        )),
        Err(KeyProblem::Io(source)) => Err(format!(
            "cannot read the token file {}: {source}",
            path.display()
        )),
    }
}

/// A fresh token: 32 random bytes as hex, persisted 0600 before it is ever
/// used. Only the file's path is ever named out loud.
fn generate_token(path: &Path) -> Result<String, String> {
    let write =
        |message: String| format!("cannot write the token file {}: {message}", path.display());
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|source| write(source.to_string()))?;
    let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let parent = path.parent().ok_or_else(|| {
        format!(
            "the token file {} has no folder to be written into",
            path.display()
        )
    })?;
    fs::create_dir_all(parent).map_err(|source| write(source.to_string()))?;
    // A temp file is 0600 from birth, so the token never sits in a file other
    // users could read; the rename is the atomic publish.
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).map_err(|source| write(source.to_string()))?;
    temp.write_all(format!("{token}\n").as_bytes())
        .and_then(|_| temp.flush())
        .map_err(|source| write(source.to_string()))?;
    temp.persist(path)
        .map_err(|error| write(error.to_string()))?;
    Ok(token)
}

/// Equal only when every byte is, in the same time whatever the bytes were:
/// a comparison must not leak how many characters matched before it failed.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in a.iter().zip(b) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use monkey_app::ports::{Engine, EngineError, Session, SessionRequest};
    use monkey_app::{Clock, Live};
    use monkey_fs::FsStore;

    use super::*;

    /// An engine that starts nothing: these tests exercise the wire, never a
    /// turn, so any session request is a bug in the test.
    struct NoEngine;

    impl Engine for NoEngine {
        fn open(
            &self,
            _request: &SessionRequest<'_>,
        ) -> Result<Arc<dyn Session>, EngineError> {
            Err(EngineError::Unconfigured(
                "no turn runs in these tests".to_string(),
            ))
        }
    }

    fn api(state_root: &Path) -> Arc<Api> {
        let store = Arc::new(FsStore::open(state_root).unwrap());
        let clock: Arc<dyn Clock> = Arc::new(crate::SystemClock);
        let dispatches = Arc::new(crate::Dispatches::new(
            Arc::clone(&store),
            Arc::clone(&clock),
            None,
        ));
        Arc::new(Api {
            store,
            engine: Arc::new(NoEngine),
            omp: None,
            binding: None,
            clock,
            live: Arc::new(Live::new()),
            dispatches,
            image: Arc::new(crate::Images::new(state_root)),
            summarizer: Arc::new(crate::digest::DigestChat::new(state_root)),
            github: Arc::new(crate::github::GhCli::new()),
        })
    }

    fn enable_server(root: &Path, bind: &str, port: u16, token_file: Option<&str>) {
        let mut text = format!("[server]\nenabled = true\nbind = \"{bind}\"\n");
        if port != crate::config::DEFAULT_SERVER_PORT {
            text.push_str(&format!("port = {port}\n"));
        }
        if let Some(token_file) = token_file {
            text.push_str(&format!("token_file = \"{token_file}\"\n"));
        }
        std::fs::write(root.join("config.toml"), text).unwrap();
    }

    fn token_at(root: &Path) -> String {
        std::fs::read_to_string(root.join("server.token"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// The listener answers a stranger with a bare 401 and a holder with the
    /// same body the API would give the unix socket's own handler.
    #[test]
    fn the_listener_demands_the_token_and_then_serves_the_same_wire() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        enable_server(root, "127.0.0.1", 0, None);
        let api = api(root);
        let addr = start(root, Arc::clone(&api))
            .unwrap()
            .expect("the listener starts");

        let refused = http::request_remote(&addr, "GET", "/health", None, None).unwrap();
        assert_eq!(refused.0, 401, "without a token: {refused:?}");
        let refused = http::request_remote(&addr, "GET", "/health", None, Some("wrong")).unwrap();
        assert_eq!(refused.0, 401, "with a wrong token: {refused:?}");
        assert_eq!(refused.1, "{\"error\":\"unauthorized\"}");

        let token = token_at(root);
        assert_eq!(token.len(), 64, "a fresh token is 32 bytes as hex");
        let served = http::request_remote(&addr, "GET", "/health", None, Some(&token)).unwrap();
        assert_eq!(served.0, 200);
        let direct = api.handle(&crate::http::Request {
            method: "GET".to_string(),
            path: "/health".to_string(),
            body: String::new(),
            authorization: None,
        });
        assert_eq!(served.1, direct.text_of(), "the same wire over TCP");
    }

    /// A refused request must not even reach the API: a 401 POST creates
    /// nothing, and the next tokened read proves the store stayed empty.
    #[test]
    fn a_wrong_token_never_reaches_the_api() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        enable_server(root, "127.0.0.1", 0, None);
        let api = api(root);
        let addr = start(root, api)
            .unwrap()
            .expect("the listener starts");

        let body = serde_json::json!({ "folder": tmp.path().join("demo") }).to_string();
        let refused =
            http::request_remote(&addr, "POST", "/projects", Some(&body), Some("nope")).unwrap();
        assert_eq!(refused.0, 401, "the POST was refused: {refused:?}");

        let listed =
            http::request_remote(&addr, "GET", "/projects", None, Some(&token_at(root))).unwrap();
        let listed: serde_json::Value = serde_json::from_str(&listed.1).unwrap();
        assert_eq!(
            listed["projects"].as_array().map(Vec::len),
            Some(0),
            "the refused POST created nothing: {listed}"
        );
    }

    #[test]
    fn a_generated_token_is_0600_and_written_once() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        enable_server(root, "127.0.0.1", 0, None);
        let _addr = start(root, api(root)).unwrap().expect("the listener starts");
        let path = root.join("server.token");
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode, 0o600, "the token file is owner-only");
        let first = std::fs::read_to_string(&path).unwrap();
        let second = std::fs::read_to_string(&path).unwrap();
        assert_eq!(first, second, "the file is written once");
    }

    #[test]
    fn a_token_file_other_users_can_read_refuses_the_listener() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        enable_server(root, "127.0.0.1", 0, None);
        std::fs::write(root.join("server.token"), "a-secret\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                root.join("server.token"),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        }
        let refused = start(root, api(root)).unwrap_err();
        assert!(refused.contains("readable by other users"), "{refused}");
    }

    #[test]
    fn an_empty_token_file_refuses_the_listener() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        enable_server(root, "127.0.0.1", 0, None);
        std::fs::write(root.join("server.token"), "\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                root.join("server.token"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        let refused = start(root, api(root)).unwrap_err();
        assert!(refused.contains("the token file"), "{refused}");
    }

    #[test]
    fn a_custom_token_file_is_honored_instead_of_the_default() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(root.join("personal.token"), "0123456789abcdef\n").unwrap();
            std::fs::set_permissions(
                root.join("personal.token"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        enable_server(root, "127.0.0.1", 0, Some("personal.token"));
        let addr = start(root, api(root))
            .unwrap()
            .expect("the listener starts");
        assert!(
            !root.join("server.token").exists(),
            "the default was not made"
        );
        let bad = http::request_remote(&addr, "GET", "/health", None, Some("not-generated"))
            .unwrap();
        assert_eq!(bad.0, 401, "only the named file's token is valid: {bad:?}");
        let good =
            http::request_remote(&addr, "GET", "/health", None, Some("0123456789abcdef")).unwrap();
        assert_eq!(good.0, 200);
    }

    #[test]
    fn a_disabled_or_absent_section_listens_nowhere() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        assert!(
            start(root, api(root)).unwrap().is_none(),
            "no config.toml: off"
        );
        std::fs::write(root.join("config.toml"), "[server]\nenabled = false\n").unwrap();
        assert!(
            start(root, api(root)).unwrap().is_none(),
            "enabled = false: off"
        );
    }

    /// The listener must answer as soon as the caller can speak, but with
    /// slack for a scheduler that stalls the accept thread: binding happens
    /// inside `start`, never inside a request handler.
    #[test]
    fn a_bound_listener_answers_without_racing_the_caller() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        enable_server(root, "127.0.0.1", 0, None);
        let addr = start(root, api(root))
            .unwrap()
            .expect("the listener starts");
        let token = token_at(root);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match http::request_remote(&addr, "GET", "/health", None, Some(&token)) {
                Ok((200, _)) => return,
                Ok((status, body)) => panic!("unexpected answer {status}: {body}"),
                Err(_error) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => panic!("the listener never answered: {error}"),
            }
        }
    }

    #[test]
    fn the_equal_time_compare_ignores_how_long_the_answer_is() {
        assert!(constant_time_eq(b"same", b"same"));
        assert!(!constant_time_eq(b"same", b"sams"));
        assert!(!constant_time_eq(b"same", b"sam"));
        assert!(!constant_time_eq(b"", b"same"));
        assert!(constant_time_eq(b"", b""));
    }
}
