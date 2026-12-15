//! The dispatch routes: filing one, reading one, steering and cancelling it,
//! and what home says about it. No engine: a fake dispatcher feeds the events a
//! real one would report.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey_app::ports::{
    DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError, Session,
    SessionRequest,
};
use monkey_app::{Clock, Live, ProjectStore, use_cases};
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

struct GatedDispatcher {
    inner: Arc<FakeDispatcher>,
    entered: std::sync::mpsc::Sender<()>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Dispatcher for GatedDispatcher {
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
        self.inner.start(request)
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

#[cfg(unix)]
#[test]
fn root_turn_host_call_files_and_projects_dispatch_results() {
    use monkeyd::engine::{Binding, Started, VersionStatus};
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let store = Arc::clone(&fixture.api.store);
    let root = store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .unwrap();
    let thread = store
        .threads()
        .unwrap()
        .into_iter()
        .find(|t| t.bot == *root.id())
        .unwrap()
        .thread;
    let engine_dir = tmp.path().join("engine");
    std::fs::create_dir_all(&engine_dir).unwrap();
    std::fs::write(engine_dir.join("models.yml"), "apiKey: TEST_KEY\n").unwrap();
    let key = tmp.path().join("key");
    std::fs::write(&key, "local-test").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let executable = tmp.path().join("omp-double");
    std::fs::write(&executable, include_str!("fixtures/host-tool-engine.py")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let omp = Arc::new(
        monkey_omp::OmpEngine::start(monkey_omp::EngineConfig {
            bin: executable,
            model: "local/test".into(),
            agent_dir: engine_dir,
            key_file: key,
            work_dir: tmp.path().to_path_buf(),
            request_timeout: Duration::from_secs(5),
            ready_timeout: Duration::from_secs(5),
            ..Default::default()
        })
        .unwrap(),
    );
    let binding = Arc::new(Binding::new(
        Started {
            engine: Arc::clone(&omp) as Arc<dyn Engine>,
            omp: Some(omp),
            dispatcher: Some(Arc::clone(&fixture.dispatcher) as Arc<dyn Dispatcher>),
        },
        VersionStatus::Ok,
    ));
    binding.set_dispatches(&fixture.api.dispatches);
    let api = Api {
        store,
        engine: binding.clone(),
        omp: None,
        binding: Some(binding),
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches: Arc::clone(&fixture.api.dispatches),
        image: Arc::new(monkeyd::Images::new(tmp.path())),
    };
    let path = format!("/bots/{}/threads/{}", root.id(), thread);
    let send = |instruction: &str| {
        let args =
            json!({"bot": fixture.bot, "project": fixture.project, "instruction": instruction});
        let (status, result) = post(
            &api,
            &format!("{path}/messages"),
            json!({"text": args.to_string()}),
        );
        assert_eq!(status, 201, "{result}");
        let transcript = get(&api, &path).1;
        assert!(transcript["entries"].as_array().unwrap().iter().any(|entry|
            entry["parts"].as_array().unwrap().iter().any(|part|
                part["name"] == "monkey.dispatch" && part["output"].as_array().is_some_and(|output| output.iter().any(|line| line.as_str().is_some_and(|line| line.contains("\"id\"")))))), "{transcript}");
        transcript["dispatches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["assignment"] == instruction)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let failed_id = send("first work");
    fixture.dispatcher.event(DispatchEvent::Failed {
        reason: "local failure".into(),
    });
    until_dispatch(&api, &failed_id, |d| d["state"] == "failed");
    let failed = get(&api, &path).1;
    assert_eq!(
        failed["dispatches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == failed_id)
            .unwrap()["reason"],
        "local failure"
    );

    let id = send("second work");
    until_dispatch(&api, &id, |d| d["state"] == "running");
    let started = get(&api, &path).1;
    assert_eq!(
        started["dispatches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == id)
            .unwrap()["state"],
        "running"
    );
    let live = get(&api, &format!("{path}/live")).1;
    assert!(live["dispatches"].as_array().unwrap().iter().any(|d| d["id"] == id && d["state"] == "running"));
    fixture.dispatcher.event(DispatchEvent::Settled {
        result: DispatchResult::new("done", vec![], vec!["finding".into()], vec!["Which option?".into()], None).unwrap(),
        branch: None,
        artifact: None,
        cost: None,
    });
    until_dispatch(&api, &id, |d| d["state"] == "settled");
    let transcript = get(&api, &path).1;
    let delivered = transcript["dispatches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == id)
        .unwrap();
    assert_eq!(delivered["result"]["findings"], json!(["finding"]));
    assert_eq!(delivered["thread"], thread.as_str());
    let live = get(&api, &format!("{path}/live")).1;
    assert!(live["dispatches"].as_array().unwrap().iter().any(|d| d["id"] == id && d["result"]["summary"] == "done"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let asks = use_cases::open_asks(&*api.store).unwrap();
        if asks.iter().any(|ask| ask.bot.as_str() == fixture.bot && ask.ask.title() == "Which option?") {
            break;
        }
        assert!(Instant::now() < deadline, "dispatch question did not become an ask");
        std::thread::sleep(Duration::from_millis(5));
    }
    let other_dir = tmp.path().join("other-project");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other = use_cases::create_project(&*api.store, &SystemClock, other_dir.to_str().unwrap()).unwrap();
    let args = json!({"bot": fixture.bot, "project": other.id().as_str(), "instruction": "not allowed"});
    let (status, result) = post(&api, &format!("{path}/messages"), json!({"text": args.to_string()}));
    assert_eq!(status, 201, "{result}");
    let transcript = get(&api, &path).1;
    assert_eq!(transcript["dispatches"].as_array().unwrap().len(), 2);
    assert!(transcript["entries"].as_array().unwrap().iter().any(|entry|
        entry["parts"].as_array().unwrap().iter().any(|part|
            part["name"] == "monkey.dispatch" && part["output"].as_array().is_some_and(|lines|
                lines.iter().any(|line| line.as_str().is_some_and(|line| line.contains("may not act")))))));
}

#[cfg(unix)]
#[test]
fn root_turn_proposals_are_decided_through_their_asks() {
    use monkey_domain::{Bot, BotKind, Entry, Id, Role, Timestamp};
    use monkeyd::engine::{Binding, Started, VersionStatus};
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let store = Arc::clone(&fixture.api.store);
    let root = store
        .bots()
        .unwrap()
        .into_iter()
        .find(|b| b.is_root())
        .unwrap();
    let thread = store
        .threads()
        .unwrap()
        .into_iter()
        .find(|t| t.bot == *root.id())
        .unwrap()
        .thread;
    for (id, text) in [
        ("evidence1", "Prepare the weekly release"),
        ("evidence2", "Prepare the monthly release"),
    ] {
        let entry = Entry::new(
            Id::parse(id).unwrap(),
            Timestamp::from_millis(1),
            Role::Person,
            text,
        )
        .unwrap();
        store.append_entry(root.id(), &thread, &entry).unwrap();
    }
    let engine_dir = tmp.path().join("engine");
    std::fs::create_dir_all(&engine_dir).unwrap();
    std::fs::write(engine_dir.join("models.yml"), "apiKey: TEST_KEY\n").unwrap();
    let key = tmp.path().join("key");
    std::fs::write(&key, "local-test").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let executable = tmp.path().join("omp-double");
    std::fs::write(&executable, include_str!("fixtures/host-tool-engine.py")).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let omp = Arc::new(
        monkey_omp::OmpEngine::start(monkey_omp::EngineConfig {
            bin: executable,
            model: "local/test".into(),
            agent_dir: engine_dir,
            key_file: key,
            work_dir: tmp.path().to_path_buf(),
            request_timeout: Duration::from_secs(5),
            ready_timeout: Duration::from_secs(5),
            ..Default::default()
        })
        .unwrap(),
    );
    let binding = Arc::new(Binding::new(
        Started {
            engine: Arc::clone(&omp) as Arc<dyn Engine>,
            omp: Some(omp),
            dispatcher: Some(Arc::clone(&fixture.dispatcher) as Arc<dyn Dispatcher>),
        },
        VersionStatus::Ok,
    ));
    binding.set_dispatches(&fixture.api.dispatches);
    let api = Api {
        store: Arc::clone(&store),
        engine: binding.clone(),
        omp: None,
        binding: Some(binding),
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches: Arc::clone(&fixture.api.dispatches),
        image: Arc::new(monkeyd::Images::new(tmp.path())),
    };
    let path = format!("/bots/{}/threads/{}", root.id(), thread);
    let count = store.bots().unwrap().len();
    let file = |name: &str| {
        let input = json!({"__tool":"monkey.propose_bot", "pattern":"release", "name":name,
            "charter":"Prepare releases.", "evidence":["weekly release", "monthly release"]});
        let (status, turn) = post(
            &api,
            &format!("{path}/messages"),
            json!({"text":input.to_string()}),
        );
        assert_eq!(status, 201, "{turn}");
        let (_, transcript) = get(&api, &path);
        let ask = transcript["asks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["proposal"]["name"] == name)
            .unwrap()
            .clone();
        assert!(ask["detail"].as_str().unwrap().contains("weekly release"));
        assert_eq!(ask["proposal"]["evidence"].as_array().unwrap().len(), 2);
        assert_eq!(store.bots().unwrap().len(), count);
        ask
    };
    let first = file("Release helper");
    let second = file("Declined helper");
    let third = file("Recovered helper");
    let decline_url = format!("/asks/{}/answer", second["id"].as_str().unwrap());
    let (status, declined) = post(&api, &decline_url, json!({"decline":true}));
    assert_eq!(status, 200, "{declined}");
    assert_eq!(declined["resolution"], "declined");
    assert_eq!(declined["proposal"]["state"], "dismissed");
    assert_eq!(store.bots().unwrap().len(), count);

    let accept_url = format!("/asks/{}/answer", first["id"].as_str().unwrap());
    for _ in 0..2 {
        let (status, accepted) = post(&api, &accept_url, json!({"answer":"Accept"}));
        assert_eq!(status, 200, "{accepted}");
        assert_eq!(accepted["resolution"], "answered");
        assert_eq!(accepted["proposal"]["state"], "accepted");
        assert_eq!(store.bots().unwrap().len(), count + 1);
    }
    let proposal_id = Id::parse(third["proposal"]["id"].as_str().unwrap()).unwrap();
    let bot = Bot::start(
        proposal_id,
        "Recovered helper",
        BotKind::Specialist,
        "Prepare releases.",
    )
    .unwrap();
    store.save_bot(&bot).unwrap();
    let recover_url = format!("/asks/{}/answer", third["id"].as_str().unwrap());
    let (status, recovered) = post(&api, &recover_url, json!({"answer":"Accept"}));
    assert_eq!(status, 200, "{recovered}");
    assert_eq!(store.bots().unwrap().len(), count + 2);
    let (_, transcript) = get(&api, &path);
    assert!(
        transcript["asks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == first["id"] && a["proposal"]["state"] == "accepted")
    );
    let reopened = FsStore::open(tmp.path().join("state")).unwrap();
    assert_eq!(
        reopened
            .proposals(root.id())
            .unwrap()
            .iter()
            .filter(|p| p.state().as_str() == "accepted")
            .count(),
        2
    );
}

#[test]
fn cancelling_queued_work_during_engine_start_keeps_it_cancelled() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = fixture.api.store.bots().unwrap().into_iter().find(|b| b.is_root()).unwrap();
    let thread = fixture.api.store.threads().unwrap().into_iter().find(|t| t.bot == *root.id()).unwrap().thread;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let dispatcher = Arc::new(GatedDispatcher { inner: fixture.dispatcher.clone(), entered: entered_tx, release: Mutex::new(release_rx) });
    let service = Arc::new(Dispatches::new(fixture.api.store.clone(), Arc::new(SystemClock), Some(dispatcher)));
    let filed = service
        .start_promptly(
            &fixture.bot,
            &fixture.project,
            "queued work",
            thread.as_str(),
            None,
        )
        .unwrap();
    assert_eq!(filed.state().as_str(), "queued");
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(service.running(), 1);
    service.cancel(filed.id().as_str(), "stop").unwrap();
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while *fixture.script.parked.lock().unwrap() == 0 {
        assert!(Instant::now() < deadline, "late engine was not parked");
        std::thread::sleep(Duration::from_millis(5));
    }
    while service.running() != 0 {
        assert!(Instant::now() < deadline, "dispatch driver did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fixture.api.store.dispatch(filed.id()).unwrap().state().as_str(), "cancelled");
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
