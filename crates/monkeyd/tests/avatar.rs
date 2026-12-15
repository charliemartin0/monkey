//! Avatars over the daemon socket, against a stub images endpoint.
//!
//! Nothing here reaches the network beyond 127.0.0.1 and no picture costs
//! anything: the endpoint is a local stub that answers what each test needs.

mod common;

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine as _;
use common::Daemon;
use monkeyd::config;
use monkeyd::http;
use serde_json::{Value, json};
use tempfile::TempDir;

const KEY: &str = "stub-image-key-never-logged";

/// What the stub answers with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Square,
    Wide,
    Jpeg,
    Huge,
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes
}

struct Seen {
    path: String,
    headers: HashMap<String, String>,
    body: Value,
}

/// An OpenAI-compatible `POST /v1/images/generations` that records what it was
/// asked and can be held open, so a generation is genuinely in flight.
struct StubImages {
    base_url: String,
    requests: Arc<Mutex<Vec<Seen>>>,
    gate: Arc<Gate>,
    stop: Arc<AtomicBool>,
    listener: TcpListener,
    thread: Option<JoinHandle<()>>,
}

impl StubImages {
    fn start(shape: Shape) -> StubImages {
        StubImages::launch(shape, false)
    }

    /// The same, but a request is taken and then held until [`StubImages::release`],
    /// so a generation is genuinely in flight.
    fn start_held(shape: Shape) -> StubImages {
        StubImages::launch(shape, true)
    }

    fn launch(shape: Shape, held: bool) -> StubImages {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub binds a port");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let gate = Arc::new(Gate::default());
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let requests = Arc::clone(&requests);
            let gate = Arc::clone(&gate);
            let stop = Arc::clone(&stop);
            let listener = listener.try_clone().unwrap();
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => answer(stream, &requests, &gate, held, shape),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            })
        };
        StubImages {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            requests,
            gate,
            stop,
            listener,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> Vec<Seen> {
        self.requests.lock().unwrap().iter().map(|seen| Seen {
            path: seen.path.clone(),
            headers: seen.headers.clone(),
            body: seen.body.clone(),
        }).collect()
    }

    /// Lets a held answer go.
    fn release(&self) {
        self.gate.release();
    }
}

impl Drop for StubImages {
    fn drop(&mut self) {
        self.gate.release();
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.listener.set_nonblocking(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    ready: Condvar,
}

impl Gate {
    fn pass(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.ready.wait(open).unwrap();
        }
    }

    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.ready.notify_all();
    }
}

fn answer(
    stream: TcpStream,
    requests: &Mutex<Vec<Seen>>,
    gate: &Gate,
    held: bool,
    shape: Shape,
) {
    let mut stream = stream;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => raw.extend_from_slice(&chunk[..read]),
            Err(_) => return,
        }
    };
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = raw[end + 4..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
    }
    body.truncate(length);
    requests.lock().unwrap().push(Seen {
        path,
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    });

    if held {
        gate.pass();
    }

    let base64 = base64::engine::general_purpose::STANDARD;
    let encoded = match shape {
        Shape::Square => base64.encode(png(1024, 1024)),
        Shape::Wide => base64.encode(png(1024, 768)),
        Shape::Jpeg => base64.encode(b"\xff\xd8\xff\xe0 a photograph"),
        // Larger than the body cap before anything parses it.
        Shape::Huge => "A".repeat(9 * 1024 * 1024),
    };
    let payload = json!({ "created": 0, "data": [{ "b64_json": encoded }] }).to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// Writes a key where an endpoint reads it, mode 0600.
fn write_key(path: &Path, value: &str) {
    fs::write(path, format!("{value}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn state_root(tmp: &TempDir) -> PathBuf {
    let state = tmp.path().join("state");
    config::save_key(&state, KEY).unwrap();
    // The image endpoint's key is its own file: the model's key is not it.
    write_key(&state.join("image.key"), KEY);
    state
}

fn with_image(state: &Path, stub: &StubImages) {
    config::save_image(state, &stub.base_url, "stub-image", None).unwrap();
}

fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = check() {
            return value;
        }
        if Instant::now() > deadline {
            panic!("timed out waiting");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// The body and content type of a route that answers with bytes.
fn raw(daemon: &Daemon, method: &str, path: &str) -> (u16, String, Vec<u8>) {
    http::request_raw(&daemon.state.join("monkey.sock"), method, path, None).unwrap()
}

fn new_bot(daemon: &Daemon, name: &str) -> String {
    daemon
        .client()
        .post(
            "/bots",
            &json!({
                "name": name,
                "kind": "specialist",
                "charter": "Finds the thread of a bug and says where it starts.",
            }),
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn an_install_without_an_image_endpoint_says_so_and_keeps_the_bot() {
    let tmp = TempDir::new().unwrap();
    let state = state_root(&tmp);
    let daemon = Daemon::start(&state);
    let bot = new_bot(&daemon, "scout");

    let created = daemon.client().get(&format!("/bots/{bot}")).unwrap();
    assert_eq!(created["avatar"], Value::Null, "a bot without an avatar is normal");

    let (status, _, message) = raw(&daemon, "POST", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 409, "an unconfigured install is a conflict, not a fault");
    let message = String::from_utf8(message).unwrap();
    assert!(message.contains("no image endpoint is configured"), "{message}");
    assert!(message.contains("[image]"), "the message says what to write: {message}");
    assert!(!message.to_lowercase().contains("upgrade"), "{message}");

    let (status, _, _) = raw(&daemon, "GET", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 404, "no avatar is a plain 404");
    let (status, _, body) = raw(&daemon, "DELETE", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 200);
    assert!(String::from_utf8(body).unwrap().contains("\"avatar\":null"));

    let bots = daemon.client().get("/bots").unwrap();
    assert!(bots["bots"].as_array().unwrap().iter().any(|entry| {
        entry["id"] == bot.as_str() && entry["avatar"] == Value::Null
    }));
}

#[test]
fn a_new_bot_gets_an_avatar_while_the_person_waits() {
    let tmp = TempDir::new().unwrap();
    let stub = StubImages::start(Shape::Square);
    let state = state_root(&tmp);
    with_image(&state, &stub);
    let daemon = Daemon::start(&state);

    let bot = new_bot(&daemon, "scout");

    let (content_type, bytes) = until(|| {
        let (status, content_type, bytes) = raw(&daemon, "GET", &format!("/bots/{bot}/avatar"));
        (status == 200).then_some((content_type, bytes))
    });
    assert_eq!(content_type, "image/png");
    assert_eq!(bytes, png(1024, 1024), "the bytes are the endpoint's, unchanged");

    let dir = state.join("bots").join(&bot);
    assert!(dir.join("avatar.png").is_file());
    let record: Value = toml::from_str(&fs::read_to_string(dir.join("avatar.toml")).unwrap()).unwrap();
    assert_eq!(record["source"], "generated");
    assert_eq!(record["file"], "avatar.png");
    assert_eq!(record["model"], "stub-image");
    assert!(
        record["prompt"].as_str().unwrap().contains("scout"),
        "the record keeps the prompt that made it"
    );

    let detail = daemon.client().get(&format!("/bots/{bot}")).unwrap();
    assert_eq!(detail["avatar"]["source"], "generated");
    assert_eq!(detail["avatar"]["url"], format!("/bots/{bot}/avatar"));
    assert!(detail["avatar"]["prompt"].as_str().unwrap().contains("middle 70%"));

    // One poll of every bot carries the fact, never the bytes.
    let bots = daemon.client().get("/bots").unwrap();
    let listed = bots["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == bot.as_str())
        .unwrap()
        .clone();
    assert_eq!(listed["avatar"]["url"], format!("/bots/{bot}/avatar"));
    assert!(!listed.to_string().contains("PNG"));

    let home = daemon.client().get("/home").unwrap();
    let changed = home["changed"]["bots"].as_array().unwrap();
    let row = changed
        .iter()
        .find(|row| row["bot"] == bot.as_str())
        .expect("a bot is on home");
    assert_eq!(row["avatar"]["url"], format!("/bots/{bot}/avatar"));

    // What was asked, and with what: the key travels as a header and nowhere else.
    let requests = stub.requests();
    assert_eq!(requests.len(), 1, "exactly one generation for one bot");
    assert_eq!(requests[0].path, "/v1/images/generations");
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert_eq!(requests[0].body["model"], "stub-image");
    assert_eq!(requests[0].body["size"], "1024x1024");
    assert_eq!(requests[0].body["response_format"], "b64_json");
    assert_eq!(requests[0].body["n"], 1);
    assert!(!requests[0].path.contains(KEY));
    assert!(!requests[0].body.to_string().contains(KEY));
    assert!(!daemon.log().contains(KEY), "the key is never in a log");
}

#[test]
fn a_generation_now_draws_one_and_delete_returns_to_none() {
    let tmp = TempDir::new().unwrap();
    let stub = StubImages::start(Shape::Square);
    let state = state_root(&tmp);
    let daemon = Daemon::start(&state);
    // Made before an endpoint exists, so the two generations below are the only
    // ones and are asked for explicitly.
    let bot = new_bot(&daemon, "scout");
    with_image(&state, &stub);

    let (status, _, body) = raw(&daemon, "POST", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 201, "{}", String::from_utf8_lossy(&body));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["avatar"]["source"], "generated");
    let first = body["avatar"]["id"].as_str().unwrap().to_string();

    let (status, _, body) = raw(&daemon, "POST", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 201);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_ne!(body["avatar"]["id"], first.as_str(), "each avatar has its own identity");

    let (status, _, bytes) = raw(&daemon, "GET", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 200);
    assert_eq!(bytes, png(1024, 1024));

    let (status, _, body) = raw(&daemon, "DELETE", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 200);
    assert!(String::from_utf8(body).unwrap().contains("\"avatar\":null"));
    let (status, _, _) = raw(&daemon, "GET", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 404);
    assert!(!state.join("bots").join(&bot).join("avatar.png").exists());
}

#[test]
fn an_answer_over_the_cap_is_refused_before_it_is_parsed() {
    let tmp = TempDir::new().unwrap();
    let stub = StubImages::start(Shape::Huge);
    let state = state_root(&tmp);
    with_image(&state, &stub);
    let daemon = Daemon::start(&state);

    let bot = new_bot(&daemon, "scout");
    // The automatic generation is bounded the same way; wait for it to settle.
    until(|| (stub.requests().len() == 1).then_some(()));

    let (status, _, body) = raw(&daemon, "POST", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 502);
    let message = String::from_utf8(body).unwrap();
    assert!(message.contains("over"), "{message}");
    assert_eq!(daemon.client().get(&format!("/bots/{bot}")).unwrap()["avatar"], Value::Null);
}

#[test]
fn a_picture_that_is_not_a_square_png_is_refused() {
    let tmp = TempDir::new().unwrap();
    let state = state_root(&tmp);
    let live = {
        let stub = StubImages::start(Shape::Wide);
        with_image(&state, &stub);
        let daemon = Daemon::start(&state);
        let bot = new_bot(&daemon, "scout");
        let (status, _, body) = raw(&daemon, "POST", &format!("/bots/{bot}/avatar"));
        let body = String::from_utf8(body).unwrap();
        assert_eq!(status, 502, "{body}");
        assert!(body.contains("square"), "{body}");
        let (status, _, _) = raw(&daemon, "GET", &format!("/bots/{bot}/avatar"));
        assert_eq!(status, 404, "nothing was stored");
        daemon.client().get(&format!("/bots/{bot}")).unwrap()
    };
    assert_eq!(live["avatar"], Value::Null);
}

#[test]
fn a_jpeg_is_refused_as_not_a_png() {
    let tmp = TempDir::new().unwrap();
    let stub = StubImages::start(Shape::Jpeg);
    let state = state_root(&tmp);
    with_image(&state, &stub);
    let daemon = Daemon::start(&state);
    let bot = new_bot(&daemon, "scout");

    let (status, _, body) = raw(&daemon, "POST", &format!("/bots/{bot}/avatar"));
    let body = String::from_utf8(body).unwrap();
    assert_eq!(status, 502, "{body}");
    assert!(body.contains("not a PNG"), "{body}");
}

#[test]
fn a_generation_that_finishes_late_never_overwrites_a_newer_avatar() {
    let tmp = TempDir::new().unwrap();
    let stub = StubImages::start_held(Shape::Square);
    let state = state_root(&tmp);
    let daemon = Daemon::start(&state);
    // The bot is made before an endpoint exists, so nothing is drawn yet.
    let bot = new_bot(&daemon, "scout");
    with_image(&state, &stub);

    let socket = state.join("monkey.sock");
    let asking = {
        let socket = socket.clone();
        let bot = bot.clone();
        thread::spawn(move || {
            http::request(
                &socket,
                "POST",
                &format!("/bots/{bot}/avatar"),
                None,
            )
        })
    };
    until(|| (stub.requests().len() == 1).then_some(()));

    // The person puts their own picture there while the generation is in flight.
    let dir = state.join("bots").join(&bot);
    fs::write(dir.join("mine.png"), b"the person's own picture").unwrap();
    fs::write(
        dir.join("avatar.toml"),
        "id = \"custom-1\"\nsource = \"custom\"\nfile = \"mine.png\"\nat = \"2026-12-14T15:00:00.000Z\"\n",
    )
    .unwrap();

    stub.release();
    let (status, body) = asking.join().unwrap().unwrap();
    assert_eq!(status, 409, "the late generation was refused: {body}");

    let dir = state.join("bots").join(&bot);
    assert!(!dir.join("avatar.png").exists(), "no second picture was written");
    let (status, content_type, bytes) = raw(&daemon, "GET", &format!("/bots/{bot}/avatar"));
    assert_eq!(status, 200);
    assert_eq!(content_type, "image/png");
    assert_eq!(bytes, b"the person's own picture");
    let record: Value = toml::from_str(&fs::read_to_string(dir.join("avatar.toml")).unwrap()).unwrap();
    assert_eq!(record["source"], "custom");
}

#[test]
fn the_avatar_routes_answer_on_a_bot_that_does_not_exist() {
    let tmp = TempDir::new().unwrap();
    let state = state_root(&tmp);
    let daemon = Daemon::start(&state);
    for (method, path) in [
        ("GET", "/bots/nobody/avatar"),
        ("POST", "/bots/nobody/avatar"),
        ("DELETE", "/bots/nobody/avatar"),
    ] {
        let (status, _, body) = raw(&daemon, method, path);
        assert_eq!(status, 404, "{method} {path}: {}", String::from_utf8_lossy(&body));
    }
}

#[test]
fn the_cli_writes_and_removes_the_image_section_without_ever_printing_the_key() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    config::save_key(&state, KEY).unwrap();

    let set = std::process::Command::new(common::BIN)
        .args([
            "--state",
            state.to_str().unwrap(),
            "config",
            "image",
            "set",
            "--base-url",
            "http://127.0.0.1:9/v1",
            "--model",
            "stub-image",
        ])
        .output()
        .unwrap();
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));

    let show = std::process::Command::new(common::BIN)
        .args(["--state", state.to_str().unwrap(), "config", "show"])
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&show.stdout);
    assert!(shown.contains("image_model stub-image"), "{shown}");
    assert!(
        shown.contains(&format!(
            "image_key_file {}",
            state.join("image.key").display()
        )),
        "the image key is its own file, not the model's: {shown}"
    );
    assert!(
        shown.contains("image key unusable"),
        "a model key alone is not an image key: {shown}"
    );
    assert!(
        !shown.contains(KEY),
        "config show never prints a key: {shown}"
    );

    write_key(&state.join("image.key"), KEY);
    let show = std::process::Command::new(common::BIN)
        .args(["--state", state.to_str().unwrap(), "config", "show"])
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&show.stdout);
    assert!(shown.contains("image key present"), "{shown}");
    assert!(
        !shown.contains(KEY),
        "config show never prints a key: {shown}"
    );

    let off = std::process::Command::new(common::BIN)
        .args(["--state", state.to_str().unwrap(), "config", "image", "off"])
        .output()
        .unwrap();
    assert!(off.status.success());
    let shown = std::process::Command::new(common::BIN)
        .args(["--state", state.to_str().unwrap(), "config", "image", "show"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&shown.stdout).contains("no avatars are drawn here"),
        "{}",
        String::from_utf8_lossy(&shown.stdout)
    );
}
