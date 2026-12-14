//! The live turn and the asks over the route layer, with an engine whose events
//! the test controls: what a 100 ms poll sees while a turn runs, and what an ask
//! answer does when the ask is named without its thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey_app::ports::{
    AskDraft, AskKind, Cost, Engine, EngineError, EngineEvent, EngineState, Session, SessionRequest,
};
use monkey_app::{Live, use_cases};
use monkey_domain::Id;
use monkey_fs::FsStore;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use serde_json::Value;
use tempfile::TempDir;

struct Fixture {
    api: Arc<Api>,
    project: String,
    thread: String,
    captain: String,
    release: Arc<AtomicBool>,
    answered: Arc<Mutex<Option<String>>>,
}

fn fixture(tmp: &TempDir, mode: Mode) -> Fixture {
    let root = tmp.path().join("state");
    let folder = tmp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();

    let store = Arc::new(FsStore::open(&root).unwrap());
    let project = use_cases::create_project(
        &*store,
        &SystemClock,
        folder.to_str().unwrap(),
    )
    .unwrap();
    let release = Arc::new(AtomicBool::new(false));
    let answered = Arc::new(Mutex::new(None));
    let engine: Arc<dyn Engine> = Arc::new(FakeEngine {
        mode,
        release: Arc::clone(&release),
        answered: Arc::clone(&answered),
    });
    let api = Arc::new(Api {
        store,
        engine,
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
    });
    Fixture {
        api,
        project: project.id().as_str().to_string(),
        thread: project.first_thread().id().as_str().to_string(),
        captain: project.first_captain().id().as_str().to_string(),
        release,
        answered,
    }
}

fn call(api: &Api, method: &str, path: &str, body: &str) -> (u16, Value) {
    let response = api.handle(&Request {
        method: method.to_string(),
        path: path.to_string(),
        body: body.to_string(),
    });
    let value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    (response.status, value)
}

fn get(api: &Api, path: &str) -> (u16, Value) {
    call(api, "GET", path, "")
}

/// Polls until `done` holds, so a test never races the turn it started.
fn until(api: &Api, path: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, value) = get(api, path);
        assert_eq!(status, 200, "{value}");
        if done(&value) {
            return value;
        }
        assert!(Instant::now() < deadline, "the route never said it: {value}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Stream,
    Ask,
}

#[derive(Clone)]
struct FakeEngine {
    mode: Mode,
    release: Arc<AtomicBool>,
    answered: Arc<Mutex<Option<String>>>,
}

impl Engine for FakeEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Ok(Arc::new(FakeTurn {
            engine: self.clone(),
            step: Mutex::new(0),
        }))
    }
}

struct FakeTurn {
    engine: FakeEngine,
    step: Mutex<usize>,
}

impl Session for FakeTurn {
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        Ok(())
    }

    fn next(&self, wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        let mut step = self.step.lock().unwrap();
        let event = match (self.engine.mode, *step) {
            (Mode::Stream, 0) => {
                *step = 1;
                EngineEvent::Started
            }
            (Mode::Stream, 1) if !self.engine.release.load(Ordering::SeqCst) => {
                drop(step);
                std::thread::sleep(wait.min(Duration::from_millis(10)));
                return Ok(Some(EngineEvent::TextDelta {
                    text: "half ".to_string(),
                }));
            }
            (Mode::Stream, 1) => {
                *step = 2;
                EngineEvent::Text {
                    text: "half an answer".to_string(),
                }
            }
            (Mode::Stream, 2) => {
                *step = 3;
                EngineEvent::Settled
            }
            (Mode::Ask, 0) => {
                *step = 1;
                EngineEvent::Ask(AskDraft {
                    id: Id::parse("a1").unwrap(),
                    kind: AskKind::Select,
                    title: "Allow tool: bash".to_string(),
                    detail: Some("Command: echo hi".to_string()),
                    options: vec!["Approve".to_string(), "Deny".to_string()],
                    approval: true,
                })
            }
            (Mode::Ask, 1) if self.engine.answered.lock().unwrap().is_none() => {
                drop(step);
                std::thread::sleep(wait.min(Duration::from_millis(10)));
                return Ok(None);
            }
            (Mode::Ask, 1) => {
                *step = 2;
                let answer = self.engine.answered.lock().unwrap().clone().unwrap_or_default();
                EngineEvent::Text {
                    text: format!("you said {answer}"),
                }
            }
            (Mode::Ask, 2) => {
                *step = 3;
                EngineEvent::Settled
            }
            _ => {
                drop(step);
                std::thread::sleep(wait.min(Duration::from_millis(10)));
                return Ok(None);
            }
        };
        Ok(Some(event))
    }

    fn answer(&self, _ask: &Id, value: &str) -> Result<(), EngineError> {
        *self.engine.answered.lock().unwrap() = Some(value.to_string());
        Ok(())
    }

    fn decline(&self, _ask: &Id) -> Result<(), EngineError> {
        *self.engine.answered.lock().unwrap() = Some("Deny".to_string());
        Ok(())
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(None)
    }

    fn state(&self) -> Result<EngineState, EngineError> {
        Ok(EngineState {
            streaming: true,
            settled: false,
            pending_async: false,
            context_percent: Some(12.5),
            queued: 1,
        })
    }

    fn park(&self) {}
}

#[test]
fn a_thread_with_no_turn_is_an_empty_live_answer_not_an_error() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Stream);
    let (status, live) = get(&fixture.api, &format!("/projects/{}/live", fixture.project));
    assert_eq!(status, 200, "{live}");

    let thread = &live["threads"][0];
    assert_eq!(live["threads"].as_array().map(Vec::len), Some(1));
    assert_eq!(thread["id"], fixture.thread.as_str());
    assert_eq!(thread["captain"], fixture.captain.as_str());
    assert_eq!(thread["status"], "idle");
    assert_eq!(thread["open_asks"], 0);
    assert_eq!(thread["live"]["settled"], true);
    assert_eq!(thread["live"]["streaming"], false);
    assert_eq!(thread["live"]["text"], "");
    assert_eq!(thread["live"]["tools"].as_array().map(Vec::len), Some(0));
    assert_eq!(live["captains"][0]["status"], "idle");
}

#[test]
fn a_poll_sees_the_turn_while_it_runs_and_nothing_once_it_settles() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Stream);

    std::thread::scope(|scope| {
        let api = Arc::clone(&fixture.api);
        let path = format!("/projects/{}/threads/{}/messages", fixture.project, fixture.thread);
        let turn = scope.spawn(move || call(&api, "POST", &path, r#"{"text":"say half"}"#));

        let live = until(&fixture.api, &format!("/projects/{}/live", fixture.project), |live| {
            !live["threads"][0]["live"]["text"].as_str().unwrap_or_default().is_empty()
        });
        let thread = &live["threads"][0];
        assert_eq!(thread["live"]["text"], "half ");
        assert_eq!(thread["live"]["streaming"], true);
        assert_eq!(thread["live"]["settled"], false);
        assert_eq!(thread["live"]["has_pending_async_work"], false);
        assert_eq!(thread["live"]["context_percent"], 12.5);
        assert_eq!(thread["live"]["queued"], 1);
        assert_eq!(thread["status"], "working");
        assert_eq!(live["captains"][0]["status"], "working");

        fixture.release.store(true, Ordering::SeqCst);
        let (status, answer) = turn.join().unwrap();
        assert_eq!(status, 201, "{answer}");

        let live = until(&fixture.api, &format!("/projects/{}/live", fixture.project), |live| {
            live["threads"][0]["status"] == "idle"
        });
        assert_eq!(live["threads"][0]["live"]["settled"], true);
        assert_eq!(live["threads"][0]["live"]["text"], "");
        assert_eq!(live["threads"][0]["status"], "idle");
    });
}

#[test]
fn asks_are_listed_open_first_and_answered_by_the_ask_alone() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Ask);
    let asks_path = format!("/projects/{}/asks", fixture.project);

    let (status, empty) = get(&fixture.api, &asks_path);
    assert_eq!(status, 200);
    assert_eq!(empty["asks"].as_array().map(Vec::len), Some(0));
    assert_eq!(empty["open"], 0);

    let (status, answer) = std::thread::scope(|scope| {
        let api = Arc::clone(&fixture.api);
        let path = format!(
            "/projects/{}/threads/{}/messages",
            fixture.project, fixture.thread
        );
        let turn = scope.spawn(move || call(&api, "POST", &path, r#"{"text":"run echo hi"}"#));

        let listed = until(&fixture.api, &asks_path, |asks| asks["open"] == 1);
        let ask = &listed["asks"][0];
        assert_eq!(ask["thread"], fixture.thread.as_str());
        assert_eq!(ask["captain"], fixture.captain.as_str());
        assert_eq!(ask["title"], "Allow tool: bash");
        assert_eq!(ask["detail"], "Command: echo hi");
        assert_eq!(ask["options"], serde_json::json!(["Approve", "Deny"]));
        assert_eq!(ask["approval"], true);
        assert_eq!(ask["resolution"], "open");

        let live = until(&fixture.api, &format!("/projects/{}/live", fixture.project), |live| {
            live["threads"][0]["open_asks"] == 1
        });
        assert_eq!(
            live["threads"][0]["status"], "waiting",
            "an open ask is what the rail draws"
        );

        let ask_id = ask["id"].as_str().unwrap();
        let (status, answered) = call(
            &fixture.api,
            "POST",
            &format!("/projects/{}/asks/{ask_id}/answer", fixture.project),
            r#"{"answer":"Approve"}"#,
        );
        assert_eq!(status, 200, "{answered}");
        assert_eq!(answered["resolution"], "answered");
        assert_eq!(answered["answer"], "Approve");
        assert_eq!(
            fixture.answered.lock().unwrap().as_deref(),
            Some("Approve"),
            "the answer goes back through the engine port"
        );

        // A closed ask refuses a second answer; an ask nobody raised is not found.
        let (again, _) = call(
            &fixture.api,
            "POST",
            &format!("/projects/{}/asks/{ask_id}/answer", fixture.project),
            r#"{"answer":"Deny"}"#,
        );
        assert_eq!(again, 400);
        let (missing, _) = call(
            &fixture.api,
            "POST",
            &format!("/projects/{}/asks/nobody/answer", fixture.project),
            r#"{"answer":"Approve"}"#,
        );
        assert_eq!(missing, 404);
        // A body with neither field is refused before anything is answered.
        let (broken, _) = call(
            &fixture.api,
            "POST",
            &format!("/projects/{}/asks/{ask_id}/answer", fixture.project),
            "{}",
        );
        assert_eq!(broken, 400);

        turn.join().unwrap()
    });

    assert_eq!(status, 201, "{answer}");
    assert_eq!(answer["entries"][1]["parts"][0]["text"], "you said Approve");

    let (_, listed) = get(&fixture.api, &asks_path);
    assert_eq!(listed["open"], 0);
    let ask = &listed["asks"][0];
    assert_eq!(ask["resolution"], "answered");
    assert_eq!(ask["answer"], "Approve");
    assert_eq!(ask["thread"], fixture.thread.as_str());
}

#[test]
fn an_unknown_project_is_a_404_on_both_routes() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Stream);
    for path in ["/projects/nope/live", "/projects/nope/asks"] {
        let (status, body) = get(&fixture.api, path);
        assert_eq!(status, 404, "{body}");
    }
}
