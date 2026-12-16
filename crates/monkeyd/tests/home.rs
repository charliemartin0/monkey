//! `/home`, end to end over the route layer: three bands, the root bot's line,
//! and an ask answered in place through the global answer route.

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
use serde_json::{Value, json};
use tempfile::TempDir;

/// An engine that asks once per turn and waits for the answer, as a real one
/// does on a permission request.
struct AskingEngine {
    script: Arc<Script>,
}

#[derive(Default)]
struct Script {
    step: Mutex<usize>,
    answered: Mutex<Option<String>>,
    declined: AtomicBool,
}

impl Engine for AskingEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Ok(Arc::new(AskingTurn {
            script: Arc::clone(&self.script),
        }))
    }
}

struct AskingTurn {
    script: Arc<Script>,
}

impl Session for AskingTurn {
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        Ok(())
    }

    fn next(&self, wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        let mut step = self.script.step.lock().unwrap();
        match *step {
            0 => {
                *step = 1;
                Ok(Some(EngineEvent::Ask(AskDraft {
                    id: Id::parse("ask-1").unwrap(),
                    kind: AskKind::Select,
                    title: "Allow tool: bash".into(),
                    detail: Some("Command: echo hi".into()),
                    options: vec!["Approve".into(), "Deny".into()],
                    approval: true,
                })))
            }
            1 => match self.script.answered.lock().unwrap().clone() {
                Some(answer) => {
                    *step = 2;
                    Ok(Some(EngineEvent::Text {
                        id: "msg-2".into(),
                        text: format!("you said {answer}"),
                    }))
                }
                None => {
                    drop(step);
                    std::thread::sleep(wait.min(Duration::from_millis(5)));
                    Ok(None)
                }
            },
            2 => {
                *step = 3;
                Ok(Some(EngineEvent::Settled))
            }
            _ => {
                drop(step);
                std::thread::sleep(wait.min(Duration::from_millis(5)));
                Ok(None)
            }
        }
    }

    fn answer(&self, _ask: &Id, value: &str) -> Result<(), EngineError> {
        *self.script.answered.lock().unwrap() = Some(value.to_string());
        Ok(())
    }

    fn decline(&self, _ask: &Id) -> Result<(), EngineError> {
        self.script.declined.store(true, Ordering::SeqCst);
        *self.script.answered.lock().unwrap() = Some("Deny".to_string());
        Ok(())
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(Some(Cost {
            usd: 0.001,
            tokens: 1_000,
            context_percent: Some(1.0),
        }))
    }

    fn state(&self) -> Result<EngineState, EngineError> {
        Ok(EngineState {
            streaming: false,
            settled: false,
            pending_async: false,
            context_percent: Some(1.0),
            queued: 0,
        })
    }

    fn park(&self) {}
}

struct Fixture {
    api: Arc<Api>,
    project: String,
    bot: String,
    thread: String,
    root: String,
    root_thread: String,
    script: Arc<Script>,
}

fn fixture(tmp: &TempDir) -> Fixture {
    let folder = tmp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();

    let store = Arc::new(FsStore::open(tmp.path().join("state")).unwrap());
    let project =
        use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap()).unwrap();
    let first = store.roster(project.id()).unwrap().remove(0);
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
        .find(|named| &named.bot == root.id())
        .expect("the root bot has a thread")
        .thread;

    let script = Arc::new(Script::default());
    let engine: Arc<dyn Engine> = Arc::new(AskingEngine {
        script: Arc::clone(&script),
    });
    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&store),
        Arc::new(SystemClock),
        None,
    ));
    let image = Arc::new(monkeyd::Images::new(store.root()));
    let api = Arc::new(Api {
        store,
        engine,
        omp: None,
        binding: None,
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches,
        image,
    });
    Fixture {
        api,
        project: project.id().as_str().to_string(),
        bot: first.bot.as_str().to_string(),
        thread: first.thread.as_str().to_string(),
        root: root.id().as_str().to_string(),
        root_thread: root_thread.as_str().to_string(),
        script,
    }
}

#[test]
fn mission_home_reuses_asks_and_suppresses_work_in_flight() {
    use monkey_app::Clock;
    use monkey_domain::{Ask, Dispatch, DispatchEngine, Issue};

    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let store = &*f.api.store;
    let project = Id::parse(&f.project).unwrap();
    let root = Id::parse(&f.root).unwrap();
    let root_thread = Id::parse(&f.root_thread).unwrap();
    let issue_id = Id::parse("mission-issue").unwrap();
    let mut issue = Issue::new(issue_id.clone(), root.clone(), "Fix build", "").unwrap();
    issue
        .link_pull_request("https://github.com/example/repo/pull/1")
        .unwrap();
    let ask = Ask::new(
        Id::parse("poll-ask").unwrap(),
        SystemClock.now(),
        "CI failed",
        Some("watch:check:example/repo:1:build".into()),
        vec!["Action it".into(), "Leave it".into()],
        false,
    )
    .unwrap();
    store.save_ask(&root, &root_thread, &ask).unwrap();
    issue
        .notice("check:example/repo:1:build", ask.id().clone())
        .unwrap();
    store.save_issue(&project, &issue).unwrap();
    let first = get(&f.api, "/home");
    let second = get(&f.api, "/home");
    assert_eq!(first["suggestions"].as_array().unwrap().len(), 2);
    assert_eq!(second["suggestions"], first["suggestions"]);
    assert_eq!(store.asks(&root, &root_thread).unwrap().len(), 2);
    assert_eq!(first["suggestions"][1]["ask"]["id"], "poll-ask");

    let mut dispatch = Dispatch::start(
        Id::parse("dispatch-test").unwrap(),
        Id::parse(&f.bot).unwrap(),
        None,
        Some(project.clone()),
        "Fix",
        SystemClock.now(),
    )
    .unwrap();
    dispatch.tie(issue_id).unwrap();
    dispatch
        .begin(DispatchEngine::new("session").unwrap())
        .unwrap();
    store.save_dispatch(&dispatch).unwrap();
    let working = get(&f.api, "/home");
    assert_eq!(
        working["projects"][0]["issues"][0]["dispatch_running"],
        true
    );
    assert_eq!(working["suggestions"].as_array().unwrap().len(), 1);
    assert_eq!(working["suggestions"][0]["kind"], "failing_check");
    let (status, answer) = call(&f.api, "POST", "/asks/poll-ask/answer", r#"{"answer":"Leave it"}"#);
    assert_eq!(status, 200, "{answer}");
    assert!(get(&f.api, "/home")["suggestions"].as_array().unwrap().is_empty());
}

#[test]
fn project_create_rejects_ambiguous_and_overlapping_inputs() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let root = tmp.path().join("demo");
    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    for body in [
        json!({"folder": root, "repo": "example/repo"}),
        json!({"repo": "../repo"}),
        json!({"folder": nested}),
        json!({"folder": "relative"}),
    ] {
        let (status, _) = call(&f.api, "POST", "/projects", &body.to_string());
        assert_ne!(status, 201, "{body}");
    }
}

fn call(api: &Api, method: &str, path: &str, body: &str) -> (u16, Value) {
    let response = api.handle(&Request {
        method: method.to_string(),
        path: path.to_string(),
        body: body.to_string(),
    });
    let value = serde_json::from_str(&response.text_of()).unwrap_or(Value::Null);
    (value_status(response.status, &value), value)
}

fn value_status(status: u16, _value: &Value) -> u16 {
    status
}

fn get(api: &Api, path: &str) -> Value {
    let (status, value) = call(api, "GET", path, "");
    assert_eq!(status, 200, "{path}: {value}");
    value
}

/// Polls home until `done` holds, so a test never races the turn it started.
fn until(api: &Api, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let home = get(api, "/home");
        if done(&home) {
            return home;
        }
        assert!(Instant::now() < deadline, "home never said it: {home}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn home_serves_three_bands_and_answers_an_ask_in_place() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp);
    let home = get(&fixture.api, "/home");

    // Band one: the root bot's own line.
    assert_eq!(home["root"]["bot"], fixture.root.as_str());
    assert!(home["root"]["catch_up"].is_string());
    assert!(home["root"]["updated_at"].is_string());

    // Band two is empty until something needs the person.
    assert!(home["needs"]["asks"].as_array().unwrap().is_empty());
    assert!(home["needs"]["proposals"].as_array().unwrap().is_empty());

    // Band three: the root bot's conversation first, the project's bot next.
    let threads = home["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 2, "{threads:?}");
    assert_eq!(threads[0]["id"], fixture.root_thread.as_str());
    assert_eq!(threads[0]["bot_kind"], "root");
    assert_eq!(threads[0]["project"], Value::Null);
    assert_eq!(threads[1]["id"], fixture.thread.as_str());
    assert_eq!(threads[1]["bot_kind"], "project");
    assert_eq!(threads[1]["project"], fixture.project.as_str());

    // What changed: the project's bot has its own catch-up.
    let bots = home["changed"]["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 1, "{bots:?}");
    assert_eq!(bots[0]["bot"], fixture.bot.as_str());
    assert_eq!(bots[0]["kind"], "project");
    assert!(home["changed"]["dispatches"].as_array().unwrap().is_empty());
    assert!(home["changed"]["plans"].as_array().unwrap().is_empty());

    // The bot routes: the root bot leads, and its own thread is reachable
    // without a project in the URL.
    let bots = get(&fixture.api, "/bots");
    let listed = bots["bots"].as_array().unwrap();
    assert_eq!(listed[0]["id"], fixture.root.as_str());
    assert_eq!(listed[0]["kind"], "root");
    assert_eq!(listed[1]["id"], fixture.bot.as_str());
    let root = get(&fixture.api, &format!("/bots/{}", fixture.root));
    assert_eq!(root["threads"][0]["id"], fixture.root_thread.as_str());
    assert!(
        root["charter"]
            .as_str()
            .unwrap_or_default()
            .contains("Monkey")
    );

    // A plan waiting for approval is a line under what changed.
    let (status, plan) = call(
        &fixture.api,
        "POST",
        &format!("/projects/{}/plans", fixture.project),
        &json!({ "title": "Ship the bots", "markdown": "# Plan\n\nOne step.\n" }).to_string(),
    );
    assert_eq!(status, 201, "{plan}");
    let home = get(&fixture.api, "/home");
    assert_eq!(
        home["changed"]["plans"][0]["title"], "Ship the bots",
        "a plan with an open gate is on home"
    );
    assert_eq!(home["changed"]["plans"][0]["gate"], "open");
    // The row names its owner, so the window attributes the gate to a
    // conversation instead of inferring one.
    assert_eq!(home["changed"]["plans"][0]["bot"], fixture.bot.as_str());
    assert_eq!(home["changed"]["plans"][0]["thread"], fixture.thread.as_str());

    // A turn on the root bot's own thread: it asks mid-turn, home carries the ask
    // with where it lives, and the answer goes back through the global route.
    let api = Arc::clone(&fixture.api);
    let root = fixture.root.clone();
    let root_thread = fixture.root_thread.clone();
    let turn = std::thread::spawn(move || {
        api.handle(&Request {
            method: "POST".to_string(),
            path: format!("/bots/{root}/threads/{root_thread}/messages"),
            body: json!({ "text": "run echo hi" }).to_string(),
        })
    });

    let home = until(&fixture.api, |home| {
        !home["needs"]["asks"].as_array().unwrap().is_empty()
    });
    let ask = &home["needs"]["asks"][0];
    assert_eq!(ask["title"], "Allow tool: bash");
    assert_eq!(ask["bot"], fixture.root.as_str());
    assert_eq!(
        ask["project"],
        Value::Null,
        "the root bot's ask has no project"
    );
    assert_eq!(ask["thread"], fixture.root_thread.as_str());
    assert_eq!(ask["resolution"], "open");
    assert_eq!(
        home["threads"][0]["status"], "waiting",
        "the root bot's thread is blocked on it"
    );
    assert_eq!(home["threads"][0]["open_asks"], 1);

    let ask_id = ask["id"].as_str().unwrap().to_string();
    let (status, answered) = call(
        &fixture.api,
        "POST",
        &format!("/asks/{ask_id}/answer"),
        &json!({ "answer": "Approve" }).to_string(),
    );
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["answer"], "Approve");
    let response = turn.join().unwrap();
    assert_eq!(response.status, 201, "{}", response.text_of());

    let home = until(&fixture.api, |home| {
        home["needs"]["asks"].as_array().unwrap().is_empty()
    });
    assert_eq!(home["threads"][0]["open_asks"], 0);
    assert!(
        home["threads"][0]["last"].is_null(),
        "home does not expose the previous transcript"
    );
    assert!(
        !home["root"]["catch_up"]
            .as_str()
            .unwrap()
            .contains("you said Approve")
    );

    // The turn's cost and entries are the thread's, and the store is the truth.
    let transcript = get(
        &fixture.api,
        &format!("/bots/{}/threads/{}", fixture.root, fixture.root_thread),
    );
    assert_eq!(transcript["entries"].as_array().unwrap().len(), 2);
    assert_eq!(transcript["cost"]["tokens"], 1_000);
    assert!(fixture.script.answered.lock().unwrap().is_some());
}

#[test]
fn a_project_turn_changed_its_bots_catch_up_and_home_keeps_its_old_keys() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp);

    // The turn asks mid-way, as a real engine does; answer it in place.
    let api = Arc::clone(&fixture.api);
    let project = fixture.project.clone();
    let thread = fixture.thread.clone();
    let turn = std::thread::spawn(move || {
        api.handle(&Request {
            method: "POST".to_string(),
            path: format!("/projects/{project}/threads/{thread}/messages"),
            body: json!({ "text": "hello" }).to_string(),
        })
    });
    let home = until(&fixture.api, |home| {
        !home["needs"]["asks"].as_array().unwrap().is_empty()
    });
    let ask = home["needs"]["asks"][0]["id"].as_str().unwrap().to_string();
    let (status, _) = call(
        &fixture.api,
        "POST",
        &format!("/asks/{ask}/answer"),
        &json!({ "answer": "Approve" }).to_string(),
    );
    assert_eq!(status, 200);
    let response = turn.join().unwrap();
    assert_eq!(response.status, 201, "{}", response.text_of());

    let home = get(&fixture.api, "/home");
    let bots = home["changed"]["bots"].as_array().unwrap();
    let line = bots[0]["catch_up"].as_str().unwrap_or_default();
    assert!(line.contains("2 new entries"), "{line}");
    assert!(
        line.contains("you said Approve"),
        "the catch-up names the newest entry, not the person's first one: {line}"
    );

    // The project route keeps the keys the window reads: `captains`, `thread`,
    // and the entries nested under a captain.
    let project = get(&fixture.api, &format!("/projects/{}", fixture.project));
    assert_eq!(project["captains"].as_array().unwrap().len(), 1);
    assert_eq!(project["captains"][0]["id"], fixture.bot.as_str());
    assert_eq!(project["thread"], fixture.thread.as_str());
    let entries = project["captains"][0]["threads"][0]["entries"]
        .as_array()
        .unwrap();
    assert_eq!(entries.len(), 2);

    // And `/live` still names its captains, now bots.
    let live = get(&fixture.api, &format!("/projects/{}/live", fixture.project));
    assert_eq!(live["captains"][0]["id"], fixture.bot.as_str());
    assert_eq!(live["threads"][0]["captain"], fixture.bot.as_str());
    assert_eq!(live["threads"][0]["bot"], fixture.bot.as_str());
}

#[test]
fn home_never_says_nothing_changed_over_a_changed_band_with_rows() {
    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp);

    // A fresh home has nothing to report: the line may say so, and no row under
    // it may repeat the claim — a band that lists stillness is the same
    // disagreement from the other side.
    let home = get(&fixture.api, "/home");
    assert_eq!(
        home["root"]["catch_up"].as_str().unwrap_or_default().trim(),
        use_cases::NOTHING_CHANGED
    );
    for bot in home["changed"]["bots"].as_array().unwrap() {
        assert_eq!(
            bot["catch_up"], "",
            "a bot with no news is not a row: {bot}"
        );
    }

    // A plan at its gate is a row under the summary, so the summary has to name
    // it: the root's line is its own catch-up, rewritten only when one of its
    // own turns settles, and this read composes the band afresh.
    let (status, plan) = call(
        &fixture.api,
        "POST",
        &format!("/projects/{}/plans", fixture.project),
        &json!({ "title": "Ship the bots", "markdown": "# Plan\n\nOne step.\n" }).to_string(),
    );
    assert_eq!(status, 201, "{plan}");
    let home = get(&fixture.api, "/home");
    assert_eq!(home["changed"]["plans"].as_array().unwrap().len(), 1);
    let line = home["root"]["catch_up"].as_str().unwrap_or_default();
    assert!(
        !line.contains("Nothing has changed"),
        "the summary disagrees with its own list: {line}"
    );
    assert!(line.contains("1 plan at a gate"), "{line}");
}

#[test]
fn a_plan_row_with_no_owner_to_name_comes_back_null() {
    use monkey_app::Clock;
    use monkey_domain::{Bot, BotKind, Project};

    let tmp = TempDir::new().unwrap();
    let fixture = fixture(&tmp);
    let store = &*fixture.api.store;

    // A project whose bot has never spoken: the bot exists, and no thread is
    // filed under the project. A gate there has no conversation to belong to, so
    // the row names nobody rather than the nearest thread it can find.
    let bot = Bot::start(
        Id::parse("01m9silentbot").unwrap(),
        "silent",
        BotKind::Project,
        "Keeps a folder that has no conversation yet.",
    )
    .unwrap();
    store.save_bot(&bot).unwrap();
    let project = Project::start(
        Id::parse("01m9silentprj").unwrap(),
        "silent",
        vec!["/home/otter/silent".to_string()],
        SystemClock.now(),
        vec![bot.id().clone()],
    )
    .unwrap();
    store.save_project(&project).unwrap();
    let (status, plan) = call(
        &fixture.api,
        "POST",
        "/projects/01m9silentprj/plans",
        &json!({ "title": "A gate nothing speaks for", "markdown": "# Plan\n" }).to_string(),
    );
    assert_eq!(status, 201, "{plan}");

    let home = get(&fixture.api, "/home");
    let row = home["changed"]["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["project"] == "01m9silentprj")
        .expect("the plan at its gate is a row")
        .clone();
    assert_eq!(row["title"], "A gate nothing speaks for");
    assert_eq!(row["gate"], "open");
    assert_eq!(row["bot"], Value::Null, "no owner is named, and none is guessed");
    assert_eq!(row["thread"], Value::Null);
}
