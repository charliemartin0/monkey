//! Slice 1 routing evidence: the Synthetic quota adapter against a local fake
//! quota server, the `/config` route section, dispatch route records and model
//! override propagation. No live network, no real key.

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
use monkey_app::{Budget, BudgetError, Clock, ProjectStore, QuotaProvider, use_cases};
use monkey_domain::{DispatchResult, Timestamp};
use monkey_fs::FsStore;
use monkeyd::Dispatches;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use monkeyd::quota::{SyntheticQuota, parse_budget};
use serde_json::{Value, json};
use tempfile::TempDir;

const SECRET_KEY: &str = "test-secret-key-not-real-12345";

#[derive(Debug, Clone)]
struct QuotaRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

/// A tiny local HTTP/1.1 server that answers every request with the configured
/// status and body and records the headers it received.
struct QuotaServer {
    url: String,
    requests: Arc<Mutex<Vec<QuotaRequest>>>,
    response: Arc<Mutex<(u16, String)>>,
    delay_ms: Arc<Mutex<u64>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl QuotaServer {
    fn start() -> QuotaServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake quota server");
        listener.set_nonblocking(true).expect("nonblocking listener");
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
                        let mut chunk = [0u8; 2048];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(read) => {
                                    buffer.extend_from_slice(&chunk[..read]);
                                    if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        let text = String::from_utf8_lossy(&buffer);
                        let mut lines = text.split("\r\n");
                        let first = lines.next().unwrap_or_default();
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap_or_default().to_string();
                        let path = parts.next().unwrap_or_default().to_string();
                        let mut headers = HashMap::new();
                        for line in lines {
                            if line.is_empty() {
                                break;
                            }
                            if let Some((name, value)) = line.split_once(':') {
                                headers.insert(
                                    name.trim().to_ascii_lowercase(),
                                    value.trim().to_string(),
                                );
                            }
                        }
                        thread_requests
                            .lock()
                            .unwrap()
                            .push(QuotaRequest { method, path, headers });
                        let delay = *thread_delay.lock().unwrap();
                        if delay > 0 {
                            thread::sleep(Duration::from_millis(delay));
                        }
                        let (status, body) = thread_response.lock().unwrap().clone();
                        let reason = match status {
                            200 => "OK",
                            401 => "Unauthorized",
                            500 => "Internal Server Error",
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
        QuotaServer {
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

    fn requests(&self) -> Vec<QuotaRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Drop for QuotaServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct ManualClock {
    now: Mutex<Timestamp>,
}

impl ManualClock {
    fn new(millis: u64) -> ManualClock {
        ManualClock {
            now: Mutex::new(Timestamp::from_millis(millis)),
        }
    }

    fn advance_ms(&self, millis: u64) {
        let mut now = self.now.lock().unwrap();
        *now = Timestamp::from_millis(now.millis() + millis);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.now.lock().unwrap()
    }
}

fn write_key(state: &Path, key: &str) {
    let path = state.join("model.key");
    fs::write(&path, format!("{key}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn write_config(state: &Path, quota_base_url: &str, enabled: bool, refresh_secs: u64) {
    fs::create_dir_all(state).unwrap();
    let text = format!(
        r#"[model]
base_url = "http://127.0.0.1:9/v1"
model = "mock-model"

[engine]
kind = "omp"
model = "synthetic/default-model"

[route]
enabled = {enabled}
mode = "subscription"
backend = "rules"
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
model = "synthetic/cheap-model"
strength = 1.0
burn = 0.5
subscription_eligible = true
context_tokens = 512000

[route.subscription]
provider = "synthetic"
quota_base_url = "{quota_base_url}"
key_file = "model.key"
refresh_secs = {refresh_secs}
"#
    );
    fs::write(state.join("config.toml"), text).unwrap();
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
                result: DispatchResult::new("routed work done", vec![], vec![], vec![], None)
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

fn fixture(tmp: &TempDir, quota_url: &str, enabled: bool) -> Fixture {
    let state = tmp.path().join("state");
    write_config(&state, quota_url, enabled, 0);
    write_key(&state, SECRET_KEY);
    let store = Arc::new(FsStore::open(&state).unwrap());
    let folder = tmp.path().join("work");
    fs::create_dir_all(&folder).unwrap();
    let project = use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap())
        .unwrap();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatcher = Arc::new(RecordingDispatcher {
        captured: Mutex::new(Vec::new()),
    });
    let dispatches = Arc::new(Dispatches::new(
        Arc::clone(&store),
        Arc::clone(&clock),
        Some(Arc::clone(&dispatcher) as Arc<dyn Dispatcher>),
    ));
    let live = Arc::new(monkey_app::Live::new());
    dispatches.bind_live(Arc::clone(&live));
    let api = Arc::new(Api {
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
    });
    (
        response.status,
        serde_json::from_str(&response.text_of()).unwrap_or(Value::Null),
    )
}

fn post_dispatch(fixture: &Fixture) -> Value {
    let (status, dispatch) = call(
        &fixture.api,
        "POST",
        "/dispatches",
        &json!({
            "bot": fixture.bot,
            "project": fixture.project,
            "instruction": "fix the failing test"
        })
        .to_string(),
    );
    assert_eq!(status, 201, "{dispatch}");
    dispatch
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
fn config_route_section_is_exposed_in_the_88_settings_style() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let server = QuotaServer::start();
    write_config(&state, server.url(), true, 0);
    let missing = tmp.path().join("no-such-omp");
    let daemon = Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.into_os_string())]);
    let client = daemon.client();
    write_key(&state, SECRET_KEY);

    let config = client.get("/config").unwrap();
    assert_eq!(config["config_version"], 1);
    let route = &config["route"];
    assert_eq!(route["enabled"], true);
    assert_eq!(route["mode"], "subscription");
    assert_eq!(route["backend"], "rules");
    assert_eq!(route["modes"], json!(["subscription", "priced"]));
    assert_eq!(route["backends"], json!(["rules", "jev"]));
    assert_eq!(route["reserve_pct"], 10.0);
    assert_eq!(route["spend_down_hours"], 24.0);
    assert_eq!(route["allow_overage"], false);
    let models = route["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["model"], "synthetic/strong-model");
    assert_eq!(models[0]["strength"], 10.0);
    assert_eq!(models[0]["burn"], 2.0);
    assert_eq!(models[0]["subscription_eligible"], true);
    assert_eq!(models[0]["context_tokens"], 512000);
    assert_eq!(models[1]["model"], "synthetic/cheap-model");
    assert_eq!(route["subscription"]["provider"], "synthetic");
    assert_eq!(route["subscription"]["quota_base_url"], server.url());
    assert_eq!(
        route["subscription"]["key_file"],
        state.join("model.key").to_str().unwrap()
    );
    assert_eq!(route["subscription"]["key"], "present");
    assert_eq!(route["subscription"]["refresh_secs"], 0);
    assert!(config["engine"].is_object(), "existing #88 keys stay");
    assert!(config["image"].is_object());

    fs::remove_file(state.join("model.key")).unwrap();
    let config = client.get("/config").unwrap();
    assert_eq!(config["route"]["subscription"]["key"], "missing");
    assert_eq!(server.request_count(), 0, "/config never calls the quota endpoint");
}

#[test]
fn route_flips_with_usage_and_disabled_is_a_noop() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    let fixture = fixture(&tmp, server.url(), true);

    server.set_response(200, &documented(20));
    let low = post_dispatch(&fixture);
    let low_route = low["route"].clone();
    assert_eq!(low_route["model"], "synthetic/strong-model");
    assert_eq!(low_route["backend"], "rules");
    assert!(low_route["degraded"].is_null());
    assert!(
        low_route["reason"]
            .as_str()
            .unwrap()
            .starts_with("prefer_subscription"),
        "{low_route}"
    );
    let low_id = low["id"].as_str().unwrap().to_string();
    let settled = wait_terminal(&fixture.api, &low_id);
    assert_eq!(settled["route"], low_route);
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[0].model.as_deref(),
        Some("synthetic/strong-model"),
        "the chosen model reaches the dispatcher"
    );
    let reopened = FsStore::open(&fixture.state).unwrap();
    let stored = reopened
        .dispatch(&monkey_domain::Id::parse(low_id.clone()).unwrap())
        .unwrap();
    assert_eq!(
        stored.route().and_then(|route| route.model()),
        Some("synthetic/strong-model")
    );
    assert_eq!(
        stored.route().map(|route| route.reason()),
        low_route["reason"].as_str()
    );

    server.set_response(200, &documented(95));
    let near = post_dispatch(&fixture);
    let near_route = near["route"].clone();
    assert_eq!(near_route["model"], "synthetic/cheap-model");
    assert_eq!(near_route["backend"], "rules");
    assert!(near_route["degraded"].is_null());
    assert!(
        near_route["reason"]
            .as_str()
            .unwrap()
            .starts_with("reserve_low_burn"),
        "{near_route}"
    );
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[1].model.as_deref(),
        Some("synthetic/cheap-model")
    );

    server.set_response(200, &documented(100));
    let exhausted = post_dispatch(&fixture);
    let exhausted_route = exhausted["route"].clone();
    assert!(exhausted_route["model"].is_null());
    assert_eq!(exhausted_route["backend"], "rules");
    assert_eq!(exhausted_route["degraded"], "quota_exhausted");
    assert!(
        exhausted_route["reason"]
            .as_str()
            .unwrap()
            .starts_with("quota_exhausted"),
        "{exhausted_route}"
    );
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[2].model,
        None,
        "degrading leaves the engine default"
    );

    // Disabled is a no-op: no quota call, no route record, no model override.
    write_config(&fixture.state, server.url(), false, 0);
    let before = server.request_count();
    let disabled = post_dispatch(&fixture);
    assert!(disabled["route"].is_null(), "{disabled}");
    assert_eq!(server.request_count(), before, "disabled routing calls no quota endpoint");
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[3].model,
        None,
        "disabled routing leaves the engine default"
    );

    println!("EVIDENCE low_usage route = {low_route}");
    println!("EVIDENCE near_quota route = {near_route}");
    println!("EVIDENCE exhausted route = {exhausted_route}");
    println!("EVIDENCE disabled route = {}", disabled["route"]);
}

#[test]
fn quota_failures_degrade_to_no_budget_without_failing_dispatch_or_leaking_key() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    let fixture = fixture(&tmp, server.url(), true);

    server.set_response(401, "{\"error\":\"bad key\"}");
    let refused = post_dispatch(&fixture);
    assert_eq!(refused["state"], "running");
    assert!(refused["route"]["model"].is_null());
    assert_eq!(refused["route"]["degraded"], "quota_unavailable");
    assert!(
        refused["route"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota endpoint refused the request"),
        "{}",
        refused["route"]
    );
    let refused_text = refused.to_string();
    assert!(!refused_text.contains(SECRET_KEY), "response leaked key");
    wait_terminal(&fixture.api, refused["id"].as_str().unwrap());

    server.set_response(200, "not json at all");
    let malformed = post_dispatch(&fixture);
    assert!(malformed["route"]["model"].is_null());
    assert_eq!(malformed["route"]["degraded"], "quota_unavailable");
    assert!(
        malformed["route"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota response was malformed"),
        "{}",
        malformed["route"]
    );
    wait_terminal(&fixture.api, malformed["id"].as_str().unwrap());

    // An insecure key is refused before any request is sent.
    fs::set_permissions(
        fixture.state.join("model.key"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let insecure = post_dispatch(&fixture);
    assert!(insecure["route"]["model"].is_null());
    assert_eq!(insecure["route"]["degraded"], "quota_unavailable");
    assert!(
        insecure["route"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota key unavailable (insecure)"),
        "{}",
        insecure["route"]
    );
    assert!(!insecure.to_string().contains(SECRET_KEY));
    wait_terminal(&fixture.api, insecure["id"].as_str().unwrap());
    write_key(&fixture.state, SECRET_KEY);

    // An unreachable endpoint degrades as well.
    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_url = format!("http://{}", dead.local_addr().unwrap());
    drop(dead);
    write_config(&fixture.state, &dead_url, true, 0);
    let unreachable = post_dispatch(&fixture);
    assert!(unreachable["route"]["model"].is_null());
    assert_eq!(unreachable["route"]["degraded"], "quota_unavailable");
    assert!(
        unreachable["route"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota endpoint unreachable"),
        "{}",
        unreachable["route"]
    );
    assert!(!unreachable.to_string().contains(SECRET_KEY));
    wait_terminal(&fixture.api, unreachable["id"].as_str().unwrap());
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap().len(),
        4,
        "every degraded dispatch still reached the engine"
    );
}

#[test]
fn quota_adapter_sends_bearer_auth_and_caches_for_the_ttl() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let server = QuotaServer::start();
    write_config(&state, server.url(), true, 60);
    write_key(&state, SECRET_KEY);
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let provider = SyntheticQuota::new(&state, clock.clone());

    server.set_response(200, &documented(25));
    let first = provider.read_quotas().unwrap();
    assert_eq!(
        first,
        Budget {
            usage_pct: Some(25.0),
            renews_at: Some(Timestamp::from_millis(4_070_908_800_000)),
            limit: Some(100.0),
            source: "synthetic".to_string(),
        }
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v2/quotas");
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer test-secret-key-not-real-12345")
    );
    assert!(!format!("{provider:?}").contains(SECRET_KEY));

    // Inside the TTL the reading is served from cache even if the server changed.
    server.set_response(200, &documented(80));
    clock.advance_ms(59_000);
    let cached = provider.read_quotas().unwrap();
    assert_eq!(cached.usage_pct, Some(25.0));
    assert_eq!(server.request_count(), 1, "cached inside the TTL");
    assert_eq!(provider.cached().unwrap().usage_pct, Some(25.0));

    // Past the TTL it refreshes.
    clock.advance_ms(2_000);
    let refreshed = provider.read_quotas().unwrap();
    assert_eq!(refreshed.usage_pct, Some(80.0));
    assert_eq!(server.request_count(), 2, "refreshed after the TTL");

    // A failure degrades to a typed error and never echoes the key.
    server.set_response(500, "{\"error\":\"upstream\"}");
    clock.advance_ms(61_000);
    let error = provider.read_quotas().unwrap_err();
    assert_eq!(error, BudgetError::Refused);
    assert!(!format!("{error} {error:?}").contains(SECRET_KEY));
}

#[test]
fn quota_adapter_maps_every_failure_without_leaking_the_key() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let server = QuotaServer::start();
    write_config(&state, server.url(), true, 0);
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let provider = SyntheticQuota::with_timeout(&state, clock, Duration::from_millis(120));

    // Missing key: no request is made.
    assert_eq!(
        provider.read_quotas(),
        Err(BudgetError::KeyUnavailable("missing"))
    );
    assert_eq!(server.request_count(), 0);

    write_key(&state, SECRET_KEY);
    server.set_response(200, "not json at all");
    assert_eq!(provider.read_quotas(), Err(BudgetError::Malformed));
    assert_eq!(server.request_count(), 1);

    server.set_response(401, "{}");
    assert_eq!(provider.read_quotas(), Err(BudgetError::Refused));

    server.set_response(200, "{}");
    server.set_delay_ms(500);
    let started = Instant::now();
    assert_eq!(provider.read_quotas(), Err(BudgetError::Unreachable));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "timeout bounded the read"
    );
    server.set_delay_ms(0);

    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_url = format!("http://{}", dead.local_addr().unwrap());
    drop(dead);
    write_config(&state, &dead_url, true, 0);
    assert_eq!(provider.read_quotas(), Err(BudgetError::Unreachable));
}

#[test]
fn parser_tolerates_newer_and_unknown_shapes() {
    let weekly = parse_budget(
        r#"{
            "data": {
                "planWeeklyLimit": 135,
                "percentRemaining": 80.5,
                "nextRegenAt": "2026-12-18T12:00:00Z",
                "nextRegenPercent": 2,
                "somethingNew": {"a": 1},
                "subscription": {"limit": 135, "requests": 130, "renewsAt": "2025-09-21T14:36:14.288Z"}
            }
        }"#,
        "synthetic",
    )
    .unwrap();
    assert_eq!(weekly.limit, Some(135.0));
    assert!((weekly.usage_pct.unwrap() - 19.5).abs() < 0.001);
    assert!(weekly.renews_at.is_some());

    let unknown = parse_budget(r#"{"totally": "different"}"#, "synthetic").unwrap();
    assert_eq!(unknown.usage_pct, None);
    assert_eq!(unknown.renews_at, None);
    assert_eq!(unknown.limit, None);

    assert_eq!(
        parse_budget("<html>oops</html>", "synthetic"),
        Err(BudgetError::Malformed)
    );
}
