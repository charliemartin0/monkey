//! The dispatch routes: filing one, reading one, steering and cancelling it,
//! and what home says about it. No engine: a fake dispatcher feeds the events a
//! real one would report.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey_app::ports::{
    DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError, Session,
    SessionRequest,
};
use monkey_app::{Clock, Live, use_cases};
use monkey_domain::DispatchResult;
use monkey_fs::FsStore;
use monkeyd::Dispatches;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use serde_json::{Value, json};
use tempfile::TempDir;

/// An engine nothing dispatches through: the routes under test only use the
/// dispatcher.
struct QuietEngine;

impl Engine for QuietEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Err(EngineError::Unconfigured("a dispatch asks no thread".to_string()))
    }
}

#[derive(Default)]
struct Script {
    steered: Mutex<Vec<String>>,
    cancelled: Mutex<Vec<String>>,
    parked: Mutex<usize>,
}

struct FakeDispatcher {
    sender: std::sync::mpsc::Sender<DispatchEvent>,
    receiver: Arc<Mutex<std::sync::mpsc::Receiver<DispatchEvent>>>,
    script: Arc<Script>,
}

impl FakeDispatcher {
    fn new(script: Arc<Script>) -> FakeDispatcher {
        let (sender, receiver) = std::sync::mpsc::channel();
        FakeDispatcher {
            sender,
            receiver: Arc::new(Mutex::new(receiver)),
            script,
        }
    }

    fn event(&self, event: DispatchEvent) {
        let _ = self.sender.send(event);
    }
}

impl Dispatcher for FakeDispatcher {
    fn start(&self, _request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        Ok(Arc::new(FakeRun {
            receiver: Arc::clone(&self.receiver),
            script: Arc::clone(&self.script),
        }))
    }
}

struct FakeRun {
    receiver: Arc<Mutex<std::sync::mpsc::Receiver<DispatchEvent>>>,
    script: Arc<Script>,
}

impl DispatchRun for FakeRun {
    fn session(&self) -> String {
        "5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22".to_string()
    }

    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError> {
        let receiver = self.receiver.lock().unwrap();
        match receiver.recv_timeout(wait.min(Duration::from_millis(20))) {
            Ok(event) => Ok(Some(event)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(None),
        }
    }

    fn steer(&self, text: &str) -> Result<(), EngineError> {
        self.script.steered.lock().unwrap().push(text.to_string());
        Ok(())
    }

    fn cancel(&self, reason: &str) -> Result<(), EngineError> {
        self.script.cancelled.lock().unwrap().push(reason.to_string());
        Ok(())
    }

    fn park(&self) {
        *self.script.parked.lock().unwrap() += 1;
    }
}

struct Fixture {
    api: Arc<Api>,
    project: String,
    bot: String,
    dispatcher: Arc<FakeDispatcher>,
    script: Arc<Script>,
}

fn fixture(tmp: &TempDir, with_engine: bool) -> Fixture {
    let store_root = tmp.path().join("state");
    let store = Arc::new(FsStore::open(&store_root).unwrap());
    let project = use_cases::create_project(&*store, &SystemClock, tmp.path().to_str().unwrap())
        .unwrap();
    let script = Arc::new(Script::default());
    let fake = Arc::new(FakeDispatcher::new(Arc::clone(&script)));
    let dispatcher: Option<Arc<dyn Dispatcher>> = if with_engine {
        Some(Arc::clone(&fake) as Arc<dyn Dispatcher>)
    } else {
        None
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatches = Arc::new(Dispatches::new(
        Arc::clone(&store),
        Arc::clone(&clock),
        dispatcher,
    ));
    let api = Arc::new(Api {
        store,
        engine: Arc::new(QuietEngine) as Arc<dyn Engine>,
        omp: None,
        binding: None,
        clock,
        live: Arc::new(Live::new()),
        dispatches,
        image: Arc::new(monkeyd::Images::new(store_root)),
    });
    Fixture {
        api,
        project: project.id().to_string(),
        bot: project.default_bot().to_string(),
        dispatcher: fake,
        script,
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

fn get(api: &Api, path: &str) -> (u16, Value) {
    call(api, "GET", path, "")
}

fn post(api: &Api, path: &str, body: Value) -> (u16, Value) {
    call(api, "POST", path, &body.to_string())
}

fn filed(api: &Api, fixture: &Fixture, instruction: &str) -> Value {
    let (status, dispatch) = post(
        api,
        "/dispatches",
        json!({
            "bot": fixture.bot,
            "project": fixture.project,
            "instruction": instruction,
        }),
    );
    assert_eq!(status, 201, "{dispatch}");
    dispatch
}

fn until_dispatch(api: &Api, id: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, value) = get(api, &format!("/dispatches/{id}"));
        assert_eq!(status, 200, "{value}");
        if done(&value) {
            return value;
        }
        assert!(Instant::now() < deadline, "the dispatch never said it: {value}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_dispatch_is_filed_settles_into_a_record_and_shows_up_on_home() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);

    let dispatch = filed(
        &fixture.api,
        &fixture,
        "list the repository's crates and report each one's public modules",
    );
    assert_eq!(dispatch["state"], json!("running"));
    assert_eq!(dispatch["bot"], json!(fixture.bot));
    assert_eq!(dispatch["project"], json!(fixture.project));
    assert_eq!(
        dispatch["session"],
        json!("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22")
    );
    assert!(dispatch["summary"].is_null(), "nothing has happened yet");
    let id = dispatch["id"].as_str().unwrap().to_string();

    fixture.dispatcher.event(DispatchEvent::Spawned {
        agent: "dispatch-1".to_string(),
        session_file: Some("/tmp/agents/dispatch-1.jsonl".to_string()),
    });
    fixture.dispatcher.event(DispatchEvent::Settled {
        result: DispatchResult::new(
            "Five crates, nine public modules.",
            vec!["README.md".to_string()],
            vec!["monkey-domain has no serde".to_string()],
            Vec::new(),
            Some("reports/crates.md".to_string()),
        )
        .unwrap(),
        branch: Some("omp/task/dispatch-1".to_string()),
        artifact: Some("/tmp/agents/dispatch-1.md".to_string()),
        cost: Some(0.0042),
    });

    let settled = until_dispatch(&fixture.api, &id, |dispatch| {
        dispatch["state"] == json!("settled")
    });
    assert_eq!(settled["agent"], json!("dispatch-1"));
    assert_eq!(settled["branch"], json!("omp/task/dispatch-1"));
    assert_eq!(settled["artifact"], json!("/tmp/agents/dispatch-1.md"));
    assert_eq!(settled["cost"], json!(0.0042));
    assert_eq!(settled["summary"], json!("Five crates, nine public modules."));
    assert_eq!(
        settled["result"]["changed"],
        json!(["README.md"]),
        "the typed result is an object, not prose"
    );
    assert_eq!(settled["result"]["findings"], json!(["monkey-domain has no serde"]));
    assert_eq!(settled["result"]["report"], json!("reports/crates.md"));

    // The list carries the same record.
    let (status, listed) = get(&fixture.api, "/dispatches");
    assert_eq!(status, 200);
    assert_eq!(listed["dispatches"][0]["id"], json!(id));

    // Home's changed band names it with its state and one line of what it did.
    let home = get(&fixture.api, "/home").1;
    let changed = &home["changed"]["dispatches"][0];
    assert_eq!(changed["id"], json!(id));
    assert_eq!(changed["state"], json!("settled"));
    assert_eq!(
        changed["summary"],
        json!("Five crates, nine public modules.")
    );
    assert_eq!(home["changed"]["bots"][0]["bot"], json!(fixture.bot));

    // And the bot's own read lists the work it took.
    let bot = get(&fixture.api, &format!("/bots/{}", fixture.bot)).1;
    assert_eq!(bot["dispatches"][0]["id"], json!(id));
}

#[test]
fn steering_and_cancelling_reach_the_run_and_a_cancel_is_a_state() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);

    let dispatch = filed(&fixture.api, &fixture, "write a very long report");
    let id = dispatch["id"].as_str().unwrap().to_string();

    let (status, steered) = post(
        &fixture.api,
        &format!("/dispatches/{id}/steer"),
        json!({ "text": "keep it under a page" }),
    );
    assert_eq!(status, 200, "{steered}");
    assert_eq!(
        fixture.script.steered.lock().unwrap().as_slice(),
        ["keep it under a page"]
    );

    let (status, cancelled) = post(
        &fixture.api,
        &format!("/dispatches/{id}/cancel"),
        json!({ "reason": "the person stopped it" }),
    );
    assert_eq!(status, 200, "{cancelled}");
    assert_eq!(cancelled["state"], json!("cancelled"));
    assert_eq!(cancelled["reason"], json!("the person stopped it"));
    assert_eq!(
        fixture.script.cancelled.lock().unwrap().as_slice(),
        ["the person stopped it"],
        "the engine's own work was stopped too"
    );

    // The record keeps the cancel, and a second one is refused: a cancelled
    // dispatch never moves again.
    let (status, kept) = get(&fixture.api, &format!("/dispatches/{id}"));
    assert_eq!(status, 200);
    assert_eq!(kept["state"], json!("cancelled"));
    let (status, _) = post(
        &fixture.api,
        &format!("/dispatches/{id}/cancel"),
        json!({}),
    );
    assert_eq!(status, 400, "a terminal dispatch does not move");

    let (status, missing) = get(&fixture.api, "/dispatches/01m9tmissing000000000001");
    assert_eq!(status, 404, "{missing}");
}

#[test]
fn a_cancel_is_not_overwritten_by_the_failure_it_causes() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let dispatch = filed(&fixture.api, &fixture, "write a very long report");
    let id = dispatch["id"].as_str().unwrap().to_string();

    let (status, cancelled) = post(
        &fixture.api,
        &format!("/dispatches/{id}/cancel"),
        json!({ "reason": "the person stopped it" }),
    );
    assert_eq!(status, 200, "{cancelled}");

    // A late spawn frame and then the aborted result the stop causes both
    // arrive after the cancel. Neither may become the record.
    fixture.dispatcher.event(DispatchEvent::Spawned {
        agent: "dispatch-1".to_string(),
        session_file: None,
    });
    fixture.dispatcher.event(DispatchEvent::Failed {
        reason: "Cancelled by caller".to_string(),
    });
    std::thread::sleep(Duration::from_millis(1200));
    let kept = get(&fixture.api, &format!("/dispatches/{id}")).1;
    assert_eq!(kept["state"], json!("cancelled"));
    assert_eq!(kept["reason"], json!("the person stopped it"));
}

#[test]
fn a_daemon_with_no_engine_refuses_to_file_work() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let (status, body) = post(
        &fixture.api,
        "/dispatches",
        json!({
            "bot": fixture.bot,
            "project": fixture.project,
            "instruction": "list the crates",
        }),
    );
    assert_eq!(status, 503, "{body}");
    assert!(get(&fixture.api, "/dispatches").1["dispatches"]
        .as_array()
        .unwrap()
        .is_empty());
}
