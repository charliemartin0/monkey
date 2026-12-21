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
    DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError, EngineEvent,
    Session, SessionRequest,
};
use monkey_app::{
    Budget, BudgetError, Clock, EngineKind, EngineStatus, ProjectStore, QuotaProvider, use_cases,
};
use monkey_domain::{DispatchResult, Timestamp};
use monkey_fs::FsStore;
use monkeyd::Dispatches;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use monkeyd::engine::{EngineRegistry, Probe};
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

fn fixture(tmp: &TempDir, quota_url: &str, enabled: bool) -> Fixture {
    let state = tmp.path().join("state");
    write_config(&state, quota_url, enabled, 0);
    fixture_at(tmp, state)
}

fn priced_fixture(tmp: &TempDir, quota_url: &str) -> Fixture {
    let state = tmp.path().join("state");
    write_priced_config(&state, quota_url);
    fixture_at(tmp, state)
}

fn fixture_at(tmp: &TempDir, state: PathBuf) -> Fixture {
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
    assert_eq!(route["abilities"]["snapshot_version"], "aa-coding-agents-2026-12-18");
    assert_eq!(
        route["abilities"]["source"],
        "https://artificialanalysis.ai/agents/coding-agents"
    );
    assert_eq!(
        route["abilities"]["index_version"],
        "Artificial Analysis Coding Agent Index v2.1"
    );
    assert!(
        route["abilities"]["fetched_at"]
            .as_str()
            .unwrap()
            .starts_with("2026-12-18")
    );
    assert_eq!(
        route["prices"]["snapshot_version"],
        "synthetic-prices-2026-12-18"
    );
    assert_eq!(route["prices"]["source"], "https://synthetic.new/pricing/models");
    assert!(
        route["prices"]["fetched_at"]
            .as_str()
            .unwrap()
            .starts_with("2026-12-18")
    );
    assert_eq!(route["ability_floor"], Value::Null);
    assert_eq!(route["price_overrides"].as_array().unwrap().len(), 0);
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
    assert_eq!(models[0]["ability"], Value::Null);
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
    assert_eq!(low_route["abilities_version"], "aa-coding-agents-2026-12-18");
    assert_eq!(low_route["prices_version"], "synthetic-prices-2026-12-18");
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
    assert_eq!(
        stored.route().and_then(|route| route.abilities_version()),
        Some("aa-coding-agents-2026-12-18")
    );
    assert_eq!(
        stored.route().and_then(|route| route.prices_version()),
        Some("synthetic-prices-2026-12-18")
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
            fetched_at: Some(Timestamp::from_millis(1_700_000_000_000)),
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

fn write_config_with_models(state: &Path, quota_base_url: &str, enabled: bool, models: &str) {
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

{models}

[route.subscription]
provider = "synthetic"
quota_base_url = "{quota_base_url}"
key_file = "model.key"
refresh_secs = 0
"#
    );
    fs::write(state.join("config.toml"), text).unwrap();
}

const STRONG_MODEL: &str = r#"[[route.models]]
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
context_tokens = 512000"#;

const ONLY_CHEAP_MODEL: &str = r#"[[route.models]]
model = "synthetic/cheap-model"
strength = 1.0
burn = 0.5
subscription_eligible = true
context_tokens = 512000"#;

fn write_priced_config(state: &Path, quota_url: &str) {
    fs::create_dir_all(state).unwrap();
    let text = format!(
        r#"[model]
base_url = "http://127.0.0.1:9/v1"
model = "mock-model"

[engine]
kind = "claude-code"
model = "synthetic/default-model"

[route]
enabled = true
mode = "priced"
backend = "rules"
reserve_pct = 10.0
spend_down_hours = 24.0
allow_overage = false
ability_floor = 0.38

[[route.models]]
model = "synthetic/hf:zai-org/GLM-5.3-Flash"
strength = 5.0
burn = 1.0
subscription_eligible = true
context_tokens = 512000

[[route.models]]
model = "anthropic/claude-sonnet-5.5"
strength = 8.0
burn = 2.0
subscription_eligible = false
context_tokens = 200000
ability = 0.56

[[route.models]]
model = "other/model"
strength = 4.0
burn = 1.0
subscription_eligible = false
context_tokens = 200000
ability = 0.50

[[route.models]]
model = "cheap/below-floor"
strength = 1.0
burn = 0.1
subscription_eligible = false
context_tokens = 200000
ability = 0.20

[[route.models]]
model = "missing/price"
strength = 9.0
burn = 2.0
subscription_eligible = false
context_tokens = 200000
ability = 0.90

[[route.models]]
model = "missing/ability"
strength = 5.0
burn = 1.0
subscription_eligible = false
context_tokens = 200000

[[route.price_overrides]]
model = "hf:zai-org/GLM-5.3-Flash"
engine_kind = "*"
input_usd_per_mtok = 0.9
cached_input_usd_per_mtok = 0.1
output_usd_per_mtok = 2.0
context_tokens = 512000
currency = "USD"
billing_route = "usage"

[[route.price_overrides]]
model = "anthropic/claude-sonnet-5.5"
engine_kind = "*"
input_usd_per_mtok = 4.0
cached_input_usd_per_mtok = 0.4
output_usd_per_mtok = 8.0
context_tokens = 200000
currency = "USD"
billing_route = "usage"

[[route.price_overrides]]
model = "anthropic/claude-sonnet-5.5"
engine_kind = "claude-code"
input_usd_per_mtok = 0.5
cached_input_usd_per_mtok = 0.05
output_usd_per_mtok = 1.0
context_tokens = 200000
currency = "USD"
billing_route = "usage"

[[route.price_overrides]]
model = "other/model"
engine_kind = "*"
input_usd_per_mtok = 1.0
cached_input_usd_per_mtok = 0.1
output_usd_per_mtok = 2.0
context_tokens = 200000
currency = "USD"
billing_route = "usage"

[[route.price_overrides]]
model = "cheap/below-floor"
engine_kind = "*"
input_usd_per_mtok = 0.01
cached_input_usd_per_mtok = 0.001
output_usd_per_mtok = 0.01
context_tokens = 200000
currency = "USD"
billing_route = "usage"

[[route.price_overrides]]
model = "missing/ability"
engine_kind = "*"
input_usd_per_mtok = 0.01
cached_input_usd_per_mtok = 0.001
output_usd_per_mtok = 0.01
context_tokens = 200000
currency = "USD"
billing_route = "usage"

[route.subscription]
provider = "synthetic"
quota_base_url = "{quota_url}"
key_file = "model.key"
refresh_secs = 0
"#
    );
    fs::write(state.join("config.toml"), text).unwrap();
}

struct ReplySession {
    events: Mutex<Vec<EngineEvent>>,
}

impl Session for ReplySession {
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        let mut events = self.events.lock().unwrap();
        events.push(EngineEvent::Text {
            id: "reply-1".to_string(),
            text: "routed answer".to_string(),
        });
        events.push(EngineEvent::Settled);
        Ok(())
    }

    fn next(&self, _wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        Ok(self.events.lock().unwrap().pop())
    }

    fn answer(&self, _ask: &monkey_domain::Id, _value: &str) -> Result<(), EngineError> {
        Ok(())
    }

    fn decline(&self, _ask: &monkey_domain::Id) -> Result<(), EngineError> {
        Ok(())
    }

    fn cost(&self) -> Result<Option<monkey_app::Cost>, EngineError> {
        Ok(None)
    }

    fn state(&self) -> Result<monkey_app::EngineState, EngineError> {
        Ok(monkey_app::EngineState {
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
        })
    }

    fn park(&self) {}
}

struct CapturingEngine {
    models: Mutex<Vec<Option<String>>>,
    engines: Mutex<Vec<Option<EngineKind>>>,
}

impl Engine for CapturingEngine {
    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        self.models
            .lock()
            .unwrap()
            .push(request.model.map(str::to_string));
        self.engines.lock().unwrap().push(request.engine);
        Ok(Arc::new(ReplySession {
            events: Mutex::new(Vec::new()),
        }))
    }
}

struct TurnFixture {
    api: Arc<Api>,
    state: PathBuf,
    bot: String,
    thread: String,
    engine: Arc<CapturingEngine>,
}

fn turn_fixture(tmp: &TempDir, quota_url: &str, enabled: bool) -> TurnFixture {
    let state = tmp.path().join("state");
    write_config(&state, quota_url, enabled, 0);
    write_key(&state, SECRET_KEY);
    let store = Arc::new(FsStore::open(&state).unwrap());
    let folder = tmp.path().join("work");
    fs::create_dir_all(&folder).unwrap();
    let project =
        use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatches = Arc::new(Dispatches::new(Arc::clone(&store), Arc::clone(&clock), None));
    let live = Arc::new(monkey_app::Live::new());
    dispatches.bind_live(Arc::clone(&live));
    let engine = Arc::new(CapturingEngine {
        models: Mutex::new(Vec::new()),
        engines: Mutex::new(Vec::new()),
    });
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store,
        engine: Arc::clone(&engine) as Arc<dyn Engine>,
        omp: None,
        binding: None,
        clock,
        live,
        dispatches,
        image: Arc::new(monkeyd::Images::new(state.clone())),
        github: Arc::new(monkeyd::github::GhCli::new()),
    });
    let bot = project.default_bot().to_string();
    let (status, thread) = call(
        &api,
        "POST",
        &format!("/bots/{bot}/threads"),
        &json!({"project": project.id().as_str()}).to_string(),
    );
    assert_eq!(status, 201, "{thread}");
    TurnFixture {
        api,
        state,
        bot,
        thread: thread["id"].as_str().unwrap().to_string(),
        engine,
    }
}

fn post_message(fixture: &TurnFixture, text: &str) -> Value {
    let (status, turn) = call(
        &fixture.api,
        "POST",
        &format!("/bots/{}/threads/{}/messages", fixture.bot, fixture.thread),
        &json!({"text": text}).to_string(),
    );
    assert_eq!(status, 201, "{turn}");
    turn
}

#[test]
fn route_preview_explains_rules_decision_candidates_and_budget() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    let fixture = fixture(&tmp, server.url(), true);
    server.set_response(200, &documented(20));

    let preview = {
        let (status, value) = call(
            &fixture.api,
            "POST",
            "/route/preview",
            &json!({
                "work": "dispatch",
                "instruction": "Fix the failing pagination test",
                "context_tokens": 18000,
                "engine_kind": "omp"
            })
            .to_string(),
        );
        assert_eq!(status, 200, "{value}");
        value
    };
    assert_eq!(preview["enabled"], true);
    assert_eq!(preview["work"], "dispatch");
    assert_eq!(preview["engine_kind"], "omp");
    assert_eq!(preview["target"], "model");
    assert_eq!(preview["model"], "synthetic/strong-model");
    assert_eq!(preview["backend"], "rules");
    assert!(preview["degraded"].is_null());
    assert!(
        preview["reason"]
            .as_str()
            .unwrap()
            .starts_with("prefer_subscription"),
        "{preview}"
    );
    let candidates = preview["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["model"], "synthetic/strong-model");
    assert_eq!(candidates[0]["eligible"], true);
    assert_eq!(candidates[0]["chosen"], true);
    assert_eq!(candidates[0]["strength"], 10.0);
    assert_eq!(candidates[0]["burn"], 2.0);
    assert!(
        candidates[0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note == "chosen: prefer_subscription")
    );
    assert_eq!(candidates[1]["model"], "synthetic/cheap-model");
    assert_eq!(candidates[1]["eligible"], true);
    assert_eq!(candidates[1]["chosen"], false);
    assert!(
        candidates[1]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note == "eligible")
    );
    assert_eq!(preview["budget"]["usage_pct"], 20.0);
    assert_eq!(preview["budget"]["limit"], 100.0);
    assert_eq!(preview["budget"]["source"], "synthetic");
    assert_eq!(
        preview["budget"]["renews_at"],
        "2099-01-01T00:00:00.000Z"
    );
    assert!(preview["budget"]["fetched_at"].is_string());
    assert!(preview["budget_error"].is_null());
    assert_eq!(server.request_count(), 1, "preview reads the fake quota server");
    assert_eq!(
        server.requests()[0].headers.get("authorization").map(String::as_str),
        Some("Bearer test-secret-key-not-real-12345")
    );
    println!("EVIDENCE preview = {preview}");

    // A context hint over every candidate's limit explains the ineligibility.
    let too_large = {
        let (status, value) = call(
            &fixture.api,
            "POST",
            "/route/preview",
            &json!({
                "work": "conversation_turn",
                "instruction": "summarise the whole repo",
                "context_tokens": 600000
            })
            .to_string(),
        );
        assert_eq!(status, 200, "{value}");
        value
    };
    assert_eq!(too_large["target"], "engine_default");
    assert!(too_large["model"].is_null());
    assert_eq!(too_large["degraded"], "no_eligible_candidate");
    assert!(
        too_large["candidates"][0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with("context_too_large:"))
    );

    // Exhausted quota degrades to the engine default and says why.
    server.set_response(200, &documented(100));
    let exhausted = {
        let (status, value) = call(
            &fixture.api,
            "POST",
            "/route/preview",
            &json!({"work": "dispatch", "instruction": "fix tests"}).to_string(),
        );
        assert_eq!(status, 200, "{value}");
        value
    };
    assert_eq!(exhausted["target"], "engine_default");
    assert_eq!(exhausted["degraded"], "quota_exhausted");
    assert!(
        exhausted["candidates"][0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note == "not_chosen: quota_exhausted")
    );

    // A refused quota read is a typed budget error and never leaks the key.
    server.set_response(401, "{\"error\":\"bad key\"}");
    let refused = {
        let (status, value) = call(
            &fixture.api,
            "POST",
            "/route/preview",
            &json!({"work": "dispatch", "instruction": "fix tests"}).to_string(),
        );
        assert_eq!(status, 200, "{value}");
        value
    };
    assert!(refused["budget"].is_null());
    assert_eq!(refused["budget_error"]["code"], "refused");
    assert_eq!(refused["degraded"], "quota_unavailable");
    assert!(!refused.to_string().contains(SECRET_KEY));
}

#[test]
fn quota_view_reports_budget_and_typed_error_states_without_leaking_auth() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let server = QuotaServer::start();
    write_config(&state, server.url(), true, 0);
    let missing = tmp.path().join("no-such-omp");
    let daemon = Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.into_os_string())]);
    let client = daemon.client();
    write_key(&state, SECRET_KEY);

    let config = client.get("/config").unwrap();
    assert!(config["route"].is_object());
    assert!(config["route"]["quota"].is_null());
    assert!(config["quota"].is_null());
    assert_eq!(server.request_count(), 0, "/config never calls the quota endpoint");

    server.set_response(200, &documented(25));
    let view = client.get("/config/route").unwrap();
    assert_eq!(view["config_version"], 1);
    assert_eq!(view["route"]["enabled"], true);
    assert_eq!(view["quota"]["state"], "ok");
    assert!(view["quota"]["reason"].is_null());
    assert_eq!(view["quota"]["budget"]["usage_pct"], 25.0);
    assert_eq!(view["quota"]["budget"]["limit"], 100.0);
    assert_eq!(view["quota"]["budget"]["source"], "synthetic");
    assert_eq!(
        view["quota"]["budget"]["renews_at"],
        "2099-01-01T00:00:00.000Z"
    );
    assert!(view["quota"]["budget"]["fetched_at"].is_string());
    assert_eq!(server.request_count(), 1);

    server.set_response(401, "{\"error\":\"bad key\"}");
    let refused = client.get("/config/route").unwrap();
    assert_eq!(refused["quota"]["state"], "refused");
    assert!(refused["quota"]["budget"].is_null());
    assert!(
        refused["quota"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota endpoint refused")
    );
    assert!(!refused.to_string().contains(SECRET_KEY));

    server.set_response(200, "not json");
    let malformed = client.get("/config/route").unwrap();
    assert_eq!(malformed["quota"]["state"], "malformed");
    assert!(malformed["quota"]["budget"].is_null());

    server.set_response(200, &documented(25));
    fs::remove_file(state.join("model.key")).unwrap();
    let before = server.request_count();
    let missing_key = client.get("/config/route").unwrap();
    assert_eq!(missing_key["quota"]["state"], "key_unavailable");
    assert!(
        missing_key["quota"]["reason"]
            .as_str()
            .unwrap()
            .contains("missing")
    );
    assert_eq!(server.request_count(), before, "a missing key makes no request");
    write_key(&state, SECRET_KEY);

    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_url = format!("http://{}", dead.local_addr().unwrap());
    drop(dead);
    write_config(&state, &dead_url, true, 0);
    let unreachable = client.get("/config/route").unwrap();
    assert_eq!(unreachable["quota"]["state"], "unreachable");
    assert!(unreachable["quota"]["budget"].is_null());
    assert!(
        unreachable["quota"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota endpoint unreachable")
    );
    assert!(!unreachable.to_string().contains(SECRET_KEY));

    let log = daemon.log();
    assert!(!log.contains(SECRET_KEY), "daemon log leaked the key");
    daemon.stop();
}

fn post_raw(state: &Path, path: &str, body: &Value) -> (u16, Value) {
    let socket = monkeyd::client::socket_for(state);
    let (status, text) =
        monkeyd::http::request(&socket, "POST", path, Some(&body.to_string())).unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[test]
fn config_route_settings_validates_persists_and_names_each_refusal() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let server = QuotaServer::start();
    write_config(&state, server.url(), false, 0);
    let missing = tmp.path().join("no-such-omp");
    let daemon = Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.into_os_string())]);
    let client = daemon.client();
    write_key(&state, SECRET_KEY);

    let (status, accepted) = post_raw(
        &state,
        "/config/route/settings",
        &json!({
            "enabled": true,
            "mode": "subscription",
            "backend": "rules",
            "reserve_pct": 15.5,
            "spend_down_hours": 12,
            "allow_overage": true
        }),
    );
    assert_eq!(status, 200, "{accepted}");
    assert_eq!(accepted["route"]["enabled"], true);
    assert_eq!(accepted["route"]["reserve_pct"], 15.5);
    assert_eq!(accepted["route"]["spend_down_hours"], 12.0);
    assert_eq!(accepted["route"]["allow_overage"], true);
    let persisted = client.get("/config").unwrap();
    assert_eq!(persisted["route"]["enabled"], true);
    assert_eq!(persisted["route"]["reserve_pct"], 15.5);
    assert_eq!(persisted["route"]["spend_down_hours"], 12.0);
    assert_eq!(persisted["route"]["allow_overage"], true);
    assert_eq!(persisted["route"]["models"].as_array().unwrap().len(), 2);
    assert_eq!(persisted["route"]["subscription"]["provider"], "synthetic");
    assert_eq!(persisted["route"]["subscription"]["quota_base_url"], server.url());
    assert!(persisted["engine"].is_object(), "engine section survived");

    let (status, models_set) = post_raw(
        &state,
        "/config/route/settings",
        &json!({
            "models": [
                {
                    "model": "synthetic/only-model",
                    "strength": 5.0,
                    "burn": 1.0,
                    "subscription_eligible": true,
                    "context_tokens": 128000
                }
            ]
        }),
    );
    assert_eq!(status, 200, "{models_set}");
    assert_eq!(models_set["route"]["models"].as_array().unwrap().len(), 1);
    assert_eq!(models_set["route"]["models"][0]["model"], "synthetic/only-model");
    assert_eq!(models_set["route"]["models"][0]["context_tokens"], 128000);

    let (status, cleared) = post_raw(
        &state,
        "/config/route/settings",
        &json!({
            "enabled": null,
            "mode": null,
            "backend": null,
            "reserve_pct": null,
            "spend_down_hours": null,
            "allow_overage": null,
            "models": null
        }),
    );
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["route"]["enabled"], false);
    assert_eq!(cleared["route"]["mode"], "subscription");
    assert_eq!(cleared["route"]["backend"], "rules");
    assert_eq!(cleared["route"]["reserve_pct"], 10.0);
    assert_eq!(cleared["route"]["spend_down_hours"], 24.0);
    assert_eq!(cleared["route"]["allow_overage"], false);
    assert_eq!(cleared["route"]["models"].as_array().unwrap().len(), 0);
    assert_eq!(cleared["route"]["subscription"]["provider"], "synthetic");

    let refusals = [
        (json!({"mode": "turbo"}), "mode", "unknown_mode"),
        (json!({"mode": 7}), "mode", "unknown_mode"),
        (json!({"backend": "nope"}), "backend", "unknown_backend"),
        (json!({"reserve_pct": 101}), "reserve_pct", "invalid_reserve_pct"),
        (json!({"reserve_pct": -1}), "reserve_pct", "invalid_reserve_pct"),
        (json!({"reserve_pct": "ten"}), "reserve_pct", "invalid_reserve_pct"),
        (
            json!({"spend_down_hours": -1}),
            "spend_down_hours",
            "invalid_spend_down_hours",
        ),
        (
            json!({"spend_down_hours": 9000}),
            "spend_down_hours",
            "invalid_spend_down_hours",
        ),
        (
            json!({"models": [{"model": "", "strength": 1, "burn": 1}]}),
            "models",
            "invalid_model_entry",
        ),
        (
            json!({"models": [{"model": "x", "strength": 1}]}),
            "models",
            "invalid_model_entry",
        ),
        (
            json!({"models": [{"model": "x", "strength": 1, "burn": -1}]}),
            "models",
            "invalid_model_entry",
        ),
        (
            json!({"models": [{"model": "x", "strength": 1, "burn": 1, "extra": 2}]}),
            "models",
            "invalid_model_entry",
        ),
        (json!({"models": "not-a-list"}), "models", "invalid_model_entry"),
        (json!({"mode": "priced"}), "models", "priced_without_models"),
        (json!({"unknown_field": 1}), "body", "invalid_fields"),
    ];
    for (body, field, reason) in &refusals {
        let (status, value) = post_raw(&state, "/config/route/settings", body);
        assert_eq!(status, 400, "{body} -> {value}");
        assert_eq!(value["section"], "route", "{body} -> {value}");
        assert_eq!(value["field"], *field, "{body} -> {value}");
        assert_eq!(value["reason"], *reason, "{body} -> {value}");
    }
    let unchanged = client.get("/config").unwrap();
    assert_eq!(unchanged["route"]["enabled"], false);
    assert_eq!(unchanged["route"]["backend"], "rules");
    assert_eq!(unchanged["route"]["models"].as_array().unwrap().len(), 0);

    // A manually edited backend=jev is selectable now: enabling succeeds and
    // a preview without [route.jev] degrades with jev_not_configured.
    let config_path = state.join("config.toml");
    let mut text = fs::read_to_string(&config_path).unwrap();
    if text.contains("backend = \"rules\"") {
        text = text.replace("backend = \"rules\"", "backend = \"jev\"");
    } else {
        text = text.replace(
            "[route.subscription]",
            "[route]\nbackend = \"jev\"\n\n[route.subscription]",
        );
    }
    assert!(text.contains("backend = \"jev\""), "{text}");
    fs::write(&config_path, text).unwrap();
    let (status, still_disabled) = post_raw(&state, "/config/route/settings", &json!({}));
    assert_eq!(status, 200, "{still_disabled}");
    assert_eq!(still_disabled["route"]["backend"], "jev");
    let (status, enabled) = post_raw(
        &state,
        "/config/route/settings",
        &json!({
            "enabled": true,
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
            ]
        }),
    );
    assert_eq!(status, 200, "{enabled}");
    assert_eq!(enabled["route"]["enabled"], true);
    assert_eq!(enabled["route"]["backend"], "jev");
    assert_eq!(enabled["route"]["jev"]["configured"], false);
    server.set_response(200, &documented(20));
    let (status, preview) = post_raw(
        &state,
        "/route/preview",
        &json!({"work": "dispatch", "instruction": "fix the test", "context_tokens": 12000}),
    );
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["backend"], "rules", "{preview}");
    assert_eq!(preview["degraded"], "no_eligible_candidate", "{preview}");
    assert_eq!(preview["jev"]["called"], false, "{preview}");
    assert_eq!(preview["rules"]["backend"], "rules", "{preview}");
    daemon.stop();
}

#[test]
fn thread_turns_route_with_stickiness_and_reroute_when_previous_ineligible() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    let fixture = turn_fixture(&tmp, server.url(), true);
    server.set_response(200, &documented(20));

    let first = post_message(&fixture, "hello there");
    let first_answer = &first["entries"][1];
    assert_eq!(first["entries"][0]["route"], Value::Null);
    assert_eq!(first_answer["route"]["model"], "synthetic/strong-model");
    assert_eq!(first_answer["route"]["backend"], "rules");
    assert!(first_answer["route"]["degraded"].is_null());
    assert!(
        first_answer["route"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("prefer_subscription"),
        "{first_answer}"
    );
    assert_eq!(
        fixture.engine.models.lock().unwrap()[0].as_deref(),
        Some("synthetic/strong-model"),
        "the routed model reaches the session open"
    );

    // Usage near the reserve would flip a fresh decision to the cheap model,
    // but the reopened session sticks to its eligible previous model.
    server.set_response(200, &documented(95));
    let sticky = post_message(&fixture, "follow up");
    let sticky_answer = &sticky["entries"][1];
    assert_eq!(sticky_answer["route"]["model"], "synthetic/strong-model");
    assert!(
        sticky_answer["route"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("sticky_kept:"),
        "{sticky_answer}"
    );
    assert_eq!(
        fixture.engine.models.lock().unwrap()[1].as_deref(),
        Some("synthetic/strong-model")
    );

    // Removing the previous model from the candidates reroutes with a reason.
    write_config_with_models(&fixture.state, server.url(), true, ONLY_CHEAP_MODEL);
    server.set_response(200, &documented(20));
    let rerouted = post_message(&fixture, "another turn");
    let rerouted_answer = &rerouted["entries"][1];
    assert_eq!(rerouted_answer["route"]["model"], "synthetic/cheap-model");
    assert!(rerouted_answer["route"]["degraded"].is_null());
    assert!(
        rerouted_answer["route"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("reroute_previous_ineligible:"),
        "{rerouted_answer}"
    );
    assert!(
        rerouted_answer["route"]["reason"]
            .as_str()
            .unwrap()
            .contains("synthetic/strong-model"),
        "{rerouted_answer}"
    );
    assert_eq!(
        fixture.engine.models.lock().unwrap()[2].as_deref(),
        Some("synthetic/cheap-model")
    );

    // Exhausted quota degrades to the engine default with the reason recorded.
    server.set_response(200, &documented(100));
    let exhausted = post_message(&fixture, "one more");
    let exhausted_answer = &exhausted["entries"][1];
    assert!(exhausted_answer["route"]["model"].is_null());
    assert_eq!(exhausted_answer["route"]["degraded"], "quota_exhausted");
    assert_eq!(fixture.engine.models.lock().unwrap()[3], None);

    // Disabled routing is a no-op: no quota call, no record, no model override.
    write_config_with_models(&fixture.state, server.url(), false, STRONG_MODEL);
    let before = server.request_count();
    let disabled = post_message(&fixture, "disabled turn");
    let disabled_answer = &disabled["entries"][1];
    assert!(disabled_answer["route"].is_null(), "{disabled_answer}");
    assert_eq!(server.request_count(), before);
    assert_eq!(fixture.engine.models.lock().unwrap()[4], None);

    // The per-turn route records survive a store reload and thread reads.
    let (status, thread) = call(
        &fixture.api,
        "GET",
        &format!("/bots/{}/threads/{}", fixture.bot, fixture.thread),
        "",
    );
    assert_eq!(status, 200, "{thread}");
    let entries = thread["entries"].as_array().unwrap();
    let routed_entries: Vec<&Value> = entries
        .iter()
        .filter(|entry| !entry["route"].is_null())
        .collect();
    assert_eq!(routed_entries.len(), 4, "{thread}");
    assert_eq!(routed_entries[0]["route"]["model"], "synthetic/strong-model");
    assert_eq!(routed_entries[2]["route"]["model"], "synthetic/cheap-model");
    let reopened = FsStore::open(&fixture.state).unwrap();
    let stored = reopened
        .thread(
            &monkey_domain::Id::parse(fixture.bot.clone()).unwrap(),
            &monkey_domain::Id::parse(fixture.thread.clone()).unwrap(),
        )
        .unwrap();
    let first_route = stored
        .entries()
        .iter()
        .find_map(|entry| entry.route())
        .unwrap();
    assert_eq!(first_route.model(), Some("synthetic/strong-model"));
    assert_eq!(first_route.backend().as_str(), "rules");
    println!("EVIDENCE first turn route = {}", first_answer["route"]);
    println!("EVIDENCE sticky route = {}", sticky_answer["route"]);
    println!("EVIDENCE reroute route = {}", rerouted_answer["route"]);
}

#[test]
fn priced_preview_shows_cost_columns_harness_rows_overrides_and_exclusions() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    let fixture = priced_fixture(&tmp, server.url());
    let before = server.request_count();

    let preview = {
        let (status, value) = call(
            &fixture.api,
            "POST",
            "/route/preview",
            &json!({
                "work": "dispatch",
                "instruction": "Fix the failing pagination test",
                "context_tokens": 18000,
                "engine_kind": "claude-code"
            })
            .to_string(),
        );
        assert_eq!(status, 200, "{value}");
        value
    };
    assert_eq!(preview["enabled"], true);
    assert_eq!(preview["engine_kind"], "claude-code");
    assert_eq!(preview["target"], "model");
    assert_eq!(preview["model"], "anthropic/claude-sonnet-5.5");
    assert!(preview["degraded"].is_null());
    assert!(
        preview["reason"]
            .as_str()
            .unwrap()
            .starts_with("priced_lowest_cost:"),
        "{preview}"
    );
    assert_eq!(preview["abilities_version"], "aa-coding-agents-2026-12-18");
    assert_eq!(preview["prices_version"], "synthetic-prices-2026-12-18");
    assert!(preview["budget"].is_null());
    assert!(preview["budget_error"].is_null());
    assert_eq!(
        server.request_count(),
        before,
        "priced preview ignores quota and makes no HTTP request"
    );
    let candidates = preview["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 6);

    let glm = &candidates[0];
    assert_eq!(glm["model"], "synthetic/hf:zai-org/GLM-5.3-Flash");
    assert_eq!(glm["eligible"], true);
    assert_eq!(glm["chosen"], false);
    assert!((glm["ability"].as_f64().unwrap() - 0.389472928206799).abs() < 1e-12);
    assert_eq!(glm["ability_source"], "snapshot:claude-code");
    assert_eq!(glm["price_source"], "override:base");
    assert_eq!(glm["input_usd_per_mtok"], 0.9);
    assert_eq!(glm["cached_input_usd_per_mtok"], 0.1);
    assert_eq!(glm["output_usd_per_mtok"], 2.0);
    let glm_expected = 18000.0 * 0.9 / 1_000_000.0 + 8192.0 * 2.0 / 1_000_000.0;
    assert!((glm["expected_cost_usd"].as_f64().unwrap() - glm_expected).abs() < 1e-12);

    let anthropic = &candidates[1];
    assert_eq!(anthropic["model"], "anthropic/claude-sonnet-5.5");
    assert_eq!(anthropic["eligible"], true);
    assert_eq!(anthropic["chosen"], true);
    assert_eq!(anthropic["ability"], 0.56);
    assert_eq!(anthropic["ability_source"], "override");
    assert_eq!(anthropic["price_source"], "override:claude-code");
    assert_eq!(anthropic["input_usd_per_mtok"], 0.5);
    assert_eq!(anthropic["cached_input_usd_per_mtok"], 0.05);
    assert_eq!(anthropic["output_usd_per_mtok"], 1.0);
    let expected = 18000.0 * 0.5 / 1_000_000.0 + 8192.0 * 1.0 / 1_000_000.0;
    assert!(
        (anthropic["expected_cost_usd"].as_f64().unwrap() - expected).abs() < 1e-12,
        "{anthropic}"
    );
    assert!(
        anthropic["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note == &Value::String("chosen: priced_lowest_cost".to_string()))
    );

    let other = &candidates[2];
    assert_eq!(other["model"], "other/model");
    assert_eq!(other["eligible"], true);
    assert_eq!(other["chosen"], false);
    assert_eq!(other["price_source"], "override:base");
    let other_expected = 18000.0 * 1.0 / 1_000_000.0 + 8192.0 * 2.0 / 1_000_000.0;
    assert!((other["expected_cost_usd"].as_f64().unwrap() - other_expected).abs() < 1e-12);

    let below = &candidates[3];
    assert_eq!(below["eligible"], false);
    assert!(
        below["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with("ability_below_floor:"))
    );
    let no_price = &candidates[4];
    assert_eq!(no_price["eligible"], false);
    assert_eq!(no_price["ability"], 0.9);
    assert_eq!(no_price["price_source"], Value::Null);
    assert_eq!(no_price["expected_cost_usd"], Value::Null);
    assert_eq!(no_price["input_usd_per_mtok"], Value::Null);
    assert!(
        no_price["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with("price_unknown:"))
    );
    let no_ability = &candidates[5];
    assert_eq!(no_ability["eligible"], false);
    assert_eq!(no_ability["ability"], Value::Null);
    assert_eq!(no_ability["ability_source"], "unknown");
    assert_eq!(no_ability["input_usd_per_mtok"], 0.01);
    assert!(no_ability["expected_cost_usd"].is_number());
    assert!(
        no_ability["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with("ability_unknown:"))
    );
    println!("EVIDENCE priced preview = {preview}");

    let on_omp = {
        let (status, value) = call(
            &fixture.api,
            "POST",
            "/route/preview",
            &json!({
                "work": "dispatch",
                "instruction": "Fix the failing pagination test",
                "context_tokens": 18000,
                "engine_kind": "omp"
            })
            .to_string(),
        );
        assert_eq!(status, 200, "{value}");
        value
    };
    assert_eq!(on_omp["model"], "other/model");
    assert_eq!(on_omp["candidates"][1]["price_source"], "override:base");
    assert_eq!(on_omp["candidates"][1]["input_usd_per_mtok"], 4.0);
    assert_eq!(on_omp["candidates"][0]["eligible"], false);
    assert!(
        on_omp["candidates"][0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with("ability_unknown:"))
    );
    assert_eq!(server.request_count(), before);
}

#[test]
fn priced_dispatch_records_route_snapshot_versions_and_never_reads_quota() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    let fixture = priced_fixture(&tmp, server.url());
    let before = server.request_count();

    let dispatch = post_dispatch(&fixture);
    let route = dispatch["route"].clone();
    assert_eq!(route["model"], "anthropic/claude-sonnet-5.5");
    assert_eq!(route["backend"], "rules");
    assert_eq!(route["abilities_version"], "aa-coding-agents-2026-12-18");
    assert_eq!(route["prices_version"], "synthetic-prices-2026-12-18");
    assert!(
        route["reason"]
            .as_str()
            .unwrap()
            .starts_with("priced_lowest_cost:"),
        "{route}"
    );
    let id = dispatch["id"].as_str().unwrap().to_string();
    let settled = wait_terminal(&fixture.api, &id);
    assert_eq!(settled["route"], route);
    assert_eq!(
        fixture.dispatcher.captured.lock().unwrap()[0].model.as_deref(),
        Some("anthropic/claude-sonnet-5.5")
    );
    assert_eq!(
        server.request_count(),
        before,
        "priced dispatch ignores quota and makes no HTTP request"
    );
    let reopened = FsStore::open(&fixture.state).unwrap();
    let stored = reopened
        .dispatch(&monkey_domain::Id::parse(id).unwrap())
        .unwrap();
    let stored_route = stored.route().expect("route persisted on dispatch");
    assert_eq!(stored_route.model(), Some("anthropic/claude-sonnet-5.5"));
    assert_eq!(
        stored_route.abilities_version(),
        Some("aa-coding-agents-2026-12-18")
    );
    assert_eq!(
        stored_route.prices_version(),
        Some("synthetic-prices-2026-12-18")
    );
    println!("EVIDENCE priced dispatch route = {route}");
}

#[test]
fn config_route_settings_saves_priced_overrides_and_ability_floor() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let server = QuotaServer::start();
    write_config(&state, server.url(), false, 0);
    let missing = tmp.path().join("no-such-omp");
    let daemon = Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.into_os_string())]);
    let client = daemon.client();
    write_key(&state, SECRET_KEY);

    let (status, saved) = post_raw(
        &state,
        "/config/route/settings",
        &json!({
            "enabled": true,
            "mode": "priced",
            "models": [
                {
                    "model": "anthropic/claude-sonnet-5.5",
                    "strength": 8.0,
                    "burn": 2.0,
                    "subscription_eligible": false,
                    "context_tokens": 200000,
                    "ability": 0.56
                }
            ],
            "ability_floor": 0.38,
            "price_overrides": [
                {
                    "model": "anthropic/claude-sonnet-5.5",
                    "engine_kind": "claude-code",
                    "input_usd_per_mtok": 0.5,
                    "cached_input_usd_per_mtok": 0.05,
                    "output_usd_per_mtok": 1.0,
                    "context_tokens": 200000,
                    "currency": "USD",
                    "billing_route": "usage"
                }
            ]
        }),
    );
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["route"]["mode"], "priced");
    assert_eq!(saved["route"]["ability_floor"], 0.38);
    assert_eq!(saved["route"]["models"][0]["ability"], 0.56);
    assert_eq!(saved["route"]["price_overrides"][0]["model"], "anthropic/claude-sonnet-5.5");
    assert_eq!(saved["route"]["price_overrides"][0]["engine_kind"], "claude-code");
    assert_eq!(saved["route"]["price_overrides"][0]["input_usd_per_mtok"], 0.5);
    let persisted = client.get("/config").unwrap();
    assert_eq!(persisted["route"]["mode"], "priced");
    assert_eq!(persisted["route"]["ability_floor"], 0.38);
    assert_eq!(persisted["route"]["models"][0]["ability"], 0.56);
    assert_eq!(
        persisted["route"]["price_overrides"][0]["output_usd_per_mtok"],
        1.0
    );
    assert_eq!(
        persisted["route"]["abilities"]["snapshot_version"],
        "aa-coding-agents-2026-12-18"
    );
    assert_eq!(
        persisted["route"]["prices"]["snapshot_version"],
        "synthetic-prices-2026-12-18"
    );

    let refusals = [
        (json!({"ability_floor": 1.5}), "ability_floor", "invalid_ability_floor"),
        (json!({"ability_floor": -0.1}), "ability_floor", "invalid_ability_floor"),
        (
            json!({"price_overrides": [{"model": "x", "input_usd_per_mtok": 1, "cached_input_usd_per_mtok": 0.1}]}),
            "price_overrides",
            "invalid_price_entry",
        ),
        (
            json!({"price_overrides": [{"model": "x", "engine_kind": "pi", "input_usd_per_mtok": 1, "cached_input_usd_per_mtok": 0.1, "output_usd_per_mtok": 2}]}),
            "price_overrides",
            "invalid_price_entry",
        ),
        (
            json!({"price_overrides": [{"model": "x", "engine_kind": "omp", "input_usd_per_mtok": 1, "cached_input_usd_per_mtok": 0.1, "output_usd_per_mtok": 2, "billing_route": "weird"}]}),
            "price_overrides",
            "invalid_price_entry",
        ),
        (
            json!({"models": [{"model": "x", "strength": 1, "burn": 1, "ability": 2}]}),
            "models",
            "invalid_model_entry",
        ),
    ];
    for (body, field, reason) in &refusals {
        let (status, value) = post_raw(&state, "/config/route/settings", body);
        assert_eq!(status, 400, "{body} -> {value}");
        assert_eq!(value["section"], "route", "{body} -> {value}");
        assert_eq!(value["field"], *field, "{body} -> {value}");
        assert_eq!(value["reason"], *reason, "{body} -> {value}");
    }

    let (status, cleared) = post_raw(
        &state,
        "/config/route/settings",
        &json!({"ability_floor": null, "price_overrides": null}),
    );
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["route"]["ability_floor"], Value::Null);
    assert_eq!(cleared["route"]["price_overrides"].as_array().unwrap().len(), 0);
    assert_eq!(cleared["route"]["mode"], "priced");
    daemon.stop();
}

const CROSS_KIND_MODELS: &str = r#"[[route.models]]
model = "synthetic/cheap-model"
strength = 1.0
burn = 0.5
subscription_eligible = true
context_tokens = 512000

[[route.models]]
engine_kind = "claude-code"
model = "claude/strong-model"
strength = 10.0
burn = 1.0
subscription_eligible = true
context_tokens = 512000"#;

const SWAP_KIND_MODELS: &str = r#"[[route.models]]
model = "synthetic/strong-model"
strength = 20.0
burn = 0.5
subscription_eligible = true
context_tokens = 512000

[[route.models]]
engine_kind = "claude-code"
model = "claude/weaker-model"
strength = 5.0
burn = 1.0
subscription_eligible = true
context_tokens = 512000"#;

fn fake_registry(state: &Path, claude: EngineStatus, codex: EngineStatus) -> Arc<EngineRegistry> {
    let statuses = [
        (EngineKind::Omp, EngineStatus::Ok),
        (EngineKind::ClaudeCode, claude),
        (EngineKind::Codex, codex),
        (EngineKind::GrokBuild, EngineStatus::Ok),
    ];
    Arc::new(EngineRegistry::with_probe(
        state,
        Duration::ZERO,
        move |kind| {
            let status = statuses
                .iter()
                .find(|(probed, _)| *probed == kind)
                .map(|(_, status)| *status)
                .unwrap_or(EngineStatus::Unchecked);
            Probe {
                status,
                version: None,
                detail: None,
            }
        },
    ))
}

#[test]
fn dispatch_routes_to_an_eligible_cross_kind_engine_and_model() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    server.set_response(200, &documented(20));
    let state = tmp.path().join("state");
    write_config_with_models(&state, server.url(), true, CROSS_KIND_MODELS);
    let fixture = fixture_at(&tmp, state);
    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::Ok, EngineStatus::Ok));

    let filed = post_dispatch(&fixture);
    let done = wait_terminal(&fixture.api, filed["id"].as_str().unwrap());
    assert_eq!(done["route"]["engine"], "claude-code", "{done}");
    assert_eq!(done["route"]["model"], "claude/strong-model", "{done}");
    assert!(
        done["route"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("prefer_subscription"),
        "{done}"
    );
    let captured = fixture.dispatcher.captured.lock().unwrap();
    assert_eq!(captured[0].engine.as_deref(), Some("claude-code"));
    assert_eq!(captured[0].model.as_deref(), Some("claude/strong-model"));
}

#[test]
fn dispatch_never_chooses_a_missing_logged_out_or_modelless_kind() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    server.set_response(200, &documented(20));
    let state = tmp.path().join("state");
    write_config_with_models(&state, server.url(), true, CROSS_KIND_MODELS);
    let fixture = fixture_at(&tmp, state);

    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::MissingBinary, EngineStatus::Ok));
    let filed = post_dispatch(&fixture);
    let done = wait_terminal(&fixture.api, filed["id"].as_str().unwrap());
    assert_eq!(done["route"]["engine"], "omp", "{done}");
    assert_eq!(done["route"]["model"], "synthetic/cheap-model", "{done}");

    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::LoggedOut, EngineStatus::Ok));
    let filed = post_dispatch(&fixture);
    let done = wait_terminal(&fixture.api, filed["id"].as_str().unwrap());
    assert_eq!(done["route"]["engine"], "omp", "{done}");
    assert_eq!(done["route"]["model"], "synthetic/cheap-model", "{done}");

    // No claude-code models configured: the kind is not a candidate even when
    // its probe is ok.
    write_config_with_models(&fixture.state, server.url(), true, ONLY_CHEAP_MODEL);
    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::Ok, EngineStatus::Ok));
    let filed = post_dispatch(&fixture);
    let done = wait_terminal(&fixture.api, filed["id"].as_str().unwrap());
    assert_eq!(done["route"]["engine"], "omp", "{done}");
    assert_eq!(done["route"]["model"], "synthetic/cheap-model", "{done}");

    // No candidate clears the bar: LeaveToEngineDefault records no kind or model.
    write_config_with_models(&fixture.state, server.url(), true, CROSS_KIND_MODELS);
    server.set_response(200, &documented(100));
    let filed = post_dispatch(&fixture);
    let done = wait_terminal(&fixture.api, filed["id"].as_str().unwrap());
    assert_eq!(done["route"]["engine"], Value::Null, "{done}");
    assert_eq!(done["route"]["model"], Value::Null, "{done}");
    assert_eq!(done["route"]["degraded"], "quota_exhausted", "{done}");
}

#[test]
fn new_session_routes_kind_and_an_existing_thread_never_switches_kind() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    server.set_response(200, &documented(20));
    let fixture = turn_fixture(&tmp, server.url(), true);
    write_config_with_models(&fixture.state, server.url(), true, CROSS_KIND_MODELS);
    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::Ok, EngineStatus::Ok));

    let first = post_message(&fixture, "hello there");
    let answer = &first["entries"][1];
    assert_eq!(answer["route"]["engine"], "claude-code", "{first}");
    assert_eq!(answer["route"]["model"], "claude/strong-model", "{first}");
    assert_eq!(
        fixture.engine.engines.lock().unwrap()[0],
        Some(EngineKind::ClaudeCode),
        "a new session opens on the routed engine kind"
    );
    assert_eq!(
        fixture.engine.models.lock().unwrap()[0].as_deref(),
        Some("claude/strong-model")
    );

    // A fresh preview would now pick the stronger omp model, but the existing
    // thread stays on claude-code because its session lives there.
    write_config_with_models(&fixture.state, server.url(), true, SWAP_KIND_MODELS);
    let (status, preview) = call(
        &fixture.api,
        "POST",
        "/route/preview",
        &json!({"work": "dispatch", "instruction": "fix tests"}).to_string(),
    );
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["engine"], "omp", "{preview}");
    assert_eq!(preview["model"], "synthetic/strong-model", "{preview}");

    let second = post_message(&fixture, "follow up");
    let answer = &second["entries"][1];
    assert_eq!(answer["route"]["engine"], "claude-code", "{second}");
    assert_eq!(answer["route"]["model"], "claude/weaker-model", "{second}");
    assert_eq!(
        fixture.engine.engines.lock().unwrap()[1],
        Some(EngineKind::ClaudeCode),
        "an existing thread keeps its engine kind"
    );

    // Even when no claude-code candidate remains, the session keeps its kind
    // and leaves only the model to the engine default.
    write_config_with_models(&fixture.state, server.url(), true, STRONG_MODEL);
    let third = post_message(&fixture, "one more");
    let answer = &third["entries"][1];
    assert_eq!(answer["route"]["engine"], Value::Null, "{third}");
    assert_eq!(answer["route"]["model"], Value::Null, "{third}");
    assert_eq!(answer["route"]["degraded"], "no_eligible_candidate", "{third}");
    assert_eq!(
        fixture.engine.engines.lock().unwrap()[2],
        Some(EngineKind::ClaudeCode),
        "the existing thread's session stays on its kind"
    );
    assert_eq!(fixture.engine.models.lock().unwrap()[2], None);
}

#[test]
fn route_preview_shows_kind_candidates_with_statuses_and_choice() {
    let tmp = TempDir::new().unwrap();
    let server = QuotaServer::start();
    server.set_response(200, &documented(20));
    let state = tmp.path().join("state");
    write_config_with_models(&state, server.url(), true, CROSS_KIND_MODELS);
    let fixture = fixture_at(&tmp, state);

    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::LoggedOut, EngineStatus::Ok));
    let (status, value) = call(
        &fixture.api,
        "POST",
        "/route/preview",
        &json!({
            "work": "dispatch",
            "instruction": "Fix the failing test",
            "context_tokens": 18000
        })
        .to_string(),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["engine"], "omp", "{value}");
    assert_eq!(value["model"], "synthetic/cheap-model", "{value}");
    let kinds = value["kind_candidates"].as_array().unwrap();
    assert_eq!(kinds.len(), 4);
    let claude = kinds.iter().find(|kind| kind["kind"] == "claude-code").unwrap();
    assert_eq!(claude["status"], "logged_out");
    assert_eq!(claude["eligible"], false);
    assert_eq!(claude["models"], 1);
    assert!(
        claude["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with("engine_unavailable: logged_out"))
    );
    let omp = kinds.iter().find(|kind| kind["kind"] == "omp").unwrap();
    assert_eq!(omp["status"], "ok");
    assert_eq!(omp["configured_default"], true);
    assert_eq!(omp["eligible"], true);
    assert!(
        value["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|candidate| candidate["engine_kind"].is_string())
    );

    fixture
        .api
        .dispatches
        .bind_engines(fake_registry(&fixture.state, EngineStatus::Ok, EngineStatus::Ok));
    let (status, value) = call(
        &fixture.api,
        "POST",
        "/route/preview",
        &json!({
            "work": "dispatch",
            "instruction": "Fix the failing test",
            "context_tokens": 18000
        })
        .to_string(),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["engine"], "claude-code", "{value}");
    assert_eq!(value["model"], "claude/strong-model", "{value}");
    let claude = value["kind_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|kind| kind["kind"] == "claude-code")
        .unwrap();
    assert_eq!(claude["status"], "ok");
    assert_eq!(claude["eligible"], true);
    let chosen: Vec<&Value> = value["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["chosen"] == true)
        .collect();
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0]["engine_kind"], "claude-code");

    // Work that needs host tools skips the CLI kind by its declared capabilities.
    let (status, needs) = call(
        &fixture.api,
        "POST",
        "/route/preview",
        &json!({
            "work": "dispatch",
            "instruction": "Fix the failing test",
            "context_tokens": 18000,
            "needs": ["host_tools"]
        })
        .to_string(),
    );
    assert_eq!(status, 200, "{needs}");
    assert_eq!(needs["engine"], "omp", "{needs}");
    assert_eq!(needs["model"], "synthetic/cheap-model", "{needs}");
    assert_eq!(needs["needs"]["host_tools"], true);
    let claude = needs["kind_candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|kind| kind["kind"] == "claude-code")
        .unwrap();
    assert_eq!(claude["eligible"], false, "{needs}");
    assert!(
        claude["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("host_tools")),
        "{needs}"
    );
    println!("EVIDENCE kind preview = {value}");
    println!("EVIDENCE needs preview = {needs}");
}

