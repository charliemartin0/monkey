//! The live turn and the asks over the route layer, with an engine whose events
//! the test controls: what a 100 ms poll sees while a turn runs, and what an ask
//! answer does when the ask is named without its thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey_app::ports::{
    AskDraft, AskKind, Cost, Engine, EngineError, EngineEvent, EngineState, Session, SessionRequest,
};
use monkey_app::{Live, ProjectStore, use_cases};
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
    root: String,
    root_thread: String,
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
    let roster = store.roster(project.id()).unwrap();
    let first = roster.first().expect("a project starts with a thread");
    let root = store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .expect("the store makes the root bot");
    let root_thread = store
        .threads()
        .unwrap()
        .into_iter()
        .find(|named| named.bot == *root.id())
        .expect("the root bot has a thread")
        .thread;
    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&store),
        Arc::new(SystemClock),
        None,
    ));
    let image = Arc::new(monkeyd::Images::new(store.root()));
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store,
        engine,
        omp: None,
        binding: None,
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches,
        image,
        github: Arc::new(monkeyd::github::GhCli::new()),
    });
    Fixture {
        api,
        project: project.id().as_str().to_string(),
        thread: first.thread.as_str().to_string(),
        captain: first.bot.as_str().to_string(),
        root: root.id().as_str().to_string(),
        root_thread: root_thread.as_str().to_string(),
        release,
        answered,
    }
}

fn call(api: &Api, method: &str, path: &str, body: &str) -> (u16, Value) {
    let response = api.handle(&Request {
        method: method.to_string(),
        path: path.to_string(),
        body: body.to_string(),
        authorization: None,
    });
    let value = serde_json::from_str(&response.text_of()).unwrap_or(Value::Null);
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
    Tools,
}

/// `seq 1 n`, as the engine reports it.
fn numbers(count: usize) -> String {
    (1..=count).map(|line| format!("{line}\n")).collect()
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
                    id: "msg-2".to_string(),
                    text: "half ".to_string(),
                }));
            }
            (Mode::Stream, 1) => {
                *step = 2;
                EngineEvent::Text {
                    id: "msg-2".to_string(),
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
                    title: "Which branch?".to_string(),
                    detail: Some("main or release".to_string()),
                    options: vec!["main".to_string(), "release".to_string()],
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
                    id: "msg-4".to_string(),
                    text: format!("you said {answer}"),
                }
            }
            (Mode::Ask, 2) => {
                *step = 3;
                EngineEvent::Settled
            }
            (Mode::Tools, 0) => {
                *step = 1;
                EngineEvent::Started
            }
            (Mode::Tools, 1) => {
                *step = 2;
                EngineEvent::ThinkingDelta {
                    id: "msg-2".to_string(),
                    text: "weighing ".to_string(),
                }
            }
            (Mode::Tools, 2) => {
                *step = 3;
                EngineEvent::Thinking {
                    id: "msg-2".to_string(),
                    text: "weighing it".to_string(),
                    duration_ms: Some(860),
                }
            }
            (Mode::Tools, 3) => {
                *step = 4;
                EngineEvent::ToolStarted {
                    call: "call_1".to_string(),
                    name: "bash".to_string(),
                    summary: "seq 1 40".to_string(),
                }
            }
            (Mode::Tools, 4) => {
                *step = 5;
                EngineEvent::ToolUpdate {
                    call: "call_1".to_string(),
                    output: numbers(10),
                }
            }
            (Mode::Tools, 5) => {
                *step = 6;
                EngineEvent::Tool {
                    call: "call_1".to_string(),
                    name: "bash".to_string(),
                    command: "seq 1 40".to_string(),
                    output: numbers(40),
                    is_error: false,
                    duration_ms: Some(700),
                    exit_code: Some(0),
                }
            }
            (Mode::Tools, 6) if !self.engine.release.load(Ordering::SeqCst) => {
                drop(step);
                std::thread::sleep(wait.min(Duration::from_millis(10)));
                return Ok(Some(EngineEvent::TextDelta {
                    id: "msg-6".to_string(),
                    text: "working ".to_string(),
                }));
            }
            (Mode::Tools, 6) => {
                *step = 7;
                EngineEvent::Text {
                    id: "msg-6".to_string(),
                    text: "all forty lines are there".to_string(),
                }
            }
            (Mode::Tools, 7) => {
                *step = 8;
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
    let (status, row) = get(
        &fixture.api,
        &format!("/bots/{}/threads/{}/live", fixture.captain, fixture.thread),
    );
    assert_eq!(status, 200);
    assert_eq!(row, *thread, "the endpoint is exactly one project row");
}

#[test]
fn legacy_rows_read_with_null_metrics_on_the_wire() {
    use std::io::Write;
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Stream);
    let transcript = tmp
        .path()
        .join("state")
        .join("projects")
        .join(&fixture.project)
        .join("threads")
        .join(&fixture.thread)
        .join("transcript.jsonl");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&transcript)
        .unwrap();
    writeln!(
        file,
        "{{\"id\":\"e0\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"captain\",\"parts\":[{{\"kind\":\"tool\",\"call\":\"c1\",\"name\":\"bash\",\"command\":\"ls\",\"output\":[\"a\"]}}]}}"
    )
    .unwrap();

    let (status, thread) = get(
        &fixture.api,
        &format!("/projects/{}/threads/{}", fixture.project, fixture.thread),
    );
    assert_eq!(status, 200, "{thread}");
    let entry = &thread["entries"][0];
    assert!(entry["duration_ms"].is_null(), "{entry}");
    let part = &entry["parts"][0];
    assert_eq!(part["kind"], "tool");
    assert!(part["duration_ms"].is_null(), "{part}");
    assert!(part["exit_code"].is_null(), "{part}");
    assert!(part["status"].is_null(), "{part}");
}

#[test]
fn a_projectless_root_thread_has_live_tool_and_settled_state() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Tools);
    let root = fixture.root.clone();
    let thread = fixture.root_thread.clone();
    let path = format!("/bots/{root}/threads/{thread}/live");
    let (status, initial) = get(&fixture.api, &path);
    assert_eq!(status, 200, "{initial}");
    assert_eq!(initial["id"], thread);
    assert_eq!(initial["bot"], root);
    assert_eq!(initial["status"], "idle");
    assert_eq!(initial["live"]["settled"], true);

    let api = Arc::clone(&fixture.api);
    let send_path = format!("/bots/{root}/threads/{thread}/messages");
    let turn =
        std::thread::spawn(move || call(&api, "POST", &send_path, r#"{"text":"count to forty"}"#));
    let streamed = until(&fixture.api, &path, |row| {
        row["live"]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
            && row["live"]["message_id"].is_string()
            && row["live"]["text"] == "working "
    });
    assert_eq!(streamed["status"], "working");
    let tool = &streamed["live"]["tools"][0];
    assert_eq!(tool["call"], "call_1");
    assert_eq!(tool["name"], "bash");
    assert_eq!(tool["summary"], "seq 1 40");
    assert_eq!(tool["lines"], 40);
    assert_eq!(tool["duration_ms"], 700);
    assert_eq!(tool["exit_code"], 0);
    assert_eq!(tool["status"], "ok");
    let blocks = streamed["live"]["thinking_blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "{streamed}");
    assert_eq!(blocks[0]["id"], "msg-2");
    assert_eq!(blocks[0]["text"], "weighing it");
    assert_eq!(blocks[0]["duration_ms"], 860);
    assert!(blocks[0]["started_at"].is_string(), "{}", blocks[0]);
    let message_id = streamed["live"]["message_id"]
        .as_str()
        .expect("streaming block has a message id")
        .to_string();

    fixture.release.store(true, Ordering::SeqCst);
    let (status, answer) = turn.join().unwrap();
    assert_eq!(status, 201, "{answer}");
    assert_eq!(answer["entries"][1]["id"], message_id);
    assert!(
        answer["entries"][1]["duration_ms"].as_u64().is_some(),
        "the settled answer carries its elapsed time: {answer}"
    );

    let settled = until(&fixture.api, &path, |row| {
        row["live"]["settled"] == true && row["status"] == "idle"
    });
    assert_eq!(settled["live"]["tools"].as_array().map(Vec::len), Some(0));
    assert_eq!(settled["live"]["message_id"], Value::Null);

    let (wrong_owner, _) = get(
        &fixture.api,
        &format!("/bots/{}/threads/{}/live", fixture.captain, thread),
    );
    assert_eq!(wrong_owner, 404);
    let (missing, _) = get(&fixture.api, "/bots/nope/threads/nope/live");
    assert_eq!(missing, 404);
}

#[test]
fn a_projectless_thread_live_row_reports_open_asks_as_waiting() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Ask);
    let path = format!(
        "/bots/{}/threads/{}/live",
        fixture.root, fixture.root_thread
    );
    let api = Arc::clone(&fixture.api);
    let send_path = format!(
        "/bots/{}/threads/{}/messages",
        fixture.root, fixture.root_thread
    );
    let turn =
        std::thread::spawn(move || call(&api, "POST", &send_path, r#"{"text":"run echo hi"}"#));
    let row = until(&fixture.api, &path, |row| row["open_asks"] == 1);
    assert_eq!(row["status"], "waiting");
    assert_eq!(row["live"]["settled"], false);
    fixture.answered.lock().unwrap().replace("main".to_string());
    assert_eq!(turn.join().unwrap().0, 201);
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
        let streamed = thread["live"]["message_id"]
            .as_str()
            .expect("the block names the message it is becoming")
            .to_string();
        assert!(
            streamed.starts_with("msg-2-"),
            "the id is the engine's name, made path-safe: {streamed}"
        );
        assert_eq!(thread["live"]["settled"], false);
        assert_eq!(thread["live"]["has_pending_async_work"], false);
        assert_eq!(thread["live"]["context_percent"], 12.5);
        assert_eq!(thread["live"]["queued"], 1);
        assert_eq!(thread["status"], "working");
        assert_eq!(live["captains"][0]["status"], "working");

        fixture.release.store(true, Ordering::SeqCst);
        let (status, answer) = turn.join().unwrap();
        assert_eq!(status, 201, "{answer}");
        assert_eq!(
            answer["entries"][1]["id"].as_str(),
            Some(streamed.as_str()),
            "one identity across the settle: the block became this entry"
        );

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
        assert_eq!(ask["title"], "Which branch?");
        assert_eq!(ask["detail"], "main or release");
        assert_eq!(ask["options"], serde_json::json!(["main", "release"]));
        assert!(ask.get("approval").is_none(), "asks carry no permission flag: {ask}");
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
            r#"{"answer":"main"}"#,
        );
        assert_eq!(status, 200, "{answered}");
        assert_eq!(answered["resolution"], "answered");
        assert_eq!(answered["answer"], "main");
        assert_eq!(
            fixture.answered.lock().unwrap().as_deref(),
            Some("main"),
            "the answer goes back through the engine port"
        );

        // A closed ask refuses a second answer; an ask nobody raised is not found.
        let (again, _) = call(
            &fixture.api,
            "POST",
            &format!("/projects/{}/asks/{ask_id}/answer", fixture.project),
            r#"{"answer":"release"}"#,
        );
        assert_eq!(again, 400);
        let (missing, _) = call(
            &fixture.api,
            "POST",
            &format!("/projects/{}/asks/nobody/answer", fixture.project),
            r#"{"answer":"main"}"#,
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
    assert_eq!(answer["entries"][1]["parts"][0]["text"], "you said main");

    let (_, listed) = get(&fixture.api, &asks_path);
    assert_eq!(listed["open"], 0);
    let ask = &listed["asks"][0];
    assert_eq!(ask["resolution"], "answered");
    assert_eq!(ask["answer"], "main");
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

#[test]
fn a_tool_call_is_clamped_on_the_poll_read_in_full_while_live_and_pointed_at_once_settled() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp, Mode::Tools);
    let project = fixture.project.clone();
    let thread = fixture.thread.clone();

    // The turn runs on its own thread so a failed reading here cannot hold the
    // test until the turn's deadline.
    let api = Arc::clone(&fixture.api);
    let path = format!("/projects/{project}/threads/{thread}/messages");
    let turn = std::thread::spawn(move || call(&api, "POST", &path, r#"{"text":"count to forty"}"#));
    {

        // The command has finished but the turn has not: the row is frozen with
        // its count, its tail is bounded, and its whole output is fetchable.
        let live = until(
            &fixture.api,
            &format!("/projects/{project}/live"),
            |live| live["threads"][0]["live"]["tools"][0]["done"] == true,
        );
        let view = &live["threads"][0]["live"];
        let tool = &view["tools"][0];
        assert_eq!(tool["call"], "call_1");
        assert_eq!(tool["call_id"], "call_1");
        assert_eq!(tool["name"], "bash");
        assert_eq!(tool["summary"], "seq 1 40");
        assert_eq!(tool["lines"], 40, "the count is the whole command's");
        assert_eq!(tool["duration_ms"], 700);
        assert_eq!(tool["exit_code"], 0);
        assert_eq!(tool["status"], "ok");
        assert_eq!(
            view["thinking_blocks"][0]["duration_ms"], 860,
            "the engine-reported thought duration rides the live work: {view}"
        );
        let tail = tool["tail"].as_str().unwrap();
        assert_eq!(tail.lines().count(), 20, "the tail is clamped: {tail}");
        assert_eq!(tail.lines().next(), Some("21"));
        assert_eq!(tail.lines().last(), Some("40"));

        let fetch = fixture.api.handle(&Request {
            method: "GET".to_string(),
            path: format!("/projects/{project}/threads/{thread}/tools/call_1"),
            body: String::new(),
            authorization: None,
        });
        assert_eq!(fetch.status, 200);
        assert_eq!(fetch.content_type, "text/plain; charset=utf-8");
        assert_eq!(fetch.text_of(), numbers(40), "the fetch is every line, not the tail");

        fixture.release.store(true, Ordering::SeqCst);
        let (status, answer) = turn.join().unwrap();
        assert_eq!(status, 201, "{answer}");

        // Settled: the store is the truth, and the fetch says where it went.
        let live = until(
            &fixture.api,
            &format!("/projects/{project}/live"),
            |live| live["threads"][0]["live"]["settled"] == true,
        );
        assert_eq!(
            live["threads"][0]["live"]["tools"]
                .as_array()
                .map(Vec::len),
            Some(0),
            "nothing is left live"
        );

        let (status, gone) = get(
            &fixture.api,
            &format!("/projects/{project}/threads/{thread}/tools/call_1"),
        );
        assert_eq!(status, 410, "{gone}");
        assert_eq!(gone["settled"], true);
        let row = gone["entry"].as_str().expect("a pointer to the row");
        assert_eq!(gone["transcript"], format!("/projects/{project}/threads/{thread}"));

        let (status, transcript) = get(
            &fixture.api,
            &format!("/projects/{project}/threads/{thread}"),
        );
        assert_eq!(status, 200);
        let entries = transcript["entries"].as_array().unwrap();
        let found = entries
            .iter()
            .find(|entry| entry["id"] == row)
            .expect("the pointer names an entry of the transcript");
        let part = &found["parts"][0];
        assert_eq!(part["kind"], "tool");
        assert_eq!(part["call"], "call_1");
        assert_eq!(part["command"], "seq 1 40");
        assert_eq!(part["done"], true);
        assert_eq!(part["duration_ms"], 700);
        assert_eq!(part["exit_code"], 0);
        assert_eq!(part["status"], "ok");
        let lines: Vec<&str> = part["output"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect();
        assert_eq!(lines.len(), 40, "the transcript holds every line");
        assert_eq!(lines[39], "40");

        // An unknown call is not found, whichever side of a settle it is on.
        let (unknown, _) = get(
            &fixture.api,
            &format!("/projects/{project}/threads/{thread}/tools/nobody"),
        );
        assert_eq!(unknown, 404);
        let (no_thread, _) = get(
            &fixture.api,
            &format!("/projects/{project}/threads/nope/tools/call_1"),
        );
        assert_eq!(no_thread, 404);
    }
}
