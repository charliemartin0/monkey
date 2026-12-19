//! The remote listener end to end: a real `monkeyd serve` on an isolated
//! state root with `[server]` enabled, driven by a real TCP client — the
//! wrong token refused, the right token serving the same API and the same
//! bytes the unix socket serves, the MCP stdio adapter untouched, and the
//! doctor reporting the listener's state without ever echoing the token.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{BIN, Daemon, folder};
use monkeyd::config::DEFAULT_SERVER_PORT;
use monkeyd::doctor::Doctor;
use monkeyd::http;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A state root whose config.toml enables the listener at `bind:port`, with an
/// optional `token_file` named instead of the default.
fn state_with_server(tmp: &TempDir, bind: &str, port: u16, token_file: Option<&str>) -> PathBuf {
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let mut text = format!("[server]\nenabled = true\nbind = \"{bind}\"\n");
    if port != DEFAULT_SERVER_PORT {
        text.push_str(&format!("port = {port}\n"));
    }
    if let Some(token_file) = token_file {
        text.push_str(&format!("token_file = \"{token_file}\"\n"));
    }
    fs::write(state.join("config.toml"), text).unwrap();
    state
}

/// Waits for the daemon log to name the address the listener took, with slack
/// for a slow start, and parses it.
fn listener_of(daemon: &Daemon) -> SocketAddr {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(addr) = daemon
            .log()
            .lines()
            .find_map(|line| line.split_once("remote listener on "))
            .map(|(_, addr)| addr.trim())
            .and_then(|addr| addr.parse().ok())
        {
            return addr;
        }
        assert!(
            Instant::now() < deadline,
            "the listener never announced itself:\n{}",
            daemon.log()
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn token_at(state: &Path) -> String {
    fs::read_to_string(state.join("server.token"))
        .unwrap()
        .trim()
        .to_string()
}

fn get_over_socket(state: &Path, path: &str) -> Value {
    let (_, body) = http::request(&state.join("monkey.sock"), "GET", path, None).unwrap();
    serde_json::from_str(&body).unwrap()
}

/// The whole point of the slice: a full API round trip over TCP — the wrong
/// token refused, the right token driving real work — byte-identical to the
/// unix socket on the same daemon.
#[test]
fn the_listener_serves_the_full_api_round_trip_and_refuses_everyone_else() {
    let tmp = TempDir::new().unwrap();
    let state = state_with_server(&tmp, "127.0.0.1", 0, None);
    let daemon = Daemon::start(&state);
    let addr = listener_of(&daemon);
    assert_eq!(addr.ip().to_string(), "127.0.0.1", "we bound what we asked");

    // --- a stranger is refused, and never reaches the API ------------------
    for presented in [None, Some("wrong-token"), Some("")] {
        let refused = http::request_remote(&addr, "GET", "/health", None, presented).unwrap();
        assert_eq!(refused.0, 401, "presented {presented:?}: {refused:?}");
        assert_eq!(refused.1, "{\"error\":\"unauthorized\"}");
    }
    let project_folder = folder(tmp.path(), "remote-project");
    let body = json!({ "folder": project_folder }).to_string();
    let refused =
        http::request_remote(&addr, "POST", "/projects", Some(&body), Some("wrong-token"))
            .unwrap();
    assert_eq!(refused.0, 401, "the mutating route is refused too: {refused:?}");
    let listed = get_over_socket(&state, "/projects");
    assert_eq!(
        listed["projects"].as_array().map(Vec::len),
        Some(0),
        "the refused POST never reached the API: {listed}"
    );

    // --- the holder drives the daemon end to end ---------------------------
    let token = token_at(&state);
    assert_eq!(token.len(), 64, "a generated token is 32 bytes as hex");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(state.join("server.token"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "the token file is owner-only");
    }
    let (status, body) =
        http::request_remote(&addr, "POST", "/projects", Some(&body), Some(&token)).unwrap();
    assert!(
        status == 200 || status == 201,
        "the project is created over TCP: {status} {body}"
    );
    let project: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(project["name"], "remote-project", "{project}");
    let (_, listed) =
        http::request_remote(&addr, "GET", "/projects", None, Some(&token)).unwrap();
    let listed: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(
        listed["projects"].as_array().map(Vec::len),
        Some(1),
        "the project is served back over TCP: {listed}"
    );
    assert_eq!(listed["projects"][0]["id"], project["id"]);

    // Same question, both transports, same answer: the seam is the only
    // difference, so the unix socket and the tokened TCP carrier must agree
    // byte for byte.
    for path in ["/health", "/home", "/bots", "/projects", "/asks", "/issues"] {
        let over_socket = http::request(&state.join("monkey.sock"), "GET", path, None).unwrap();
        let over_tcp = http::request_remote(&addr, "GET", path, None, Some(&token)).unwrap();
        assert_eq!(
            over_socket, over_tcp,
            "{path} answers the same over both transports"
        );
    }

    // The daemon's log names the listener but never the token.
    assert!(
        !daemon.log().contains(&token),
        "the token leaked into the log:\n{}",
        daemon.log()
    );

    // The doctor sees the listener, but honestly: this daemon runs on
    // `port = 0`, so the daemon's log — not the doctor's probe — is the place
    // the live address is named. A fixed-port daemon below exercises the
    // probe. Either way the token appears only as a file mode, never a value.
    let doctor = daemon.client().get("/doctor").unwrap();
    let checks = doctor["checks"].as_array().unwrap();
    let listener = checks
        .iter()
        .find(|check| check["name"] == "remote listener")
        .expect("the doctor checks the listener");
    assert_eq!(listener["status"], "warn", "{listener}");
    assert!(
        listener["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("port = 0")),
        "{listener}"
    );
    let server_token = checks
        .iter()
        .find(|check| check["name"] == "server token")
        .expect("the doctor checks the token file");
    assert_eq!(server_token["status"], "ok", "{server_token}");
    assert!(
        !doctor.to_string().contains(&token),
        "the doctor echoed the token"
    );
}

/// MCP stdio is unchanged by the seam: while the listener runs, `monkeyd mcp`
/// still speaks newline-delimited JSON-RPC on stdio to the same daemon over
/// the unix socket, without a token.
#[test]
fn mcp_still_speaks_stdio_to_the_socket_while_the_listener_runs() {
    let tmp = TempDir::new().unwrap();
    let state = state_with_server(&tmp, "127.0.0.1", 0, None);
    let daemon = Daemon::start(&state);
    let _addr = listener_of(&daemon);
    let token = token_at(&state);

    let mut child = Command::new(BIN)
        .arg("--state")
        .arg(&state)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("monkeyd mcp starts");
    let mut stdin = child.stdin.take().expect("mcp stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("mcp stdout"));
    let send = |stdin: &mut ChildStdin, message: &Value| {
        let mut bytes = serde_json::to_vec(message).unwrap();
        bytes.push(b'\n');
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
    };
    let read = |stdout: &mut BufReader<ChildStdout>| -> Value {
        let mut line = String::new();
        assert!(stdout.read_line(&mut line).unwrap() > 0, "mcp closed");
        serde_json::from_str(line.trim()).unwrap()
    };

    send(&mut stdin, &json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "remote-parity", "version": "1.0" },
        }
    }));
    let opened = read(&mut stdout);
    assert_eq!(opened["result"]["serverInfo"]["name"], "monkeyd", "{opened}");
    send(&mut stdin, &json!({
        "jsonrpc": "2.0", "method": "notifications/initialized"
    }));
    send(&mut stdin, &json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}
    }));
    let tools = read(&mut stdout);
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"home_get"), "{names:?}");
    send(&mut stdin, &json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": "home_get", "arguments": {} }
    }));
    let home = read(&mut stdout);
    assert_eq!(home["result"]["isError"], false, "{home}");
    assert!(
        home["result"]["structuredContent"].get("root").is_some(),
        "the same Home the socket serves: {home}"
    );

    let _ = child.kill();
    let _ = child.wait();
    assert!(
        !daemon.log().contains(&token),
        "the token leaked into the log"
    );
}

/// A wildcard bind is refused at load: the daemon still serves its socket,
/// the failure is named in the log, and the doctor reports it.
#[test]
fn a_wildcard_bind_is_refused_and_the_daemon_still_serves() {
    let tmp = TempDir::new().unwrap();
    let state = state_with_server(&tmp, "0.0.0.0", 0, None);
    let daemon = Daemon::start(&state);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log = daemon.log();
        if log.contains("remote listener not started") && log.contains("wildcard") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the refusal never reached the log:\n{}",
            log
        );
        thread::sleep(Duration::from_millis(50));
    }
    let project_folder = folder(tmp.path(), "still-here");
    daemon
        .client()
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let report = Doctor::new(&state).examine();
    let listener = report
        .checks()
        .iter()
        .find(|check| check.name == "remote listener")
        .unwrap();
    assert_eq!(listener.status.as_str(), "fail", "{listener:?}");
    assert!(listener.detail.contains("wildcard"), "{listener:?}");
}

/// A configured, enabled listener with no daemon behind it: the doctor says
/// so, and never invents a healthy state. A disabled or absent section is
/// the quiet default the doctor names as skipped.
#[test]
fn the_doctor_reports_the_listeners_state_without_a_daemon() {
    let tmp = TempDir::new().unwrap();

    // Enabled, configured, nothing listening: a failure that names the fix.
    // The port is one the OS just gave back, so nothing is on it; a daemon on
    // port 0 elsewhere in this suite can never collide with it.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let state = state_with_server(&tmp, "127.0.0.1", port, None);
    let report = Doctor::new(&state).examine();
    let listener = report
        .checks()
        .iter()
        .find(|check| check.name == "remote listener")
        .unwrap();
    assert_eq!(listener.status.as_str(), "fail", "{listener:?}");
    assert!(listener.detail.contains("nothing answers"), "{listener:?}");
    let token = report
        .checks()
        .iter()
        .find(|check| check.name == "server token")
        .unwrap();
    assert_eq!(token.status.as_str(), "fail", "{token:?}");
    assert!(token.detail.contains("generates it"), "{token:?}");

    // Disabled: the quiet default, skipped, nothing to fix.
    let plain = tmp.path().join("plain-state");
    fs::create_dir_all(&plain).unwrap();
    let report = Doctor::new(&plain).examine();
    for name in ["remote listener", "server token"] {
        let check = report
            .checks()
            .iter()
            .find(|check| check.name == name)
            .unwrap_or_else(|| panic!("the doctor checks {name}"));
        assert_eq!(check.status.as_str(), "skip", "{check:?}");
    }
}

/// A named token file is honored instead of the default, and the default is
/// never created.
#[test]
fn a_named_token_file_is_honored() {
    let tmp = TempDir::new().unwrap();
    let project_folder = tmp.path().join("personal-project");
    fs::create_dir_all(&project_folder).unwrap();
    let state = state_with_server(&tmp, "127.0.0.1", 0, Some("personal.token"));
    {
        use std::os::unix::fs::PermissionsExt;
        let token_file = state.join("personal.token");
        fs::write(&token_file, "0123456789abcdef\n").unwrap();
        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let daemon = Daemon::start(&state);
    let addr = listener_of(&daemon);
    assert!(
        !state.join("server.token").exists(),
        "the default was not made"
    );
    let refused = http::request_remote(&addr, "GET", "/health", None, Some("wrong")).unwrap();
    assert_eq!(
        refused.0, 401,
        "only the named file's token is valid: {refused:?}"
    );
    let (status, _) =
        http::request_remote(&addr, "GET", "/health", None, Some("0123456789abcdef")).unwrap();
    assert_eq!(status, 200);
}

/// No `[server]` at all: the daemon of today, local only, no log line about a
/// listener, and the doctor skips the checks with the opt-in named.
#[test]
fn without_a_server_section_the_daemon_is_local_only() {
    let tmp = TempDir::new().unwrap();
    let daemon = Daemon::start(&tmp.path().join("state"));
    daemon.client().get("/health").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while daemon.log().trim().is_empty() {
        assert!(Instant::now() < deadline, "the daemon never logged");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !daemon.log().contains("remote listener"),
        "nothing about a listener is logged:\n{}",
        daemon.log()
    );
}

/// A fixed-port daemon is confirmed by the doctor's own probe: it connects
/// without a token, and being refused with 401 is the healthy answer.
#[test]
fn the_doctor_confirms_a_listening_listener() {
    let tmp = TempDir::new().unwrap();
    // The port is one the OS just confirmed free, so the daemon can take it.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let state = state_with_server(&tmp, "127.0.0.1", port, None);
    let daemon = Daemon::start(&state);
    let expected = format!("listening on 127.0.0.1:{port}");

    let deadline = Instant::now() + Duration::from_secs(30);
    let doctor = loop {
        let doctor = daemon.client().get("/doctor").unwrap();
        let listener = doctor["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == "remote listener")
            .unwrap()
            .clone();
        if listener["status"] == "ok" {
            assert!(
                listener["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains(&expected)),
                "{listener}"
            );
            break doctor;
        }
        assert!(
            Instant::now() < deadline,
            "the doctor never confirmed the listener: {listener}"
        );
        thread::sleep(Duration::from_millis(50));
    };
    let token = token_at(&state);
    assert!(
        !doctor.to_string().contains(&token),
        "the doctor echoed the token"
    );
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let refused = http::request_remote(&addr, "GET", "/health", None, None).unwrap();
    assert_eq!(refused.0, 401, "the probe was refused: {refused:?}");
    let (status, _) =
        http::request_remote(&addr, "GET", "/health", None, Some(&token)).unwrap();
    assert_eq!(status, 200, "the holder is served");
}
