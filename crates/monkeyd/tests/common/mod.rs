//! Test fixtures: a daemon process and a mock OpenAI-compatible endpoint.
//!
//! Nothing here touches the network beyond 127.0.0.1 and no test needs a key.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use monkeyd::Client;

pub const BIN: &str = env!("CARGO_BIN_EXE_monkeyd");

pub struct Daemon {
    child: Child,
    pub state: PathBuf,
    pub log: PathBuf,
}

impl Daemon {
    pub fn start(state: &Path) -> Daemon {
        Self::start_with_omp(state, None)
    }

    pub fn start_with_omp(state: &Path, omp: Option<&Path>) -> Daemon {
        let vars: Vec<(&str, std::ffi::OsString)> = omp
            .map(|path| vec![("MONKEY_OMP", path.as_os_str().to_os_string())])
            .unwrap_or_default();
        Self::start_with_env(state, &vars)
    }

    pub fn start_with_env(state: &Path, vars: &[(&str, std::ffi::OsString)]) -> Daemon {
        let state = state.to_path_buf();
        let log = state.with_extension("monkeyd.log");
        let file = File::create(&log).expect("log file");
        let mut command = Command::new(BIN);
        for (name, value) in vars {
            command.env(name, value);
        }
        let child = command
            .arg("--state")
            .arg(&state)
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::from(file.try_clone().expect("log clone")))
            .stderr(Stdio::from(file))
            .spawn()
            .expect("monkeyd starts");
        let daemon = Daemon { child, state, log };
        daemon.wait_until_live();
        daemon
    }

    pub fn client(&self) -> Client {
        Client::new(self.state.join("monkey.sock"))
    }

    pub fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    pub fn stop(mut self) {
        self.kill();
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn wait_until_live(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if self.client().get("/health").is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "monkeyd never answered on {}\n{}",
            self.state.display(),
            self.log()
        );
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
    }
}

pub fn folder(root: &Path, name: &str) -> PathBuf {
    let folder = root.join(name);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
    folder
}

#[derive(Debug, Clone)]
pub struct Recorded {
    pub headers: HashMap<String, String>,
    pub body: serde_json::Value,
}

/// An OpenAI-compatible `POST /v1/chat/completions` that records what it was asked.
pub struct MockModel {
    pub base_url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    reply: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    gate: Arc<Gate>,
    listener: TcpListener,
    thread: Option<JoinHandle<()>>,
}

/// Holds a model reply until a test lets it go, so a turn can be inspected while
/// it is genuinely in flight.
#[derive(Default)]
pub struct Gate {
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

    pub fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.ready.notify_all();
    }
}

impl MockModel {
    pub fn start(reply: &str) -> MockModel {
        let model = MockModel::start_held(reply);
        model.gate.release();
        model
    }

    /// A model that takes the request and then waits: the turn stays in flight
    /// until [`Gate::release`].
    pub fn start_held(reply: &str) -> MockModel {
        let listener = TcpListener::bind("127.0.0.1:0").expect("mock binds a port");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reply = Arc::new(Mutex::new(reply.to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Gate::default());

        let thread = {
            let requests = Arc::clone(&requests);
            let reply = Arc::clone(&reply);
            let stop = Arc::clone(&stop);
            let gate = Arc::clone(&gate);
            let listener = listener.try_clone().unwrap();
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => answer(stream, &requests, &reply, &gate),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            })
        };

        MockModel {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            requests,
            reply,
            stop,
            gate,
            listener,
            thread: Some(thread),
        }
    }

    /// Lets a held reply go.
    pub fn release(&self) {
        self.gate.release();
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    pub fn set_reply(&self, reply: &str) {
        *self.reply.lock().unwrap() = reply.to_string();
    }

    /// The system message of request `index`.
    pub fn system_prompt(&self, index: usize) -> String {
        self.requests()[index].body["messages"][0]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

impl Drop for MockModel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.listener.set_nonblocking(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(stream: TcpStream, requests: &Mutex<Vec<Recorded>>, reply: &Mutex<String>, gate: &Gate) {
    let mut stream = stream;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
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
    let mut headers = HashMap::new();
    for line in head.split("\r\n").skip(1) {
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
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    requests.lock().unwrap().push(Recorded { headers, body });

    gate.pass();
    let reply = reply.lock().unwrap().clone();
    let payload = serde_json::json!({
        "id": "mock",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": reply },
            "finish_reason": "stop"
        }]
    })
    .to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}
