//! Slice 5 Jev backend evidence: the System One adapter against a local HTTP
//! fixture, the question builder over the rules shortlist, degradation to the
//! rules decision with typed reasons, and the config/preview wire. No live
//! network, no real key.

mod common;

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::Daemon;
use monkey_app::ports::{
    DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError, Session,
    SessionRequest,
};
use monkey_app::{Clock, Live, ProjectStore, use_cases};
use monkey_domain::{DispatchResult, RouteBackend};
use monkey_fs::FsStore;
use monkeyd::Dispatches;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use serde_json::{Value, json};
use tempfile::TempDir;

const MODEL_KEY: &str = "engine-secret-key-not-real-98765";
const JEV_KEY: &str = "jev-secret-key-not-real-54321";

#[derive(Debug, Clone)]
struct SeenRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct TestServer {
    url: String,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    response: Arc<Mutex<(u16, String)>>,
    delay_ms: Arc<Mutex<u64>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    fn start() -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixtures");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let url = format!("http://{}", listener.local_addr().expect("local addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let response = Arc::new(Mutex::new((200u16, "{}".to_string())));
        let delay_ms = Arc::new(Mutex::new(0u64));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_requests = Arc::clone(&requests);
        let thread_response = Arc::clone(&response);
        let thread_delay = Arc::clone(&delay_ms);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let mut header_end = None;
                        while header_end.is_none() {
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(read) => {
                                    buffer.extend_from_slice(&chunk[..read]);
                                    header_end =
                                        buffer.windows(4).position(|window| window == b"\r\n\r\n");
                                    if buffer.len() > 256 * 1024 {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        let Some(split) = header_end else {
                            continue;
                        };
                        let head = String::from_utf8_lossy(&buffer[..split]).to_string();
                        let mut lines = head.split("\r\n");
                        let first = lines.next().unwrap_or_default();
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap_or_default().to_string();
                        let path = parts.next().unwrap_or_default().to_string();
                        let mut headers = HashMap::new();
                        for line in lines {
                            if let Some((name, value)) = line.split_once(':') {
                                headers.insert(
                                    name.trim().to_ascii_lowercase(),
                                    value.trim().to_string(),
                                );
                            }
                        }
                        let content_length = headers
                            .get("content-length")
                            .and_then(|value| value.parse::<usize>().ok())
                            .unwrap_or(0);
                        let mut body_bytes = buffer[split + 4..].to_vec();
                        while body_bytes.len() < content_length {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(read) => body_bytes.extend_from_slice(&chunk[..read]),
                            }
                        }
                        body_bytes.truncate(content_length);
                        let body = String::from_utf8_lossy(&body_bytes).to_string();
                        thread_requests.lock().unwrap().push(SeenRequest {
                            method,
                            path,
                            headers,
                            body,
                        });
                        let delay = *thread_delay.lock().unwrap();
                        if delay > 0 {
                            thread::sleep(Duration::from_millis(delay));
                        }
                        let (status, body) = thread_response.lock().unwrap().clone();
                        let reason = match status {
                            200 => "OK",
                            400 => "Bad Request",
                            401 => "Unauthorized",
                            403 => "Forbidden",
                            413 => "Payload Too Large",
                            415 => "Unsupported Media Type",
                            422 => "Unprocessable Entity",
                            429 => "Too Many Requests",
                            500 => "Internal Server Error",
                            529 => "Overloaded",
                            _ => "Status",
                        };
                        let message = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(message.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        TestServer {
            url,
            requests,
            response,
            delay_ms,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> &str {
        &self.url
    }

    fn set_response(&self, status: u16, body: &str) {
        *self.response.lock().unwrap() = (status, body.to_string());
    }

    fn set_delay_ms(&self, delay: u64) {
        *self.delay_ms.lock().unwrap() = delay;
    }

    fn requests(&self) -> Vec<SeenRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn documented(requests: u32) -> String {
    json!({
        "subscription": {
            "limit": 100,
            "requests": requests,
            "renewsAt": "2099-01-01T00:00:00.000Z"
        }
    })
    .to_string()
}

fn write_key_file(path: &Path, key: &str, mode: u32) {
    fs::write(path, format!("{key}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn write_jev_config(
    state: &Path,
    quota_url: &str,
    jev_url: Option<&str>,
    timeout_ms: u64,
    min_probability: f32,
) {
    fs::create_dir_all(state).unwrap();
    let jev_section = match jev_url {
        Some(url) => format!(
            r#"
[route.jev]
base_url = "{url}"
model = "jev-1.16.0"
key_file = "jev.key"
min_probability = {min_probability}
timeout_ms = {timeout_ms}
max_instruction_chars = 2000
"#
        ),
        None => String::new(),
    };
    let text = format!(
        r#"[model]
base_url = "http://127.0.0.1:9/v1"
model = "mock-model"

[engine]
kind = "omp"
model = "synthetic/strong-model"

[route]
enabled = true
mode = "subscription"
backend = "jev"
reserve_pct = 10.0
spend_down_hours = 24.0
allow_overage = false

[[route.models]]
model = "synthetic/strong-model"
strength = 10.0
burn = 2.0
subscription_eligible = true
context_tokens = 512000

[[route.models]]
model = "synthetic/mid-model"
strength = 5.0
burn = 1.0
subscription_eligible = true
context_tokens = 512000

[[route.models]]
model = "synthetic/cheap-model"
strength = 1.0
burn = 0.5
subscription_eligible = true
context_tokens = 512000

[route.subscription]
provider = "synthetic"
quota_base_url = "{quota_url}"
key_file = "model.key"
refresh_secs = 0
{jev_section}"#
    );
    fs::write(state.join("config.toml"), text).unwrap();
}

struct QuietEngine;

impl Engine for QuietEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Err(EngineError::Unconfigured(
            "a dispatch asks no thread".to_string(),
        ))
    }
}

struct CapturedDispatch {
    model: Option<String>,
    engine: Option<String>,
}

struct ImmediateRun {
    finished: AtomicBool,
}

impl DispatchRun for ImmediateRun {
    fn session(&self) -> String {
        "5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22".to_string()
    }

    fn next(&self, _wait: Duration) -> Result<Option<DispatchEvent>, EngineError> {
        if self.finished.swap(true, Ordering::SeqCst) {
            Ok(None)
        } else {
            Ok(Some(DispatchEvent::Settled {
                result: DispatchResult::new("jev routed work done", vec![], vec![], vec![], None)
                    .unwrap(),
                branch: None,
                artifact: None,
                cost: None,
            }))
        }
    }

    fn steer(&self, _text: &str) -> Result<(), EngineError> {
        Ok(())
    }

    fn cancel(&self, _reason: &str) -> Result<(), EngineError> {
        Ok(())
    }

    fn park(&self) {}
}

struct RecordingDispatcher {
    captured: Mutex<Vec<CapturedDispatch>>,
}

impl Dispatcher for RecordingDispatcher {
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        self.captured.lock().unwrap().push(CapturedDispatch {
            model: request.model_override().map(str::to_string),
            engine: request
                .dispatch
                .route()
                .and_then(|route| route.engine())
                .map(str::to_string),
        });
        Ok(Arc::new(ImmediateRun {
            finished: AtomicBool::new(false),
        }))
    }
}

struct Fixture {
    api: Arc<Api>,
    state: PathBuf,
    project: String,
    bot: String,
    dispatcher: Arc<RecordingDispatcher>,
}

fn fixture(
    tmp: &TempDir,
    quota_url: &str,
    jev_url: Option<&str>,
    timeout_ms: u64,
    min_probability: f32,
    write_jev_key: bool,
) -> Fixture {
    let state = tmp.path().join("state");
    write_jev_config(&state, quota_url, jev_url, timeout_ms, min_probability);
    write_key_file(&state.join("model.key"), MODEL_KEY, 0o600);
    if write_jev_key {
        write_key_file(&state.join("jev.key"), JEV_KEY, 0o600);
    }
    let store = Arc::new(FsStore::open(&state).unwrap());
    let folder = tmp.path().join("work");
    fs::create_dir_all(&folder).unwrap();
    let project =
        use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatcher = Arc::new(RecordingDispatcher {
        captured: Mutex::new(Vec::new()),
    });
    let dispatches = Arc::new(Dispatches::new(
        Arc::clone(&store),
        Arc::clone(&clock),
        Some(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>),
    ));
    let live = Arc::new(Live::new());
    dispatches.bind_live(Arc::clone(&live));
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store,
        engine: Arc::new(QuietEngine) as Arc<dyn Engine>,
        omp: None,
        binding: None,
        clock,
        live,
        dispatches,
        image: Arc::new(monkeyd::Images::new(state.clone())),
        github: Arc::new(monkeyd::github::GhCli::new()),
    });
    Fixture {
        api,
        state,
        project: project.id().to_string(),
        bot: project.default_bot().to_string(),
        dispatcher,
    }
}

fn call(api: &Api, method: &str, path: &str, body: &str) -> (u16, Value) {
    let response = api.handle(&Request {
        method: method.to_string(),
        path: path.to_string(),
        body: body.to_string(),
        authorization: None,
    });
    (
        response.status,
        serde_json::from_str(&response.text_of()).unwrap_or(Value::Null),
    )
}

fn preview(fixture: &Fixture, instruction: &str) -> Value {
    let (status, value) = call(
        &fixture.api,
        "POST",
        "/route/preview",
        &json!({
            "work": "dispatch",
            "instruction": instruction,
            "context_tokens": 12000
        })
        .to_string(),
    );
    assert_eq!(status, 200, "{value}");
    value
}

fn wait_terminal(api: &Api, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (status, value) = call(api, "GET", &format!("/dispatches/{id}"), "");
        assert_eq!(status, 200, "{value}");
        if matches!(
            value["state"].as_str(),
            Some("settled" | "failed" | "cancelled")
        ) {
            return value;
        }
        assert!(Instant::now() < deadline, "dispatch stayed live: {value}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn jev_success_refines_the_rules_shortlist_and_records_metadata() {
    let tmp = TempDir::new().unwrap();
    let quota = TestServer::start();
    quota.set_response(200, &documented(20));
    let jev = TestServer::start();
    jev.set_response(
        200,
        &json!({
            "model": "jev-1.16.0",
            "answers": {
                "route": {
                    "type": "choice",
                    "choice": "omp:synthetic/cheap-model",
                    "confidence": 0.78,
                    "probabilities": {
                        "omp:synthetic/strong-model": 0.10,
                        "omp:synthetic/mid-model": 0.06,
                        "omp:synthetic/cheap-model": 0.84
                    }
                },
                "fits": { "type": "noul", "noul": 0.96 }
            },
            "usage": { "input_tokens": 157, "output_tokens": 9 }
        })
        .to_string(),
    );
    let fixture = fixture(&tmp, quota.url(), Some(jev.url()), 2000, 0.65, true);
    let long_instruction = format!("fix the failing test {}TAIL_SECRET", "x".repeat(2500));
    let (status, dispatch) = call(
        &fixture.api,
        "POST",
        "/dispatches",
        &json!({
            "bot": fixture.bot,
            "project": fixture.project,
            "instruction": long_instruction
        })
        .to_string(),
    );
    assert_eq!(status, 201, "{dispatch}");
    let route = &dispatch["route"];
    assert_eq!(route["backend"], "jev");
    assert_eq!(route["model"], "synthetic/cheap-model");
    assert_eq!(route["engine"], "omp");
    assert!(route["degraded"].is_null());
    assert_eq!(route["confidence"], 0.84);
    assert!(
        route["reason"].as_str().unwrap().starts_with("jev_choice:"),
        "{route}"
    );
    assert_eq!(route["jev"]["model"], "jev-1.16.0");
    assert_eq!(route["jev"]["choice"], "omp:synthetic/cheap-model");
    assert_eq!(route["jev"]["top_probability"], 0.84);
    assert_eq!(route["jev"]["fits_noul"], 0.96);
    assert_eq!(route["jev"]["reported_confidence"], 0.78);
    assert_eq!(
        route["jev"]["probabilities"]["omp:synthetic/strong-model"],
        0.10
    );
    assert_eq!(route["jev"]["input_tokens"], 157);
    let id = dispatch["id"].as_str().unwrap().to_string();
    let settled = wait_terminal(&fixture.api, &id);
    assert_eq!(settled["route"], dispatch["route"]);
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[0]
            .model
            .as_deref(),
        Some("synthetic/cheap-model")
    );
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[0]
            .engine
            .as_deref(),
        Some("omp")
    );
    let stored = FsStore::open(&fixture.state)
        .unwrap()
        .dispatch(&monkey_domain::Id::parse(id).unwrap())
        .unwrap();
    let stored_route = stored.route().unwrap();
    assert_eq!(stored_route.backend(), RouteBackend::Jev);
    assert_eq!(stored_route.model(), Some("synthetic/cheap-model"));
    assert_eq!(stored_route.confidence(), Some(0.84));
    assert_eq!(
        stored_route.jev().unwrap().choice(),
        Some("omp:synthetic/cheap-model")
    );
    assert_eq!(
        stored_route
            .jev()
            .unwrap()
            .probabilities()
            .get("omp:synthetic/cheap-model"),
        Some(&0.84)
    );

    let seen = jev.requests();
    assert_eq!(seen.len(), 1);
    let request = &seen[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/systemone");
    assert_eq!(
        request.headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {JEV_KEY}").as_str())
    );
    assert_eq!(
        request.headers.get("content-type").map(String::as_str),
        Some("application/json")
    );
    let body: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(body["model"], "jev-1.16.0");
    assert_eq!(body["state"]["work_class"], "dispatch");
    assert_eq!(
        body["state"]["instruction"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        2000,
        "the instruction excerpt is bounded to 2000 chars"
    );
    assert_eq!(body["state"]["instruction_truncated"], true);
    assert!(
        !body["state"]["instruction"]
            .as_str()
            .unwrap()
            .contains("TAIL_SECRET")
    );
    assert_eq!(body["state"]["quota"]["usage_pct"], 20.0);
    assert_eq!(body["state"]["quota"]["remaining_pct"], 80.0);
    assert_eq!(body["state"]["candidates"].as_array().unwrap().len(), 3);
    assert_eq!(
        body["state"]["candidates"][0]["engine"], "omp",
        "features include engine kind"
    );
    assert_eq!(body["state"]["candidates"][0]["chosen_by_rules"], true);
    assert_eq!(body["questions"]["route"]["type"], "choice");
    assert_eq!(body["questions"]["fits"]["type"], "noul");
    let criteria = body["questions"]["route"]["criteria"].as_object().unwrap();
    assert_eq!(criteria.len(), 3);
    let description = criteria
        .get("omp:synthetic/strong-model")
        .unwrap()
        .as_str()
        .unwrap();
    assert!(description.contains("engine omp"), "{description}");
    assert!(description.contains("ability"), "{description}");
    assert!(description.contains("subscription burn"), "{description}");
    assert!(description.contains("quota headroom"), "{description}");
    let wire = dispatch.to_string();
    assert!(!wire.contains(JEV_KEY), "dispatch JSON leaked the Jev key");
    assert!(
        !wire.contains(MODEL_KEY),
        "dispatch JSON leaked the engine key"
    );
    assert!(
        !request.body.contains(JEV_KEY),
        "request body carried the key"
    );
    assert!(
        !request.body.contains(MODEL_KEY),
        "request body carried the engine key"
    );

    println!("EVIDENCE jev success route = {}", dispatch["route"]);
    println!("EVIDENCE jev request = {}", request.body);
}

#[test]
fn route_preview_shows_both_the_rules_result_and_the_jev_refinement() {
    let tmp = TempDir::new().unwrap();
    let quota = TestServer::start();
    quota.set_response(200, &documented(20));
    let jev = TestServer::start();
    jev.set_response(
        200,
        &json!({
            "model": "jev-1.16.0",
            "answers": {
                "route": {
                    "type": "choice",
                    "choice": "omp:synthetic/cheap-model",
                    "confidence": 0.78,
                    "probabilities": {
                        "omp:synthetic/strong-model": 0.10,
                        "omp:synthetic/mid-model": 0.06,
                        "omp:synthetic/cheap-model": 0.84
                    }
                },
                "fits": { "type": "noul", "noul": 0.96 }
            },
            "usage": { "input_tokens": 157, "output_tokens": 9 }
        })
        .to_string(),
    );
    let fixture = fixture(&tmp, quota.url(), Some(jev.url()), 2000, 0.65, true);
    let forwarded = preview(&fixture, "fix the failing pagination test");
    assert_eq!(forwarded["backend"], "jev", "{forwarded}");
    assert_eq!(forwarded["target"], "model");
    assert_eq!(forwarded["model"], "synthetic/cheap-model");
    assert_eq!(forwarded["engine"], "omp");
    assert!(forwarded["degraded"].is_null());
    assert_eq!(forwarded["confidence"], 0.84);
    assert_eq!(forwarded["rules"]["backend"], "rules");
    assert_eq!(forwarded["rules"]["model"], "synthetic/strong-model");
    assert!(
        forwarded["rules"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("prefer_subscription"),
        "{}",
        forwarded["rules"]
    );
    assert!(forwarded["rules"]["degraded"].is_null());
    assert_eq!(forwarded["jev"]["status"], "refined");
    assert_eq!(forwarded["jev"]["called"], true);
    assert_eq!(forwarded["jev"]["choice"], "omp:synthetic/cheap-model");
    assert_eq!(forwarded["jev"]["chosen_model"], "synthetic/cheap-model");
    assert_eq!(forwarded["jev"]["top_probability"], 0.84);
    assert_eq!(forwarded["jev"]["margin"], 0.74);
    assert_eq!(forwarded["jev"]["fits_noul"], 0.96);
    assert_eq!(forwarded["jev"]["reported_confidence"], 0.78);
    assert_eq!(
        forwarded["jev"]["probabilities"]["omp:synthetic/cheap-model"],
        0.84
    );
    assert!(
        forwarded["jev"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| { note.as_str().unwrap().starts_with("jev_choice:") })
    );
    let chosen: Vec<&Value> = forwarded["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["chosen"] == true)
        .collect();
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0]["model"], "synthetic/cheap-model");
    assert!(
        chosen[0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str() == Some("chosen: jev_choice"))
    );
    println!("EVIDENCE jev preview refined = {forwarded}");

    // Low probability keeps the rules decision and records why.
    jev.set_response(
        200,
        &json!({
            "model": "jev-1.16.0",
            "answers": {
                "route": {
                    "type": "choice",
                    "choice": "omp:synthetic/cheap-model",
                    "confidence": 0.55,
                    "probabilities": {
                        "omp:synthetic/strong-model": 0.40,
                        "omp:synthetic/mid-model": 0.05,
                        "omp:synthetic/cheap-model": 0.55
                    }
                },
                "fits": { "type": "noul", "noul": 0.95 }
            },
            "usage": { "input_tokens": 157, "output_tokens": 9 }
        })
        .to_string(),
    );
    let degraded = preview(&fixture, "fix the failing pagination test");
    assert_eq!(degraded["backend"], "rules", "{degraded}");
    assert_eq!(degraded["target"], "model");
    assert_eq!(degraded["model"], "synthetic/strong-model");
    assert_eq!(degraded["degraded"], "jev_low_confidence");
    let reason = degraded["reason"].as_str().unwrap();
    assert!(reason.starts_with("prefer_subscription:"), "{reason}");
    assert!(reason.contains("jev_low_confidence"), "{reason}");
    assert!(reason.contains("synthetic/cheap-model"), "{reason}");
    assert!(reason.contains("0.55"), "{reason}");
    assert_eq!(degraded["rules"]["model"], "synthetic/strong-model");
    assert!(degraded["rules"]["degraded"].is_null());
    assert_eq!(degraded["jev"]["status"], "degraded");
    assert_eq!(degraded["jev"]["degraded"], "jev_low_confidence");
    assert_eq!(degraded["jev"]["choice"], "omp:synthetic/cheap-model");
    assert_eq!(degraded["jev"]["top_probability"], 0.55);
    assert!(
        degraded["jev"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| { note.as_str().unwrap().starts_with("jev_low_confidence:") })
    );
    let chosen: Vec<&Value> = degraded["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["chosen"] == true)
        .collect();
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0]["model"], "synthetic/strong-model");
    println!("EVIDENCE jev preview degraded = {degraded}");

    // The uncertain companion Noul degrades too.
    jev.set_response(
        200,
        &json!({
            "model": "jev-1.16.0",
            "answers": {
                "route": {
                    "type": "choice",
                    "choice": "omp:synthetic/cheap-model",
                    "confidence": 0.78,
                    "probabilities": {
                        "omp:synthetic/strong-model": 0.10,
                        "omp:synthetic/mid-model": 0.06,
                        "omp:synthetic/cheap-model": 0.84
                    }
                },
                "fits": { "type": "noul", "noul": 0.40 }
            }
        })
        .to_string(),
    );
    let uncertain = preview(&fixture, "fix the failing pagination test");
    assert_eq!(uncertain["backend"], "rules");
    assert_eq!(uncertain["model"], "synthetic/strong-model");
    assert_eq!(uncertain["degraded"], "jev_low_confidence");
    assert!(uncertain["reason"].as_str().unwrap().contains("fits noul"));
    assert_eq!(uncertain["jev"]["fits_noul"], 0.40);
}

#[test]
fn jev_low_margin_degrades_above_a_lowered_probability_threshold() {
    let tmp = TempDir::new().unwrap();
    let quota = TestServer::start();
    quota.set_response(200, &documented(20));
    let jev = TestServer::start();
    jev.set_response(
        200,
        &json!({
            "model": "jev-1.16.0",
            "answers": {
                "route": {
                    "type": "choice",
                    "choice": "omp:synthetic/cheap-model",
                    "confidence": 0.44,
                    "probabilities": {
                        "omp:synthetic/strong-model": 0.40,
                        "omp:synthetic/mid-model": 0.16,
                        "omp:synthetic/cheap-model": 0.44
                    }
                },
                "fits": { "type": "noul", "noul": 0.95 }
            }
        })
        .to_string(),
    );
    let fixture = fixture(&tmp, quota.url(), Some(jev.url()), 2000, 0.40, true);
    let value = preview(&fixture, "fix the failing pagination test");
    assert_eq!(value["backend"], "rules", "{value}");
    assert_eq!(value["model"], "synthetic/strong-model");
    assert_eq!(value["degraded"], "jev_low_confidence");
    assert!(
        value["reason"].as_str().unwrap().contains("margin"),
        "{}",
        value["reason"]
    );
    assert_eq!(value["jev"]["top_probability"], 0.44);
    assert_eq!(value["jev"]["margin"], 0.04);
}

#[test]
fn invalid_json_and_http_errors_degrade_with_typed_reasons_and_keep_dispatching() {
    let tmp = TempDir::new().unwrap();
    let quota = TestServer::start();
    quota.set_response(200, &documented(20));
    let jev = TestServer::start();
    let fixture = fixture(&tmp, quota.url(), Some(jev.url()), 2000, 0.65, true);

    jev.set_response(200, "not json at all");
    let invalid = preview(&fixture, "fix the test");
    assert_eq!(invalid["backend"], "rules", "{invalid}");
    assert_eq!(invalid["model"], "synthetic/strong-model");
    assert_eq!(invalid["degraded"], "jev_invalid_response");
    assert_eq!(invalid["jev"]["status"], "degraded");
    assert_eq!(invalid["jev"]["degraded"], "jev_invalid_response");
    assert!(
        invalid["reason"]
            .as_str()
            .unwrap()
            .contains("jev_invalid_response")
    );
    assert!(!invalid.to_string().contains(JEV_KEY));

    jev.set_response(
        200,
        &json!({
            "answers": {
                "route": {
                    "type": "choice",
                    "choice": "omp:invented/model",
                    "confidence": 0.9,
                    "probabilities": {
                        "omp:invented/model": 0.9,
                        "omp:synthetic/strong-model": 0.1
                    }
                },
                "fits": { "type": "noul", "noul": 0.95 }
            }
        })
        .to_string(),
    );
    let outside = preview(&fixture, "fix the test");
    assert_eq!(outside["backend"], "rules");
    assert_eq!(outside["model"], "synthetic/strong-model");
    assert_eq!(outside["degraded"], "jev_invalid_response");

    for (status, code) in [
        (401, "jev_auth_rejected"),
        (403, "jev_auth_rejected"),
        (422, "jev_request_rejected"),
        (400, "jev_request_rejected"),
        (429, "jev_rate_limited"),
        (529, "jev_overloaded"),
        (500, "jev_upstream_error"),
    ] {
        jev.set_response(status, "{\"error\":\"nope\"}");
        let value = preview(&fixture, "fix the test");
        assert_eq!(value["backend"], "rules", "{status} -> {value}");
        assert_eq!(
            value["model"], "synthetic/strong-model",
            "{status} -> {value}"
        );
        assert_eq!(value["degraded"], code, "{status} -> {value}");
        assert_eq!(value["jev"]["degraded"], code, "{status} -> {value}");
        assert_eq!(value["jev"]["called"], true);
        assert!(
            value["reason"].as_str().unwrap().contains(code),
            "{status} -> {}",
            value["reason"]
        );
        assert!(!value.to_string().contains(JEV_KEY));
    }

    // A degraded Jev call still lets the dispatch run on the rules choice.
    jev.set_response(429, "{}");
    let (status, dispatch) = call(
        &fixture.api,
        "POST",
        "/dispatches",
        &json!({
            "bot": fixture.bot,
            "project": fixture.project,
            "instruction": "fix the test"
        })
        .to_string(),
    );
    assert_eq!(status, 201, "{dispatch}");
    assert_eq!(dispatch["route"]["backend"], "rules");
    assert_eq!(dispatch["route"]["model"], "synthetic/strong-model");
    assert_eq!(dispatch["route"]["degraded"], "jev_rate_limited");
    let id = dispatch["id"].as_str().unwrap().to_string();
    let settled = wait_terminal(&fixture.api, &id);
    assert_eq!(settled["state"], "settled");
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[0]
            .model
            .as_deref(),
        Some("synthetic/strong-model")
    );
}

#[test]
fn jev_timeout_and_unreachable_degrade_without_hanging_routing() {
    let tmp = TempDir::new().unwrap();
    let quota = TestServer::start();
    quota.set_response(200, &documented(20));
    let jev = TestServer::start();
    jev.set_delay_ms(4000);
    let fixture = fixture(&tmp, quota.url(), Some(jev.url()), 100, 0.65, true);
    let started = Instant::now();
    let timed_out = preview(&fixture, "fix the test");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(3500),
        "routing waited {elapsed:?} on a 100ms timeout"
    );
    assert_eq!(timed_out["backend"], "rules", "{timed_out}");
    assert_eq!(timed_out["model"], "synthetic/strong-model");
    assert_eq!(timed_out["degraded"], "jev_unreachable");
    assert!(
        timed_out["reason"].as_str().unwrap().contains("timed out"),
        "{}",
        timed_out["reason"]
    );
    assert_eq!(timed_out["jev"]["degraded"], "jev_unreachable");
    drop(jev);

    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_url = format!("http://{}", dead.local_addr().unwrap());
    drop(dead);
    let unreachable = {
        let state = tmp.path().join("unreachable-state");
        write_jev_config(&state, quota.url(), Some(&dead_url), 500, 0.65);
        write_key_file(&state.join("model.key"), MODEL_KEY, 0o600);
        write_key_file(&state.join("jev.key"), JEV_KEY, 0o600);
        let store = Arc::new(FsStore::open(&state).unwrap());
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let dispatches = Arc::new(Dispatches::new(
            Arc::clone(&store),
            Arc::clone(&clock),
            None,
        ));
        let live = Arc::new(Live::new());
        dispatches.bind_live(Arc::clone(&live));
        let api = Api {
            summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
            store,
            engine: Arc::new(QuietEngine) as Arc<dyn Engine>,
            omp: None,
            binding: None,
            clock,
            live,
            dispatches,
            image: Arc::new(monkeyd::Images::new(state.clone())),
            github: Arc::new(monkeyd::github::GhCli::new()),
        };
        let response = api.handle(&Request {
            method: "POST".to_string(),
            path: "/route/preview".to_string(),
            body: json!({"work": "dispatch", "instruction": "fix", "context_tokens": 1000})
                .to_string(),
            authorization: None,
        });
        assert_eq!(response.status, 200, "{}", response.text_of());
        serde_json::from_str::<Value>(&response.text_of()).unwrap()
    };
    assert_eq!(unreachable["backend"], "rules", "{unreachable}");
    assert_eq!(unreachable["degraded"], "jev_unreachable");
    assert!(
        unreachable["reason"]
            .as_str()
            .unwrap()
            .contains("unreachable"),
        "{}",
        unreachable["reason"]
    );
}

#[test]
fn missing_or_insecure_jev_key_and_absent_section_degrade_typed() {
    let tmp = TempDir::new().unwrap();
    let quota = TestServer::start();
    quota.set_response(200, &documented(20));
    let jev = TestServer::start();

    // Missing key file: not configured, no HTTP call.
    let missing = fixture(&tmp, quota.url(), Some(jev.url()), 2000, 0.65, false);
    let value = preview(&missing, "fix the test");
    assert_eq!(value["backend"], "rules", "{value}");
    assert_eq!(value["model"], "synthetic/strong-model");
    assert_eq!(value["degraded"], "jev_not_configured");
    assert_eq!(value["jev"]["degraded"], "jev_not_configured");
    assert_eq!(jev.request_count(), 0, "no request without a key");

    // Insecure key file.
    write_key_file(&missing.state.join("jev.key"), JEV_KEY, 0o644);
    let insecure = preview(&missing, "fix the test");
    assert_eq!(insecure["backend"], "rules");
    assert_eq!(insecure["degraded"], "jev_key_rejected");
    assert!(
        insecure["reason"]
            .as_str()
            .unwrap()
            .contains("readable by other users"),
        "{}",
        insecure["reason"]
    );
    assert!(!insecure.to_string().contains(JEV_KEY));
    assert_eq!(jev.request_count(), 0, "no request with an insecure key");

    // Empty key file.
    write_key_file(&missing.state.join("jev.key"), "   ", 0o600);
    let empty = preview(&missing, "fix the test");
    assert_eq!(empty["degraded"], "jev_key_rejected");
    assert!(empty["reason"].as_str().unwrap().contains("empty"));
    assert_eq!(jev.request_count(), 0);

    // The key is fine, but [route.jev] is absent: backend unavailable.
    let tmp2 = TempDir::new().unwrap();
    let no_section = fixture(&tmp2, quota.url(), None, 2000, 0.65, true);
    let value = preview(&no_section, "fix the test");
    assert_eq!(value["backend"], "rules");
    assert_eq!(value["model"], "synthetic/strong-model");
    assert_eq!(value["degraded"], "jev_not_configured");
    assert_eq!(jev.request_count(), 0);
}

#[test]
fn config_route_settings_accepts_jev_and_persists_the_jev_section() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    write_jev_config(&state, "http://127.0.0.1:9", None, 2000, 0.65);
    let jev = TestServer::start();
    let missing_omp = tmp.path().join("no-such-omp");
    let daemon = Daemon::start_with_env(&state, &[("MONKEY_OMP", missing_omp.into_os_string())]);
    let client = daemon.client();
    write_key_file(&state.join("model.key"), MODEL_KEY, 0o600);
    write_key_file(&state.join("jev.key"), JEV_KEY, 0o600);

    let config = client.get("/config").unwrap();
    assert_eq!(config["route"]["backends"], json!(["rules", "jev"]));
    assert_eq!(config["route"]["backend"], "jev");
    assert_eq!(config["route"]["jev"]["configured"], false);
    assert_eq!(config["route"]["jev"]["model"], "jev-1.16.0");
    assert_eq!(config["route"]["jev"]["key"], "present");

    let (status, saved) = post(
        &state,
        "/config/route/settings",
        &json!({
            "enabled": true,
            "mode": "subscription",
            "backend": "jev",
            "models": [
                {
                    "model": "synthetic/strong-model",
                    "strength": 10.0,
                    "burn": 2.0,
                    "subscription_eligible": true,
                    "context_tokens": 512000
                },
                {
                    "model": "synthetic/cheap-model",
                    "strength": 1.0,
                    "burn": 0.5,
                    "subscription_eligible": true,
                    "context_tokens": 512000
                }
            ],
            "jev": {
                "base_url": jev.url(),
                "model": "jev-1.16.0",
                "key_file": "jev.key",
                "min_probability": 0.7,
                "timeout_ms": 1000,
                "max_instruction_chars": 1800
            }
        }),
    );
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["route"]["backend"], "jev");
    assert_eq!(saved["route"]["enabled"], true);
    assert_eq!(saved["route"]["jev"]["base_url"], jev.url());
    assert_eq!(saved["route"]["jev"]["model"], "jev-1.16.0");
    assert_eq!(
        saved["route"]["jev"]["key_file"],
        state.join("jev.key").to_str().unwrap()
    );
    assert_eq!(saved["route"]["jev"]["key"], "present");
    assert_eq!(saved["route"]["jev"]["configured"], true);
    assert_eq!(saved["route"]["jev"]["min_probability"], 0.7);
    assert_eq!(saved["route"]["jev"]["timeout_ms"], 1000);
    assert_eq!(saved["route"]["jev"]["max_instruction_chars"], 1800);
    let persisted = client.get("/config").unwrap();
    assert_eq!(persisted["route"]["jev"]["base_url"], jev.url());
    assert_eq!(persisted["route"]["jev"]["configured"], true);
    let config_text = fs::read_to_string(state.join("config.toml")).unwrap();
    assert!(config_text.contains("[route.jev]"), "{config_text}");
    assert!(!config_text.contains(JEV_KEY), "config.toml leaked the key");
    assert!(
        !config_text.contains(MODEL_KEY),
        "config.toml leaked the key"
    );
    assert!(!saved.to_string().contains(JEV_KEY));
    assert!(!saved.to_string().contains(MODEL_KEY));

    for body in [
        json!({"jev": {"base_url": "ftp://bad"}}),
        json!({"jev": {"base_url": ""}}),
        json!({"jev": {"model": "bad model"}}),
        json!({"jev": {"key_file": ""}}),
        json!({"jev": {"min_probability": 1.5}}),
        json!({"jev": {"timeout_ms": 0}}),
        json!({"jev": {"timeout_ms": 60000}}),
        json!({"jev": {"max_instruction_chars": 4000}}),
        json!({"jev": {"unknown": 1}}),
        json!({"jev": "not-an-object"}),
    ] {
        let (status, refused) = post(&state, "/config/route/settings", &body);
        assert_eq!(status, 400, "{body} -> {refused}");
        assert_eq!(refused["section"], "route", "{body} -> {refused}");
        assert_eq!(refused["field"], "jev", "{body} -> {refused}");
        assert_eq!(
            refused["reason"], "invalid_jev_entry",
            "{body} -> {refused}"
        );
    }
    let unchanged = client.get("/config").unwrap();
    assert_eq!(unchanged["route"]["jev"]["base_url"], jev.url());
    assert_eq!(unchanged["route"]["jev"]["min_probability"], 0.7);

    let (status, cleared) = post(&state, "/config/route/settings", &json!({"jev": null}));
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["route"]["jev"]["configured"], false);
    assert_eq!(cleared["route"]["backend"], "jev");
    let config_text = fs::read_to_string(state.join("config.toml")).unwrap();
    assert!(!config_text.contains("[route.jev]"), "{config_text}");
    let log = daemon.log();
    assert!(!log.contains(JEV_KEY), "daemon log leaked the Jev key");
    assert!(!log.contains(MODEL_KEY), "daemon log leaked the engine key");
    daemon.stop();
}

fn post(state: &Path, path: &str, body: &Value) -> (u16, Value) {
    let socket = monkeyd::client::socket_for(state);
    let (status, text) =
        monkeyd::http::request(&socket, "POST", path, Some(&body.to_string())).unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}
