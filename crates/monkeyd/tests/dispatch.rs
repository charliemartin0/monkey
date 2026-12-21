//! The dispatch routes: filing one, reading one, steering and cancelling it,
//! and what home says about it. No engine: a fake dispatcher feeds the events a
//! real one would report.

use std::fs;
use std::path::Path;
use std::process::Command;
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
    evidence_dir: Mutex<Option<String>>,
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
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        *self.script.evidence_dir.lock().unwrap() = request.evidence_dir.map(str::to_string);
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
    fn progress(&self) -> monkey_app::DispatchProgress {
        monkey_app::DispatchProgress {
            text: "working".to_string(),
            tools: vec![monkey_app::DispatchTool { call: "call-1".into(), name: "read".into() }],
        }
    }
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
        image: Arc::new(monkeyd::Images::new(store_root)),
        github: Arc::new(monkeyd::github::GhCli::new()),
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
        authorization: None,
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

#[test]
fn running_progress_is_visible_and_cancelled_progress_is_not() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let dispatch = filed(&fixture.api, &fixture, "inspect");
    let id = dispatch["id"].as_str().unwrap();
    let (_, live) = get(&fixture.api, &format!("/dispatches/{id}"));
    assert_eq!(live["progress"]["text"], "working");
    assert_eq!(live["progress"]["tools"][0]["name"], "read");
    assert!(live["result"].is_null());
    let (_, cancelled) = post(&fixture.api, &format!("/dispatches/{id}/cancel"), json!({"reason":"stop"}));
    assert!(cancelled["progress"].is_null());
    let (_, after) = get(&fixture.api, &format!("/dispatches/{id}"));
    assert!(after["progress"].is_null());
    assert!(after["result"].is_null());
}

#[test]
fn dispatch_progress_is_in_handing_thread_live_and_home() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = fixture.api.store.bots().unwrap().into_iter().find(|bot| bot.is_root()).unwrap();
    let thread = fixture.api.store.threads().unwrap().into_iter().find(|named| named.bot == *root.id()).unwrap().thread;
    let (_, dispatch) = post(&fixture.api, "/dispatches", json!({
        "bot": fixture.bot, "project": fixture.project, "instruction": "inspect", "thread": thread.as_str()
    }));
    let id = dispatch["id"].as_str().unwrap();
    let base = format!("/bots/{}/threads/{}", root.id(), thread);
    for path in [base.clone(), format!("{base}/live")] {
        let (_, value) = get(&fixture.api, &path);
        let row = value["dispatches"].as_array().unwrap().iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(row["progress"]["text"], "working");
        assert_eq!(row["progress"]["tools"][0]["name"], "read");
    }
    let (_, home) = get(&fixture.api, "/home");
    let row = home["changed"]["dispatches"].as_array().unwrap().iter().find(|row| row["id"] == id).unwrap();
    assert_eq!(row["progress"]["text"], "working");
    post(&fixture.api, &format!("/dispatches/{id}/cancel"), json!({"reason":"stop"}));
}

#[test]
fn an_mcp_dispatch_without_a_handing_thread_mirrors_its_question_to_the_root_thread_once() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = fixture
        .api
        .store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .unwrap();
    let root_thread = fixture
        .api
        .store
        .threads()
        .unwrap()
        .into_iter()
        .find(|named| named.bot == *root.id())
        .unwrap()
        .thread;
    let dispatch = filed(&fixture.api, &fixture, "inspect and ask");
    assert!(dispatch["thread"].is_null(), "{dispatch}");
    let id = dispatch["id"].as_str().unwrap().to_string();
    fixture.dispatcher.event(DispatchEvent::Settled {
        result: DispatchResult::new(
            "finished",
            vec![],
            vec![],
            vec!["Which branch do pull requests target?".into()],
            None,
        )
        .unwrap(),
        branch: None,
        artifact: None,
        cost: None,
    });
    until_dispatch(&fixture.api, &id, |d| d["state"] == "settled");
    until_dispatch_idle(&fixture.api);

    let root_bot = monkey_domain::Id::parse(root.id().as_str()).unwrap();
    let root_id = monkey_domain::Id::parse(root_thread.as_str()).unwrap();
    let work = monkey_domain::Id::parse(&id).unwrap();
    let parent = fixture.api.store.thread(&root_bot, &root_id).unwrap();
    let reports: Vec<_> = parent
        .entries()
        .iter()
        .filter(|entry| entry.work() == Some(&work))
        .collect();
    assert_eq!(reports.len(), 1, "one mirrored parent report");
    assert_eq!(reports[0].role(), monkey_domain::Role::Routine);
    assert_eq!(reports[0].work_state(), Some("settled"));
    assert!(reports[0].dispatch_result().is_some());
    let questions = use_cases::pending_child_questions(&*fixture.api.store).unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].parent_bot, root_bot);
    assert_eq!(questions[0].parent_thread, root_id);
    assert_eq!(questions[0].origin_bot, monkey_domain::Id::parse(&fixture.bot).unwrap());
    assert_eq!(questions[0].dispatch.as_ref(), Some(&work));

    use_cases::reconcile_dispatch_journals(&*fixture.api.store, &SystemClock).unwrap();
    use_cases::reconcile_dispatch_journals(&*fixture.api.store, &SystemClock).unwrap();
    let parent = fixture.api.store.thread(&root_bot, &root_id).unwrap();
    assert_eq!(
        parent
            .entries()
            .iter()
            .filter(|entry| entry.work() == Some(&work))
            .count(),
        1
    );
    assert_eq!(
        use_cases::pending_child_questions(&*fixture.api.store).unwrap().len(),
        1,
        "reconciliation never duplicates the report or its question"
    );

    let quiet = filed(&fixture.api, &fixture, "inspect only");
    let quiet_id = quiet["id"].as_str().unwrap().to_string();
    fixture.dispatcher.event(DispatchEvent::Settled {
        result: DispatchResult::new("done", vec![], vec![], vec![], None).unwrap(),
        branch: None,
        artifact: None,
        cost: None,
    });
    until_dispatch(&fixture.api, &quiet_id, |d| d["state"] == "settled");
    until_dispatch_idle(&fixture.api);
    let quiet_work = monkey_domain::Id::parse(&quiet_id).unwrap();
    let parent = fixture.api.store.thread(&root_bot, &root_id).unwrap();
    assert!(
        parent
            .entries()
            .iter()
            .all(|entry| entry.work() != Some(&quiet_work)),
        "a routine result with no question is not mirrored"
    );
}

#[test]
fn executing_thread_streams_work_and_journals_without_reasoning() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let thread = fixture.api.store.threads().unwrap().into_iter().find(|t| t.bot.as_str() == fixture.bot).unwrap().thread;
    let base = format!("/bots/{}/threads/{}", fixture.bot, thread);
    let dispatch = filed(&fixture.api, &fixture, "inspect");
    let id = dispatch["id"].as_str().unwrap();
    fixture.dispatcher.event(DispatchEvent::Progress(monkey_app::EngineEvent::ThinkingDelta { id: "msg-1".into(), text: "private thought".into() }));
    fixture.dispatcher.event(DispatchEvent::Progress(monkey_app::EngineEvent::TextDelta { id: "msg-1".into(), text: "doing work".into() }));
    fixture.dispatcher.event(DispatchEvent::Progress(monkey_app::EngineEvent::ToolStarted { call: "call-1".into(), name: "read".into(), summary: String::new() }));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (_, view) = get(&fixture.api, &format!("{base}/live"));
        if view["works"].as_array().is_some_and(|works| works.iter().any(|work| work["work"] == id && work["text"] == "doing work" && work["thinking"] == "private thought" && work["tools"][0]["name"] == "read")) { break; }
        assert!(Instant::now() < deadline, "missing work projection: {view}");
        std::thread::sleep(Duration::from_millis(5));
    }
    let (_, transcript) = get(&fixture.api, &base);
    assert!(transcript["entries"].as_array().unwrap().iter().any(|entry| entry["work"] == id && entry["role"] == "person"));
    assert!(!transcript.to_string().contains("private thought"));
    post(&fixture.api, &format!("/dispatches/{id}/cancel"), json!({"reason":"stop"}));
    let (_, view) = get(&fixture.api, &format!("{base}/live"));
    assert!(!view["works"].as_array().unwrap().iter().any(|work| work["work"] == id));
}

#[test]
fn typed_result_is_journaled_only_after_settlement() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let thread = fixture.api.store.threads().unwrap().into_iter().find(|t| t.bot.as_str() == fixture.bot).unwrap().thread;
    let base = format!("/bots/{}/threads/{}", fixture.bot, thread);
    let dispatch = filed(&fixture.api, &fixture, "inspect");
    let id = dispatch["id"].as_str().unwrap();
    fixture.dispatcher.event(DispatchEvent::Progress(monkey_app::EngineEvent::TextDelta { id: "msg-1".into(), text: "partial".into() }));
    fixture.dispatcher.event(DispatchEvent::Settled {
        result: DispatchResult::new("finished", vec!["a.rs".into()], vec!["found".into()], vec![], None).unwrap(),
        branch: None, artifact: None, cost: None,
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (_, transcript) = get(&fixture.api, &base);
        if let Some(entry) = transcript["entries"].as_array().unwrap().iter().find(|entry| entry["work"] == id && entry["work_state"] == "settled") {
            assert_eq!(entry["dispatch_result"]["summary"], "finished");
            assert_eq!(entry["dispatch_result"]["changed"][0], "a.rs");
            assert!(!entry.to_string().contains("partial"));
            break;
        }
        assert!(Instant::now() < deadline, "missing settled journal: {transcript}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restart_reconciles_a_live_work_journal_to_failed() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let queued = use_cases::file_dispatch(&*fixture.api.store, &SystemClock, &fixture.bot, &fixture.project, "inspect", None).unwrap();
    let created = use_cases::launch_dispatch(&*fixture.api.store, fixture.dispatcher.as_ref(), queued).unwrap();
    let thread = use_cases::dispatch_execution_start(&*fixture.api.store, &SystemClock, &created.dispatch).unwrap();
    assert_eq!(use_cases::reconcile_dispatches(&*fixture.api.store).unwrap(), 1);
    use_cases::reconcile_dispatch_journals(&*fixture.api.store, &SystemClock).unwrap();
    let bot = monkey_domain::Id::parse(fixture.bot.clone()).unwrap();
    let journal = fixture.api.store.thread(&bot, &thread).unwrap();
    let states: Vec<_> = journal.entries().iter().filter(|entry| entry.work() == Some(created.dispatch.id())).filter_map(|entry| entry.work_state()).collect();
    assert_eq!(states, ["queued", "running", "failed"]);
    use_cases::reconcile_dispatch_journals(&*fixture.api.store, &SystemClock).unwrap();
    let journal = fixture.api.store.thread(&bot, &thread).unwrap();
    assert_eq!(journal.entries().iter().filter(|entry| entry.work_state() == Some("failed")).count(), 1);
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

fn until_dispatch_idle(api: &Api) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while api.dispatches.running() > 0 {
        assert!(
            Instant::now() < deadline,
            "the dispatch runner never finished its settlement journal"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_timeout_requires_an_explicit_fresh_retry_and_exposes_honest_recovery() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let issue = file_issue_on(&fixture, "Recover timeout");
    let id = dispatch_on_issue(&fixture, &issue, None);
    fixture.dispatcher.event(DispatchEvent::Failed {
        reason: "dispatch timed out: runtime limit exceeded".into(),
        branch: Some("omp/task/retained".into()),
    });
    let ended = until_dispatch(&fixture.api, &id, |row| row["state"] == "failed");
    assert_eq!(ended["recovery"]["kind"], "timeout");
    assert_eq!(ended["recovery"]["branch"], "omp/task/retained");
    assert_eq!(ended["recovery"]["choices"], json!(["review", "retry_fresh"]));
    let body = json!({
        "bot": fixture.bot,
        "project": fixture.project,
        "instruction": "another instruction for the same issue",
        "issue": issue,
    });
    let (status, refusal) = post(&fixture.api, "/dispatches", body.clone());
    assert_eq!(status, 400, "{refusal}");
    assert!(refusal.to_string().contains("explicitly retry fresh"), "{refusal}");
    let (status, invalid) = post(&fixture.api, "/dispatches", json!({
        "bot": fixture.bot, "project": fixture.project, "instruction": "retry",
        "issue": issue, "retry": "resume"
    }));
    assert_eq!(status, 400, "{invalid}");
    let mut fresh = body;
    fresh["retry"] = json!("fresh");
    let (status, retry) = post(&fixture.api, "/dispatches", fresh);
    assert_eq!(status, 201, "{retry}");
    assert_ne!(retry["id"], id);
    assert!(retry["recovery"].is_null());
    let retry_id = retry["id"].as_str().unwrap();
    post(&fixture.api, &format!("/dispatches/{retry_id}/cancel"), json!({"reason":"fixture done"}));
}

#[test]
fn a_timeout_without_a_branch_never_claims_reviewable_work() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let dispatch = filed(&fixture.api, &fixture, "inspect");
    let id = dispatch["id"].as_str().unwrap();
    fixture.dispatcher.event(DispatchEvent::Failed {
        reason: "dispatch timed out: runtime limit exceeded".into(),
        branch: None,
    });
    let ended = until_dispatch(&fixture.api, id, |row| row["state"] == "failed");
    assert!(ended["recovery"]["branch"].is_null());
    assert_eq!(ended["recovery"]["choices"], json!(["retry_fresh"]));
    let (status, refusal) = post(&fixture.api, "/dispatches", json!({
        "bot": fixture.bot, "project": fixture.project, "instruction": "inspect"
    }));
    assert_eq!(status, 400, "{refusal}");
    let (status, different) = post(&fixture.api, "/dispatches", json!({
        "bot": fixture.bot, "project": fixture.project, "instruction": "different work"
    }));
    assert_eq!(status, 201, "{different}");
    let other = different["id"].as_str().unwrap();
    post(&fixture.api, &format!("/dispatches/{other}/cancel"), json!({"reason":"fixture done"}));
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
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store,
        engine: binding.clone(),
        omp: None,
        binding: Some(binding),
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches: Arc::clone(&fixture.api.dispatches),
        image: Arc::new(monkeyd::Images::new(tmp.path())),
        github: Arc::new(monkeyd::github::GhCli::new()),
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
        branch: None,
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
    until_dispatch_idle(&api);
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
    // Contract update (2026-12-18): a child's dispatch question now goes to its
    // parent first as a durable child question; it surfaces to the person as a
    // root ask only when the parent cannot answer it. The executing bot's own
    // transcript still keeps the journal and typed result.
    assert!(
        use_cases::open_asks(&*api.store).unwrap().is_empty(),
        "a child question does not surface to the person before the parent tries"
    );
    let questions = use_cases::pending_child_questions(&*api.store).unwrap();
    let question = questions
        .iter()
        .find(|question| question.question == "Which option?")
        .expect("the settled result's question is a child question for the parent");
    assert_eq!(question.parent_bot, *root.id());
    assert_eq!(question.dispatch.as_ref(), Some(&monkey_domain::Id::parse(id.as_str()).unwrap()));
    let outcome = use_cases::answer_child_question(
        &*api.store,
        &QuietEngine,
        &SystemClock,
        None,
        None,
        question,
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(
        matches!(outcome, use_cases::ParentAnswer::Escalated { .. }),
        "a parent turn that cannot open escalates: {outcome:?}"
    );
    let asks = use_cases::open_asks(&*api.store).unwrap();
    let ask = asks
        .iter()
        .find(|ask| ask.bot == *root.id() && ask.ask.title() == "Which option?")
        .expect("the escalation ask is in the root conversation");
    let detail = ask.ask.detail().unwrap_or_default();
    assert!(detail.contains(&format!("Dispatch: {id}")), "{detail}");
    assert!(detail.contains(&format!("Bot: {}", fixture.bot)), "{detail}");
    assert!(detail.contains("Parent attempt:"), "{detail}");
    let child_named = api
        .store
        .threads()
        .unwrap()
        .into_iter()
        .find(|named| named.bot.as_str() == fixture.bot)
        .expect("executing bot thread");
    let child = api.store.thread(&child_named.bot, &child_named.thread).unwrap();
    let work = monkey_domain::Id::parse(id.as_str()).unwrap();
    assert!(
        child.entries().iter().any(|entry| {
            entry.work() == Some(&work)
                && entry.work_state() == Some("settled")
                && entry.dispatch_result().is_some()
        }),
        "{:?}",
        child.entries()
    );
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
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store: Arc::clone(&store),
        engine: binding.clone(),
        omp: None,
        binding: Some(binding),
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches: Arc::clone(&fixture.api.dispatches),
        image: Arc::new(monkeyd::Images::new(tmp.path())),
        github: Arc::new(monkeyd::github::GhCli::new()),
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
fn dispatch_evidence_is_captured_served_and_readable() {
    use base64::Engine as _;
    use monkey_domain::{DispatchEvidence, EvidenceKind};

    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let project_dir = tmp.path();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(project_dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "evidence@example.com"]);
    git(&["config", "user.name", "evidence test"]);
    fs::write(project_dir.join(".gitignore"), "state/\n").unwrap();
    fs::create_dir_all(project_dir.join("monkey-evidence")).unwrap();
    let bytes = b"\x89PNG\r\n\x1a\nfake-png".to_vec();
    fs::write(project_dir.join("monkey-evidence/before.png"), &bytes).unwrap();
    git(&["add", ".gitignore", "monkey-evidence/before.png"]);
    git(&["commit", "-m", "evidence"]);
    git(&["branch", "evidence-branch"]);

    let dispatch = filed(&fixture.api, &fixture, "make the change");
    let id = dispatch["id"].as_str().unwrap().to_string();
    let staging = fixture.script.evidence_dir.lock().unwrap().clone().unwrap();
    fs::create_dir_all(Path::new(&staging).join("monkey-evidence")).unwrap();
    fs::write(Path::new(&staging).join("monkey-evidence/before.png"), &bytes).unwrap();
    let result = DispatchResult::new("Updated the view", vec![], vec![], vec![], None)
        .unwrap()
        .with_evidence(vec![
            DispatchEvidence::file(
                EvidenceKind::ImageBefore,
                "Before",
                "monkey-evidence/before.png",
            )
            .unwrap(),
            DispatchEvidence::text(
                EvidenceKind::DiagramAfter,
                "After",
                "flowchart LR\n  a --> b",
            )
            .unwrap(),
            DispatchEvidence::text(EvidenceKind::ProofAfter, "After proof", "input -> ok")
                .unwrap(),
        ]);
    fixture.dispatcher.event(DispatchEvent::Settled {
        result,
        branch: Some("evidence-branch".to_string()),
        artifact: None,
        cost: None,
    });
    let settled = until_dispatch(&fixture.api, &id, |d| d["state"] == "settled");
    let evidence = settled["result"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 3, "{settled}");
    assert_eq!(evidence[0]["kind"], "image_before");
    assert_eq!(evidence[0]["label"], "Before");
    assert_eq!(
        evidence[0]["path"],
        format!("dispatches/{id}/evidence/monkey-evidence/before.png")
    );
    assert_eq!(evidence[0]["size"], json!(bytes.len()));
    assert!(evidence[0].get("content").is_none(), "{settled}");
    assert_eq!(evidence[1]["kind"], "diagram_after");
    assert_eq!(evidence[1]["content"], "flowchart LR\n  a --> b");
    assert_eq!(evidence[1]["size"], json!("flowchart LR\n  a --> b".len()));
    assert!(evidence[1].get("path").is_none(), "{settled}");
    assert_eq!(evidence[2]["kind"], "proof_after");

    let (status, list) = get(&fixture.api, &format!("/dispatches/{id}/evidence"));
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["dispatch"], id.as_str());
    assert_eq!(list["evidence"].as_array().unwrap().len(), 3);

    let (status, item) = get(&fixture.api, &format!("/dispatches/{id}/evidence/0"));
    assert_eq!(status, 200, "{item}");
    assert_eq!(item["mime"], "image/png");
    assert_eq!(
        item["content_base64"],
        json!(base64::engine::general_purpose::STANDARD.encode(&bytes))
    );
    let (status, inline) = get(&fixture.api, &format!("/dispatches/{id}/evidence/1"));
    assert_eq!(status, 200, "{inline}");
    assert_eq!(inline["content"], "flowchart LR\n  a --> b");

    let raw = fixture.api.handle(&Request {
        method: "GET".to_string(),
        path: format!("/dispatches/{id}/evidence/0/raw"),
        body: String::new(),
        authorization: None,
    });
    assert_eq!(raw.status, 200);
    assert_eq!(raw.content_type, "image/png");
    assert_eq!(raw.body, bytes);

    let stored = tmp.path().join(format!("state/dispatches/{id}/evidence/monkey-evidence/before.png"));
    let outside = tmp.path().join("outside.png");
    fs::write(&outside, b"outside").unwrap();
    fs::remove_file(&stored).unwrap();
    std::os::unix::fs::symlink(&outside, &stored).unwrap();
    let (status, _) = get(&fixture.api, &format!("/dispatches/{id}/evidence/0"));
    assert_eq!(status, 404, "serving must not follow a replacement symlink");
    let (_, reread) = get(&fixture.api, &format!("/dispatches/{id}"));
    assert!(reread["result"]["evidence"][0]["size"].is_null());

    let (status, _) = get(&fixture.api, &format!("/dispatches/{id}/evidence/nope"));
    assert_eq!(status, 400);
    let traversal = fixture.api.handle(&Request {
        method: "GET".to_string(),
        path: format!("/dispatches/{id}/evidence/../../etc/passwd"),
        body: String::new(),
        authorization: None,
    });
    assert!(
        traversal.status == 404 || traversal.status == 400,
        "traversal refused: {}",
        traversal.status
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while Path::new(&staging).exists() {
        assert!(Instant::now() < deadline, "staging was not cleaned");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn cancelling_a_dispatch_cleans_its_evidence_staging() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let dispatch = filed(&fixture.api, &fixture, "inspect");
    let staging = fixture.script.evidence_dir.lock().unwrap().clone().unwrap();
    fs::write(Path::new(&staging).join("partial.png"), b"partial").unwrap();
    let id = dispatch["id"].as_str().unwrap();
    post(&fixture.api, &format!("/dispatches/{id}/cancel"), json!({"reason": "stop"}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while Path::new(&staging).exists() {
        assert!(Instant::now() < deadline, "staging was not cleaned");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_failed_engine_start_cleans_its_evidence_staging() {
    struct Failing(Arc<Mutex<Option<String>>>);
    impl Dispatcher for Failing {
        fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
            *self.0.lock().unwrap() = request.evidence_dir.map(str::to_string);
            Err(EngineError::Spawn("fixture failure".into()))
        }
    }

    let tmp = TempDir::new().unwrap();
    let store = Arc::new(FsStore::open(tmp.path().join("state")).unwrap());
    let project = use_cases::create_project(&*store, &SystemClock, tmp.path().to_str().unwrap()).unwrap();
    let seen = Arc::new(Mutex::new(None));
    let dispatches = Arc::new(Dispatches::new(
        store, Arc::new(SystemClock), Some(Arc::new(Failing(Arc::clone(&seen))))
    ));
    let dispatch = dispatches.start(
        project.default_bot().as_str(), project.id().as_str(), "inspect", None, None
    ).unwrap();
    assert!(dispatch.state().is_terminal());
    let staging = seen.lock().unwrap().clone().unwrap();
    assert!(!Path::new(&staging).exists());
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
    assert_eq!(settled["applied"], json!(false));
    assert_eq!(settled["issue"], json!(null));
    assert_eq!(settled["pull"], json!(null));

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
        branch: None,
    });
    std::thread::sleep(Duration::from_millis(1200));
    let kept = get(&fixture.api, &format!("/dispatches/{id}")).1;
    assert_eq!(kept["state"], json!("cancelled"));
    assert_eq!(kept["reason"], json!("the person stopped it"));
}

#[test]
fn files_and_diff_read_a_dispatched_branch_without_landing_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir_all(&root).unwrap();
    init_repo(&root);
    let store_root = tmp.path().join("state");
    let store = Arc::new(FsStore::open(&store_root).unwrap());
    let project = use_cases::create_project(&*store, &SystemClock, root.to_str().unwrap()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatches = Arc::new(Dispatches::new(Arc::clone(&store), Arc::clone(&clock), None));
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store,
        engine: Arc::new(QuietEngine) as Arc<dyn Engine>,
        omp: None,
        binding: None,
        clock,
        live: Arc::new(Live::new()),
        dispatches,
        image: Arc::new(monkeyd::Images::new(store_root)),
        github: Arc::new(monkeyd::github::GhCli::new()),
    });
    let fixture = Fixture {
        api,
        project: project.id().to_string(),
        bot: project.default_bot().to_string(),
        dispatcher: Arc::new(FakeDispatcher::new(Arc::new(Script::default()))),
        script: Arc::new(Script::default()),
    };
    branch_with_changes(&root, "omp/task/d1");
    save_dispatch(&fixture, "d1", Some("omp/task/d1"), false);

    let (status, files) = get(&fixture.api, "/dispatches/d1/files");
    assert_eq!(status, 200, "{files}");
    assert_eq!(files["branch"], "omp/task/d1");
    assert!(!files["base"].as_str().unwrap().is_empty());
    let changes = files["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{changes:?}");
    let modified = changes
        .iter()
        .find(|change| change["path"] == "notes.txt")
        .expect("notes.txt is listed");
    assert_eq!(modified["status"], "modified");
    assert!(modified["from"].is_null());
    let added = changes
        .iter()
        .find(|change| change["path"] == "extra.txt")
        .expect("extra.txt is listed");
    assert_eq!(added["status"], "added");

    let (status, diff) = get(&fixture.api, "/dispatches/d1/diff");
    assert_eq!(status, 200, "{diff}");
    assert_eq!(diff["truncated"], false);
    let text = diff["diff"].as_str().unwrap();
    assert!(text.contains("diff --git a/notes.txt b/notes.txt"), "{text}");
    assert!(text.contains("+after"), "{text}");
    assert!(text.contains("+extra"), "{text}");
    assert!(text.contains("-before"), "{text}");

    // Reading is not landing: the branch is still there and the project folder
    // still holds what it did.
    assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "before\n");
    assert!(!root.join("extra.txt").exists());
    let record = use_cases::dispatch(&*fixture.api.store, "d1").unwrap();
    assert!(!record.applied());
    assert_eq!(record.branch(), Some("omp/task/d1"));
    assert!(record.pull().is_none());
}

#[test]
fn a_dispatch_without_a_branch_has_no_files_or_diff_to_read() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    save_dispatch(&fixture, "d2", None, false);
    for path in ["/dispatches/d2/files", "/dispatches/d2/diff"] {
        let (status, body) = get(&fixture.api, path);
        assert_eq!(status, 400, "{body}");
        let message = body["error"].as_str().unwrap_or_default();
        assert!(message.contains("no branch"), "{message}");
    }
    let (status, body) = get(&fixture.api, "/dispatches/missing/files");
    assert_eq!(status, 404, "{body}");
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

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn init_repo(root: &Path) {
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "landing@example.com"]);
    git(root, &["config", "user.name", "landing"]);
    fs::write(root.join("notes.txt"), "before\n").unwrap();
    git(root, &["add", "notes.txt"]);
    git(root, &["commit", "-m", "before"]);
}

fn branch_with_changes(root: &Path, branch: &str) {
    git(root, &["checkout", "-b", branch]);
    fs::write(root.join("notes.txt"), "after\n").unwrap();
    fs::write(root.join("extra.txt"), "extra\n").unwrap();
    git(root, &["add", "notes.txt", "extra.txt"]);
    git(root, &["commit", "-m", "dispatch"]);
    git(root, &["checkout", "main"]);
}

fn save_dispatch(fixture: &Fixture, id: &str, branch: Option<&str>, failed: bool) {
    use monkey_domain::{Dispatch, DispatchEngine, Id, Timestamp};
    let parsed = Id::parse(id).unwrap();
    let mut dispatch = Dispatch::start(
        parsed,
        Id::parse(&fixture.bot).unwrap(),
        None,
        Some(Id::parse(&fixture.project).unwrap()),
        "list the crates and write notes.txt",
        Timestamp::from_millis(1_700_000_000_000),
    )
    .unwrap();
    dispatch
        .begin(DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap())
        .unwrap();
    if failed {
        dispatch.fail("the engine stopped", None).unwrap();
    } else {
        dispatch
            .settle(
                DispatchResult::new(
                    "wrote notes",
                    vec!["notes.txt".to_string()],
                    Vec::new(),
                    Vec::new(),
                    None,
                )
                .unwrap(),
                None,
                branch.map(str::to_string),
                None,
            )
            .unwrap();
    }
    fixture.api.store.save_dispatch(&dispatch).unwrap();
}

struct GhGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    old: Option<String>,
}

static GH_LOCK: Mutex<()> = Mutex::new(());

impl GhGuard {
    fn install(dir: &Path, log: &Path) -> GhGuard {
        let lock = GH_LOCK.lock().unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n\
             if [ \"$1\" = repo ] && [ \"$2\" = view ]; then\n  printf '%s\\n' 'main'\n  exit 0\nfi\n\
             if [ \"$1\" = pr ] && [ \"$2\" = list ]; then\n  printf '%s\\n' '[]'\n  exit 0\nfi\n\
             if [ \"$1\" = pr ] && [ \"$2\" = create ]; then\n\
             case \" $* \" in\n    *\" --draft \"*) ;;\n    *) echo 'refusing a pull request that is not a draft' >&2; exit 1 ;;\n  esac\n\
             case \" $* \" in\n    *\" ready \"*|\" merge \"*) echo 'refusing ready or merge' >&2; exit 1 ;;\n    *) ;;\n  esac\n\
             printf '%s\\n' 'https://github.com/example/repo/pull/7'\n  exit 0\nfi\n\
             echo \"unexpected gh $*\" >&2\nexit 1\n",
            log = log.display()
        );
        GhGuard::install_script(lock, dir, script)
    }

    /// A gh that is present but will not serve the account: every call is
    /// logged and refused with the message an unauthenticated gh prints.
    fn install_failing(dir: &Path, log: &Path, message: &str) -> GhGuard {
        let lock = GH_LOCK.lock().unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\necho '{message}' >&2\nexit 1\n",
            log = log.display(),
            message = message,
        );
        GhGuard::install_script(lock, dir, script)
    }

    fn install_script(
        lock: std::sync::MutexGuard<'static, ()>,
        dir: &Path,
        script: String,
    ) -> GhGuard {
        let bin = dir.join("bin");
        let path = bin.join("gh");
        fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
        }
        let bin = dir.join("bin");
        let old = std::env::var("PATH").ok();
        let next = match &old {
            Some(old) => format!("{}:{old}", bin.display()),
            None => bin.display().to_string(),
        };
        // Rust 1.99 marks env mutation unsafe. Landing tests hold GH_LOCK so
        // they do not clobber each other's PATH; the prefix only adds `gh`.
        unsafe { std::env::set_var("PATH", next) };
        GhGuard { _lock: lock, old }
    }
}

impl Drop for GhGuard {
    fn drop(&mut self) {
        match &self.old {
            Some(old) => unsafe { std::env::set_var("PATH", old) },
            None => unsafe { std::env::remove_var("PATH") },
        }
    }
}

#[test]
fn apply_refuses_overlapping_uncommitted_changes_and_names_the_paths() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/land");
    fs::write(root.join("notes.txt"), "local\n").unwrap();
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/land"), false);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/apply", json!({}));
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("notes.txt"),
        "{body}"
    );
    assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "local\n");
    assert!(!root.join("extra.txt").exists(), "a refusal writes nothing");
    let kept = get(&fixture.api, "/dispatches/01m9tland000000000000001").1;
    assert_eq!(kept["applied"], json!(false));
    assert_eq!(kept["pull"], json!(null));
    assert!(
        !log.exists() || fs::read_to_string(&log).unwrap().is_empty(),
        "apply does not call gh"
    );
}

#[test]
fn apply_is_idempotent_and_a_second_call_does_not_write() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/land");
    let head = git(root, &["rev-parse", "HEAD"]);
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/land"), false);

    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/apply", json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["applied"], json!(true));
    assert_eq!(body["pull"], json!(null));
    assert_eq!(body["issue"], json!(null));
    assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "after\n");
    assert_eq!(fs::read_to_string(root.join("extra.txt")).unwrap(), "extra\n");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head, "apply does not commit");
    assert!(
        git(root, &["show-ref", "--verify", "refs/heads/omp/task/land"]).contains("refs/heads"),
        "the branch stays"
    );

    fs::write(root.join("notes.txt"), "sentinel\n").unwrap();
    let (status, again) = post(&fixture.api, "/dispatches/01m9tland000000000000001/apply", json!({}));
    assert_eq!(status, 409, "{again}");
    assert!(
        again["error"].as_str().unwrap().contains("already applied"),
        "{again}"
    );
    assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "sentinel\n");
}

#[test]
fn a_draft_pull_is_idempotent_against_a_fake_gh_and_files_one_issue() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/land");
    let bare = tmp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(root, &["push", "origin", "main"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let config = git(root, &["config", "--local", "--list"]);
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/land"), false);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/pull", json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["pull"]["url"], json!("https://github.com/example/repo/pull/7"));
    assert_eq!(body["pull"]["number"], json!(7));
    assert_eq!(body["applied"], json!(false), "a pull does not apply");
    let issue = body["issue"].as_str().unwrap().to_string();
    let logged = fs::read_to_string(&log).unwrap();
    assert_eq!(logged.lines().filter(|line| line.contains("pr create")).count(), 1, "{logged}");
    assert!(logged.contains("--draft"), "{logged}");
    assert!(logged.contains("--base main"), "{logged}");
    assert!(
        !logged.lines().any(|line| line.starts_with("pr ready") || line.starts_with("pr merge")),
        "{logged}"
    );

    let (status, listed) = get(&fixture.api, &format!("/projects/{}/issues", fixture.project));
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["issues"].as_array().unwrap().len(), 1);
    let filed = &listed["issues"][0];
    assert_eq!(filed["id"], json!(issue));
    assert_eq!(filed["bot"], json!(fixture.bot), "assigned to the executing bot");
    assert_eq!(filed["external"], json!(null), "the external ticket slot stays unused");
    assert!(filed["body"].as_str().unwrap().contains("list the crates"), "{filed}");
    assert!(filed["body"].as_str().unwrap().contains("Dispatch: 01m9tland000000000000001"), "{filed}");

    let home = get(&fixture.api, "/home").1;
    assert_eq!(home["changed"]["dispatches"][0]["issue"], json!(issue));
    assert_eq!(home["changed"]["dispatches"][0]["pull"]["number"], json!(7));

    let (status, again) = post(&fixture.api, "/dispatches/01m9tland000000000000001/pull", json!({}));
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["pull"]["url"], body["pull"]["url"]);
    assert_eq!(again["pull"]["number"], json!(7));
    assert_eq!(again["issue"], json!(issue));
    let logged = fs::read_to_string(&log).unwrap();
    assert_eq!(
        logged.lines().filter(|line| line.contains("pr create")).count(),
        1,
        "a retry does not call gh again: {logged}"
    );
    assert_eq!(
        get(&fixture.api, &format!("/projects/{}/issues", fixture.project)).1["issues"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "a retry does not file a second issue"
    );
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["config", "--local", "--list"]), config);
}

#[test]
fn a_pull_reuses_an_issue_the_dispatch_is_already_tied_to() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/land");
    let bare = tmp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(root, &["push", "origin", "main"]);
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/land"), false);
    let (status, issue) = post(
        &fixture.api,
        &format!("/projects/{}/issues", fixture.project),
        json!({ "title": "Already filed", "body": "the person filed this" }),
    );
    assert_eq!(status, 201, "{issue}");
    let issue_id = issue["id"].as_str().unwrap().to_string();
    let mut dispatch = fixture
        .api
        .store
        .dispatch(&monkey_domain::Id::parse("01m9tland000000000000001").unwrap())
        .unwrap();
    dispatch
        .tie(monkey_domain::Id::parse(&issue_id).unwrap())
        .unwrap();
    fixture.api.store.save_dispatch(&dispatch).unwrap();
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/pull", json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["issue"], json!(issue_id));
    assert_eq!(body["pull"]["number"], json!(7));
    assert_eq!(
        get(&fixture.api, &format!("/projects/{}/issues", fixture.project)).1["issues"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains(&format!("Issue: {issue_id}")),
        "the draft is linked to the existing issue: {logged}"
    );
    assert!(logged.contains("--draft"), "{logged}");
}

#[test]
fn a_pull_the_account_cannot_push_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/land");
    let bare = tmp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    let hook = bare.join("hooks").join("pre-receive");
    fs::write(
        &hook,
        "#!/bin/sh\necho 'fatal: https://x-access-token:ghp_supersecret@github.com/example/repo.git denied' >&2\nexit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).unwrap();
    }
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/land"), false);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/pull", json!({}));
    assert_eq!(status, 409, "{body}");
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("cannot push"), "{error}");
    assert!(!error.contains("ghp_supersecret"), "{error}");
    let kept = get(&fixture.api, "/dispatches/01m9tland000000000000001").1;
    assert_eq!(kept["pull"], json!(null));
    assert_eq!(kept["issue"], json!(null));
    assert_eq!(kept["applied"], json!(false));
    assert!(
        get(&fixture.api, &format!("/projects/{}/issues", fixture.project)).1["issues"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !log.exists() || fs::read_to_string(&log).unwrap().is_empty(),
        "a refused push does not call gh"
    );
    assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "before\n");
}

#[test]
fn a_failed_dispatch_cannot_be_applied_or_opened_as_a_pull() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/land");
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/land"), true);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/apply", json!({}));
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("failed"), "{body}");
    let (status, body) = post(&fixture.api, "/dispatches/01m9tland000000000000001/pull", json!({}));
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("failed"), "{body}");
    assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "before\n");
    assert!(!root.join("extra.txt").exists());
    let kept = get(&fixture.api, "/dispatches/01m9tland000000000000001").1;
    assert_eq!(kept["applied"], json!(false));
    assert_eq!(kept["pull"], json!(null));
    assert_eq!(kept["issue"], json!(null));
    assert!(
        !log.exists() || fs::read_to_string(&log).unwrap().is_empty(),
        "a failed dispatch does not call gh"
    );
}

struct HostFakeGitHub {
    opened: Mutex<Vec<String>>,
}

fn host_overview(
    repo: &str,
    number: u64,
    title: &str,
    base: &str,
    head: &str,
) -> monkey_app::PullOverview {
    monkey_app::PullOverview {
        repo: repo.to_string(),
        number,
        title: title.to_string(),
        state: "open".to_string(),
        draft: true,
        url: format!("https://github.com/{repo}/pull/{number}"),
        base: base.to_string(),
        head: head.to_string(),
        mergeable: None,
        review_decision: None,
        approvals: 0,
        additions: 1,
        deletions: 0,
        body: String::new(),
    }
}

impl monkey_app::ports::GitHub for HostFakeGitHub {
    fn pull(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<monkey_app::PullOverview, monkey_app::GitHubError> {
        Ok(host_overview(
            repo,
            number,
            "Host PR",
            "main",
            "feat/pr-tools",
        ))
    }
    fn checks(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<monkey_app::PullChecks, monkey_app::GitHubError> {
        Ok(monkey_app::PullChecks {
            repo: repo.to_string(),
            number,
            verdict: "passing".to_string(),
            total: 0,
            failing: Vec::new(),
            pending: Vec::new(),
        })
    }
    fn comments(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<monkey_app::PullComments, monkey_app::GitHubError> {
        Ok(monkey_app::PullComments {
            repo: repo.to_string(),
            number,
            comments: Vec::new(),
        })
    }
    fn open_draft(
        &self,
        repo: &str,
        title: &str,
        _body: &str,
        base: &str,
        head: &str,
    ) -> Result<monkey_app::PullOverview, monkey_app::GitHubError> {
        self.opened
            .lock()
            .unwrap()
            .push(format!("{repo} {base}<-{head} {title}"));
        Ok(host_overview(repo, 12, title, base, head))
    }
    fn comment(
        &self,
        repo: &str,
        number: u64,
        _body: &str,
    ) -> Result<String, monkey_app::GitHubError> {
        Ok(format!(
            "https://github.com/{repo}/pull/{number}#issuecomment-1"
        ))
    }
    fn edit(
        &self,
        repo: &str,
        number: u64,
        title: Option<&str>,
        _body: Option<&str>,
    ) -> Result<monkey_app::PullOverview, monkey_app::GitHubError> {
        Ok(host_overview(
            repo,
            number,
            title.unwrap_or("Host PR"),
            "main",
            "feat/pr-tools",
        ))
    }
}

#[test]
fn host_tools_read_and_open_a_draft_pull_through_the_github_port() {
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
    let issue = use_cases::file_issue(
        &*store,
        &SystemClock,
        &fixture.project,
        &fixture.bot,
        "Add PR tools",
        "Read and open a draft.",
        monkey_domain::IssueStatus::Todo,
    )
    .unwrap();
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
    let github = Arc::new(HostFakeGitHub {
        opened: Mutex::new(Vec::new()),
    });
    binding.set_github(Arc::clone(&github) as Arc<dyn monkey_app::ports::GitHub>);
    let api = Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store: Arc::clone(&store),
        engine: binding.clone(),
        omp: None,
        binding: Some(binding),
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches: Arc::clone(&fixture.api.dispatches),
        image: Arc::new(monkeyd::Images::new(tmp.path())),
        github: Arc::new(monkeyd::github::GhCli::new()),
    };
    let path = format!("/bots/{}/threads/{}", root.id(), thread);
    let send = |input: Value, tool: &str| {
        let (status, turn) = post(
            &api,
            &format!("{path}/messages"),
            json!({ "text": input.to_string() }),
        );
        assert_eq!(status, 201, "{turn}");
        let (_, transcript) = get(&api, &path);
        assert!(
            transcript["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| {
                    entry["parts"].as_array().unwrap().iter().any(|part| {
                        part["name"] == tool
                            && part["output"].as_array().is_some_and(|output| {
                                output.iter().any(|line| {
                                    line.as_str().is_some_and(|line| line.contains("\"url\""))
                                })
                            })
                    })
                }),
            "{tool} output missing: {transcript}"
        );
        transcript
    };

    let transcript = send(
        json!({"__tool": "monkey.pr_get", "url": "https://github.com/acme/demo/pull/12"}),
        "monkey.pr_get",
    );
    assert!(transcript.to_string().contains("Host PR"), "{transcript}");

    send(
        json!({
            "__tool": "monkey.pr_create",
            "repo": "acme/demo",
            "title": "Add PR tools",
            "body": "read and open a draft",
            "base": "main",
            "head": "feat/pr-tools",
            "project": fixture.project,
            "issue": issue.id().as_str(),
        }),
        "monkey.pr_create",
    );
    assert_eq!(
        github.opened.lock().unwrap().as_slice(),
        ["acme/demo main<-feat/pr-tools Add PR tools"]
    );
    let stored = store
        .issue(
            &monkey_domain::Id::parse(&fixture.project).unwrap(),
            issue.id(),
        )
        .unwrap();
    assert_eq!(
        stored.pull_request(),
        Some("https://github.com/acme/demo/pull/12")
    );
}

// --- settle reaches the person: In-review and a draft of its own ------------

fn file_issue_on(fixture: &Fixture, title: &str) -> String {
    let (status, issue) = post(
        &fixture.api,
        &format!("/projects/{}/issues", fixture.project),
        json!({ "title": title, "body": "the work's goal" }),
    );
    assert_eq!(status, 201, "{issue}");
    issue["id"].as_str().unwrap().to_string()
}

fn dispatch_on_issue(fixture: &Fixture, issue: &str, thread: Option<&str>) -> String {
    let mut body = json!({
        "bot": fixture.bot,
        "project": fixture.project,
        "instruction": "fix the settle path and write notes",
        "issue": issue,
    });
    if let Some(thread) = thread {
        body["thread"] = json!(thread);
    }
    let (status, dispatch) = post(&fixture.api, "/dispatches", body);
    assert_eq!(status, 201, "{dispatch}");
    dispatch["id"].as_str().unwrap().to_string()
}

fn issue_row(fixture: &Fixture, issue: &str) -> Value {
    let (status, listed) = get(
        &fixture.api,
        &format!("/projects/{}/issues", fixture.project),
    );
    assert_eq!(status, 200, "{listed}");
    listed["issues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(issue))
        .cloned()
        .expect("the issue is listed")
}

/// Waits, with slack, for the issue surface to say the settle-side write
/// landed — the terminal comment and any status move are written after the
/// dispatch record already reads settled.
fn until_issue(
    fixture: &Fixture,
    issue: &str,
    done: impl Fn(&Value) -> bool,
    slack: Duration,
) -> Value {
    let deadline = Instant::now() + slack;
    loop {
        let row = issue_row(fixture, issue);
        if done(&row) {
            return row;
        }
        assert!(
            Instant::now() < deadline,
            "the issue never said it: {row}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn settle_commented(row: &Value) -> bool {
    row["comments"].as_array().is_some_and(|comments| {
        comments
            .iter()
            .any(|comment| comment["body"] == json!("did the work"))
    })
}

fn settle_event(branch: Option<&str>, changed: Vec<String>, questions: Vec<String>) -> DispatchEvent {
    DispatchEvent::Settled {
        result: DispatchResult::new("did the work", changed, Vec::new(), questions, None).unwrap(),
        branch: branch.map(str::to_string),
        artifact: None,
        cost: None,
    }
}

/// Whether the executing bot's threads hold any settle-time pull journal
/// entry (opened or refused) for this dispatch.
fn any_pull_journal_entry(fixture: &Fixture, dispatch: &str) -> bool {
    let work = monkey_domain::Id::parse(dispatch).unwrap();
    let bot = monkey_domain::Id::parse(&fixture.bot).unwrap();
    fixture
        .api
        .store
        .threads()
        .unwrap()
        .into_iter()
        .filter(|named| named.bot == bot)
        .any(|named| {
            fixture
                .api
                .store
                .thread(&bot, &named.thread)
                .map(|thread| {
                    thread.entries().iter().any(|entry| {
                        entry.work() == Some(&work)
                            && matches!(entry.work_state(), Some("pull_opened" | "pull_refused"))
                    })
                })
                .unwrap_or(false)
        })
}

/// Waits with slack for something the driving thread does after the record
/// already reads settled: the settle-time draft, or its refusal.
fn until_journal_entry(
    fixture: &Fixture,
    dispatch: &str,
    state: &str,
    slack: Duration,
) -> String {
    let work = monkey_domain::Id::parse(dispatch).unwrap();
    let bot = monkey_domain::Id::parse(&fixture.bot).unwrap();
    let deadline = Instant::now() + slack;
    loop {
        let named = fixture
            .api
            .store
            .threads()
            .unwrap()
            .into_iter()
            .filter(|named| named.bot == bot)
            .flat_map(|named| {
                fixture
                    .api
                    .store
                    .thread(&bot, &named.thread)
                    .ok()
                    .map(|thread| (named, thread))
            })
            .collect::<Vec<_>>();
        if let Some((_, thread)) = named.iter().find(|(_, thread)| {
            thread.entries().iter().any(|entry| {
                entry.work() == Some(&work) && entry.work_state() == Some(state)
            })
        }) && let Some(entry) = thread
            .entries()
            .iter()
            .rev()
            .find(|entry| entry.work() == Some(&work) && entry.work_state() == Some(state))
        {
            return entry.text();
        }
        assert!(
            Instant::now() < deadline,
            "no {state} journal entry for dispatch {dispatch}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn remote_branches(dir: &Path) -> String {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["ls-remote", "origin"])
        .output()
        .map(|output| {
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })
        .unwrap()
}

#[test]
fn a_settle_with_changes_moves_its_issue_to_review_and_opens_a_draft_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = tmp.path();
    init_repo(root);
    let bare = tmp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(root, &["push", "origin", "main"]);
    let root_bot = fixture
        .api
        .store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .unwrap();
    let handing = fixture
        .api
        .store
        .threads()
        .unwrap()
        .into_iter()
        .find(|named| named.bot == *root_bot.id())
        .unwrap()
        .thread;
    let before = get(&fixture.api, &format!("/bots/{}/threads/{}", root_bot.id(), handing)).1;
    let before_unread = before["unread_count"].as_u64().unwrap();

    let issue = file_issue_on(&fixture, "Fix the settle path");
    let id = dispatch_on_issue(&fixture, &issue, Some(handing.as_str()));
    let branch = format!("omp/task/{id}");
    branch_with_changes(root, &branch);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    fixture
        .dispatcher
        .event(settle_event(Some(&branch), vec!["notes.txt".to_string()], Vec::new()));

    // The settle stands on its own; the draft follows it with some slack.
    let settled = until_dispatch(&fixture.api, &id, |dispatch| dispatch["pull"].is_object());
    assert_eq!(settled["state"], json!("settled"), "{settled}");
    assert_eq!(settled["pull"]["url"], json!("https://github.com/example/repo/pull/7"));
    assert_eq!(settled["pull"]["number"], json!(7));
    assert_eq!(settled["applied"], json!(false), "a draft is never applied");
    assert_eq!(settled["issue"], json!(issue));

    let row = until_issue(
        &fixture,
        &issue,
        |row| {
            row["status"] == json!("in_review")
                && row["pull_request"] == json!("https://github.com/example/repo/pull/7")
        },
        Duration::from_secs(20),
    );
    assert!(
        row["comments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|comment| comment["body"] == json!("did the work")),
        "the settle still comments once: {row}"
    );

    let journal = until_journal_entry(
        &fixture,
        &id,
        "pull_opened",
        Duration::from_secs(20),
    );
    assert!(
        journal.contains("https://github.com/example/repo/pull/7"),
        "{journal}"
    );

    let remotes = remote_branches(root);
    assert!(remotes.contains(&format!("refs/heads/{branch}")), "{remotes}");
    assert!(
        git(root, &["show-ref", "--verify", &format!("refs/heads/{branch}")])
            .contains("refs/heads"),
        "the local branch stays"
    );

    let logged = fs::read_to_string(&log).unwrap();
    let creates = logged
        .lines()
        .filter(|line| line.contains("pr create"))
        .count();
    assert_eq!(creates, 1, "{logged}");
    assert!(logged.contains("--draft"), "{logged}");
    assert!(
        !logged.lines().any(|line| {
            line.starts_with("pr ready") || line.starts_with("pr merge") || line.contains("approve")
        }),
        "settle never readies, merges or approves: {logged}"
    );

    let (status, thread) = get(
        &fixture.api,
        &format!("/bots/{}/threads/{}", root_bot.id(), handing),
    );
    assert_eq!(status, 200, "{thread}");
    assert!(
        thread["unread_count"].as_u64().unwrap() > before_unread,
        "the settle bumps the parent's unread: {thread}"
    );

    let home = get(&fixture.api, "/home").1;
    let changed = home["changed"]["dispatches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(id))
        .expect("home carries the settled dispatch");
    assert_eq!(changed["pull"]["number"], json!(7));
}

#[test]
fn a_settle_without_changes_moves_its_issue_to_review_and_opens_nothing() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let issue = file_issue_on(&fixture, "Investigate the flake");
    let id = dispatch_on_issue(&fixture, &issue, None);
    assert_eq!(
        issue_row(&fixture, &issue)["status"],
        json!("in_progress"),
        "filing the dispatch puts it in progress"
    );

    fixture
        .dispatcher
        .event(settle_event(None, Vec::new(), Vec::new()));
    let settled = until_dispatch(&fixture.api, &id, |dispatch| {
        dispatch["state"] == json!("settled")
    });
    assert_eq!(settled["pull"], json!(null), "nothing to review, no draft");

    let row = until_issue(
        &fixture,
        &issue,
        |row| row["status"] == json!("in_review"),
        Duration::from_secs(20),
    );
    assert_eq!(row["pull_request"], json!(null));
    assert!(!any_pull_journal_entry(&fixture, &id), "an investigation journalled no pull attempt");
    // Exactly once: reconciliation after a restart moves and opens nothing more.
    use_cases::reconcile_dispatch_journals(&*fixture.api.store, &SystemClock).unwrap();
    let row = issue_row(&fixture, &issue);
    assert_eq!(row["status"], json!("in_review"));
    assert_eq!(row["comments"].as_array().unwrap().len(), 1, "{row}");
    assert_eq!(
        get(&fixture.api, &format!("/dispatches/{id}")).1["pull"],
        json!(null)
    );
}

#[test]
fn a_settle_never_moves_an_issue_off_done_or_canceled() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let issue = file_issue_on(&fixture, "Already decided");
    let id = dispatch_on_issue(&fixture, &issue, None);
    let (status, moved) = post(
        &fixture.api,
        &format!("/projects/{}/issues/{}/status", fixture.project, issue),
        json!({"status": "done"}),
    );
    assert_eq!(status, 200, "{moved}");

    fixture
        .dispatcher
        .event(settle_event(None, Vec::new(), Vec::new()));
    let settled = until_dispatch(&fixture.api, &id, |dispatch| {
        dispatch["state"] == json!("settled")
    });
    assert_eq!(settled["pull"], json!(null));

    let row = until_issue(&fixture, &issue, settle_commented, Duration::from_secs(20));
    assert_eq!(row["status"], json!("done"), "the person's Done stays: {row}");

    let second = file_issue_on(&fixture, "Dropped work");
    dispatch_on_issue(&fixture, &second, None);
    let (status, _) = post(
        &fixture.api,
        &format!("/projects/{}/issues/{}/status", fixture.project, second),
        json!({"status": "canceled"}),
    );
    assert_eq!(status, 200);
    fixture
        .dispatcher
        .event(settle_event(None, Vec::new(), Vec::new()));
    let row = until_issue(&fixture, &second, settle_commented, Duration::from_secs(20));
    assert_eq!(row["status"], json!("canceled"), "{row}");
}

#[test]
fn a_settle_with_a_question_moves_nothing_and_opens_nothing() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let issue = file_issue_on(&fixture, "Needs a person");
    let id = dispatch_on_issue(&fixture, &issue, None);

    fixture.dispatcher.event(settle_event(
        None,
        Vec::new(),
        vec!["Which branch should this target?".to_string()],
    ));
    let settled = until_dispatch(&fixture.api, &id, |dispatch| {
        dispatch["state"] == json!("settled")
    });
    assert_eq!(settled["pull"], json!(null), "nothing lands while a question waits");

    let row = until_issue(&fixture, &issue, settle_commented, Duration::from_secs(20));
    assert_eq!(
        row["status"],
        json!("in_progress"),
        "the question ladder is unchanged: {row}"
    );
    assert_eq!(row["pull_request"], json!(null));

    let questions = use_cases::pending_child_questions(&*fixture.api.store).unwrap();
    assert_eq!(questions.len(), 1, "the question still reaches the parent");
    assert!(
        !any_pull_journal_entry(&fixture, &id),
        "a question-settle attempts no pull"
    );
}

#[test]
fn changed_question_settle_opens_draft_without_moving_issue() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = tmp.path();
    init_repo(root);
    let bare = root.join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(root, &["push", "origin", "main"]);
    let issue = file_issue_on(&fixture, "Work with a question");
    let id = dispatch_on_issue(&fixture, &issue, None);
    let branch = format!("omp/task/{id}");
    branch_with_changes(root, &branch);
    let _gh = GhGuard::install(root, &root.join("gh.log"));
    fixture.dispatcher.event(settle_event(
        Some(&branch),
        vec!["notes.txt".into()],
        vec!["Which option?".into()],
    ));
    until_journal_entry(&fixture, &id, "pull_opened", Duration::from_secs(20));
    let row = issue_row(&fixture, &issue);
    assert_eq!(row["status"], json!("in_progress"));
    assert_eq!(row["pull_request"], json!("https://github.com/example/repo/pull/7"));
    assert_eq!(use_cases::pending_child_questions(&*fixture.api.store).unwrap().len(), 1);
}

#[test]
fn recovery_relinks_an_existing_draft_without_pushing_or_creating() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, false);
    let root = tmp.path();
    init_repo(root);
    branch_with_changes(root, "omp/task/recovery");
    save_dispatch(&fixture, "01m9tland000000000000001", Some("omp/task/recovery"), false);
    let log = root.join("gh.log");
    let lock = GH_LOCK.lock().unwrap();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '%s\\n' '[{{\"number\":7,\"url\":\"https://github.com/example/repo/pull/7\",\"isDraft\":true}}]'\n",
        log.display()
    );
    let _gh = GhGuard::install_script(lock, root, script);
    for _ in 0..2 {
        use_cases::reconcile_dispatch_pulls(
            &*fixture.api.store,
            &SystemClock,
            &monkeyd::landing::GitLanding,
        ).unwrap();
    }
    let dispatch = get(&fixture.api, "/dispatches/01m9tland000000000000001").1;
    assert_eq!(dispatch["pull"]["number"], json!(7));
    let issue = dispatch["issue"].as_str().unwrap();
    assert_eq!(issue_row(&fixture, issue)["pull_request"], json!("https://github.com/example/repo/pull/7"));
    let logged = fs::read_to_string(log).unwrap();
    assert_eq!(logged.lines().filter(|line| line.starts_with("pr list")).count(), 1, "{logged}");
    assert!(!logged.contains("pr create"), "{logged}");
}

#[test]
fn a_refused_push_degrades_the_settle_to_a_journalled_retry() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = tmp.path();
    init_repo(root);
    let bare = tmp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    let hook = bare.join("hooks").join("pre-receive");
    fs::write(
        &hook,
        "#!/bin/sh\necho 'fatal: https://x-access-token:ghp_supersecret@github.com/example/repo.git denied' >&2\nexit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).unwrap();
    }
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    let issue = file_issue_on(&fixture, "Push will be refused");
    let id = dispatch_on_issue(&fixture, &issue, None);
    let branch = format!("omp/task/{id}");
    branch_with_changes(root, &branch);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install(tmp.path(), &log);

    fixture
        .dispatcher
        .event(settle_event(Some(&branch), vec!["notes.txt".to_string()], Vec::new()));

    let refused = until_journal_entry(&fixture, &id, "pull_refused", Duration::from_secs(20));
    assert!(refused.contains("cannot push"), "{refused}");
    assert!(!refused.contains("ghp_supersecret"), "{refused}");

    let settled = get(&fixture.api, &format!("/dispatches/{id}")).1;
    assert_eq!(settled["state"], json!("settled"), "the settle stands: {settled}");
    assert_eq!(settled["pull"], json!(null));
    let row = issue_row(&fixture, &issue);
    assert_eq!(row["status"], json!("in_review"), "the person still sees the work: {row}");
    assert_eq!(row["pull_request"], json!(null));
    assert!(
        fs::read_to_string(&log).unwrap_or_default().is_empty(),
        "a refused push never calls gh"
    );

    // The retry belongs to the person and it is the same typed answer.
    let (status, body) = post(&fixture.api, &format!("/dispatches/{id}/pull"), json!({}));
    assert_eq!(status, 409, "{body}");
    assert!(body["error"].as_str().unwrap().contains("cannot push"), "{body}");
}

#[test]
fn an_unauthenticated_gh_degrades_the_settle_and_keeps_the_push() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, true);
    let root = tmp.path();
    init_repo(root);
    let bare = tmp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(root, &["push", "origin", "main"]);
    let issue = file_issue_on(&fixture, "gh will not answer");
    let id = dispatch_on_issue(&fixture, &issue, None);
    let branch = format!("omp/task/{id}");
    branch_with_changes(root, &branch);
    let log = tmp.path().join("gh.log");
    let _gh = GhGuard::install_failing(
        tmp.path(),
        &log,
        "To get started with GitHub CLI, please run:  gh auth login",
    );

    fixture
        .dispatcher
        .event(settle_event(Some(&branch), vec!["notes.txt".to_string()], Vec::new()));

    let refused = until_journal_entry(&fixture, &id, "pull_refused", Duration::from_secs(20));
    assert!(refused.contains("gh_not_logged_in"), "{refused}");
    assert!(refused.contains("gh auth login"), "{refused}");

    let settled = get(&fixture.api, &format!("/dispatches/{id}")).1;
    assert_eq!(settled["state"], json!("settled"), "{settled}");
    assert_eq!(settled["pull"], json!(null));
    let remotes = remote_branches(root);
    assert!(
        remotes.contains(&format!("refs/heads/{branch}")),
        "the push itself succeeded and stays: {remotes}"
    );
    let row = issue_row(&fixture, &issue);
    assert_eq!(row["status"], json!("in_review"), "{row}");
    assert_eq!(row["pull_request"], json!(null));
    assert_eq!(
        row["comments"].as_array().unwrap().len(),
        1,
        "the terminal comment is written once: {row}"
    );
}
