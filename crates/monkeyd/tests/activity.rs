//! `GET /activity`: one cheap, read-only snapshot over fixture state: an empty
//! daemon, then populated threads, works in flight, dispatches, asks, pending
//! child questions, routine records and completed issues.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use monkey_app::ports::{Engine, EngineError, EngineEvent, Session, SessionRequest};
use monkey_app::{Clock, EngineKind, EngineStatus, Live, ProjectStore, use_cases};
use monkey_domain::{
    Ask, Dispatch, DispatchEngine, DispatchResult, DispatchState, Entry, Id, IssueStatus, Role,
    Timestamp,
};
use monkey_fs::FsStore;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::engine::{EngineRegistry, Probe};
use monkeyd::http::Request;
use serde_json::{Value, json};
use tempfile::TempDir;

/// No turn runs through the engine in these fixtures.
struct QuietEngine;

impl Engine for QuietEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Err(EngineError::Unconfigured(
            "a snapshot reads state, it starts no turn".to_string(),
        ))
    }
}

struct Fixture {
    api: Arc<Api>,
    project: String,
    project_bot: String,
    project_thread: String,
    root: String,
    root_thread: String,
    live: Arc<Live>,
    probe_calls: Arc<AtomicUsize>,
}

fn fixture(tmp: &TempDir, with_project: bool) -> Fixture {
    let store_root = tmp.path().join("state");
    let store = Arc::new(FsStore::open(&store_root).unwrap());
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
    let (project, project_bot, project_thread) = if with_project {
        let folder = tmp.path().join("demo");
        std::fs::create_dir_all(&folder).unwrap();
        let project =
            use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap()).unwrap();
        let first = store.roster(project.id()).unwrap().remove(0);
        (
            project.id().as_str().to_string(),
            first.bot.as_str().to_string(),
            first.thread.as_str().to_string(),
        )
    } else {
        (String::new(), String::new(), String::new())
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&store),
        Arc::clone(&clock),
        None,
    ));
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&probe_calls);
    let registry = EngineRegistry::with_probe(store.root(), Duration::from_secs(60), move |kind| {
        calls.fetch_add(1, Ordering::SeqCst);
        Probe {
            status: if kind == EngineKind::Omp {
                EngineStatus::Ok
            } else {
                EngineStatus::MissingBinary
            },
            version: (kind == EngineKind::Omp).then(|| "omp/19.6.1".to_string()),
            detail: None,
        }
    });
    dispatches.bind_engines(Arc::new(registry));
    let live = Arc::new(Live::new());
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store: Arc::clone(&store),
        engine: Arc::new(QuietEngine) as Arc<dyn Engine>,
        omp: None,
        binding: None,
        clock,
        live: Arc::clone(&live),
        dispatches,
        image: Arc::new(monkeyd::Images::new(&store_root)),
        github: Arc::new(monkeyd::github::GhCli::new()),
    });
    Fixture {
        api,
        project,
        project_bot,
        project_thread,
        root: root.id().as_str().to_string(),
        root_thread: root_thread.as_str().to_string(),
        live,
        probe_calls,
    }
}

fn get(api: &Api, path: &str) -> Value {
    let response = api.handle(&Request {
        method: "GET".to_string(),
        path: path.to_string(),
        body: String::new(),
        authorization: None,
    });
    assert_eq!(response.status, 200, "{path}: {}", response.text_of());
    serde_json::from_str(&response.text_of()).unwrap()
}

#[test]
fn empty_daemon_serves_a_well_formed_snapshot() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, false);
    let activity = get(&f.api, "/activity");

    assert_eq!(activity["snapshot_version"], json!(1));
    assert!(activity["generated_at"].is_string());

    let health = &activity["health"];
    assert_eq!(health["version"], json!(env!("CARGO_PKG_VERSION")));
    assert!(health["uptime_ms"].is_u64(), "{health}");
    assert!(health["started_at"].is_string(), "{health}");
    assert_eq!(health["live_turns"], json!(0));
    let engine = &health["engine"];
    assert!(engine["selected"].is_null(), "{engine}");
    assert_eq!(engine["managed"], json!(false));
    assert_eq!(engine["omp_version_status"], json!("unchecked"));
    assert_eq!(engine["probe_ttl_secs"], json!(60));
    let states = engine["states"].as_array().unwrap();
    assert_eq!(states.len(), 4, "{states:?}");
    assert_eq!(states[0]["kind"], json!("omp"));
    assert_eq!(states[0]["status"], json!("ok"));
    assert_eq!(states[0]["version"], json!("omp/19.6.1"));
    assert_eq!(states[0]["selected"], json!(false));
    assert_eq!(states[1]["status"], json!("missing_binary"));

    let bots = activity["roster"]["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 1, "{bots:?}");
    assert_eq!(bots[0]["id"], json!(f.root));
    assert_eq!(bots[0]["kind"], json!("root"));
    assert_eq!(bots[0]["is_root"], json!(true));
    let threads = bots[0]["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1, "{threads:?}");
    assert_eq!(threads[0]["id"], json!(f.root_thread));
    assert_eq!(threads[0]["project"], Value::Null);
    assert_eq!(threads[0]["status"], json!("idle"));
    assert_eq!(threads[0]["open_asks"], json!(0));
    assert_eq!(threads[0]["unread"], json!(false));
    assert_eq!(threads[0]["unread_count"], json!(0));

    assert!(activity["works"].as_array().unwrap().is_empty());
    assert_eq!(activity["dispatches"]["per_bot_limit"], json!(25));
    let dispatch_bots = activity["dispatches"]["bots"].as_array().unwrap();
    assert_eq!(dispatch_bots.len(), 1, "{dispatch_bots:?}");
    assert_eq!(dispatch_bots[0]["bot"], json!(f.root));
    assert_eq!(dispatch_bots[0]["total"], json!(0));
    assert!(dispatch_bots[0]["active"].as_array().unwrap().is_empty());
    assert!(dispatch_bots[0]["recent"].as_array().unwrap().is_empty());

    assert!(activity["questions"]["pending_child_questions"].as_array().unwrap().is_empty());
    assert!(activity["questions"]["open_escalations"].as_array().unwrap().is_empty());
    assert!(activity["asks"]["open"].as_array().unwrap().is_empty());
    assert_eq!(activity["routines"]["run_history_stored"], json!(false));
    assert!(activity["routines"]["note"].is_string());
    assert!(activity["routines"]["routines"].as_array().unwrap().is_empty());
    assert!(activity["routines"]["recent_wakes"].as_array().unwrap().is_empty());
    assert!(activity["recently_completed"].as_array().unwrap().is_empty());

    assert_eq!(
        f.probe_calls.load(Ordering::SeqCst),
        4,
        "one probe per engine kind on the first poll"
    );
    let again = get(&f.api, "/activity");
    assert_eq!(again["snapshot_version"], json!(1));
    assert_eq!(
        f.probe_calls.load(Ordering::SeqCst),
        4,
        "the second poll reads the cached probes instead of probing again"
    );
}

#[test]
fn populated_snapshot_carries_every_section_and_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, true);
    let store = Arc::clone(&f.api.store);
    let project_id = Id::parse(&f.project).unwrap();
    let project_bot = Id::parse(&f.project_bot).unwrap();
    let project_thread = Id::parse(&f.project_thread).unwrap();
    let root_id = Id::parse(&f.root).unwrap();
    let root_thread = Id::parse(&f.root_thread).unwrap();
    let at = Timestamp::from_millis(1_700_000_000_000);

    // An unread person entry in the project thread.
    let unread_before = store
        .thread_unread(&project_bot, &project_thread)
        .unwrap()
        .unread_count;
    let person = Entry::new(
        Id::parse("entry-person").unwrap(),
        at,
        Role::Person,
        "please look at this",
    )
    .unwrap();
    store.append_entry(&project_bot, &project_thread, &person).unwrap();

    // A conversation turn in flight with text, a thinking block and a tool.
    f.live.begin(&project_bot, &project_thread, at);
    f.live.observe(&project_bot, &project_thread, &EngineEvent::Started, at);
    f.live.observe(
        &project_bot,
        &project_thread,
        &EngineEvent::TextDelta {
            id: "m1".into(),
            text: "working on it".into(),
        },
        at,
    );
    f.live.observe(
        &project_bot,
        &project_thread,
        &EngineEvent::Thinking {
            id: "m1".into(),
            text: "considering the options".into(),
            duration_ms: Some(1_200),
        },
        at,
    );
    f.live.observe(
        &project_bot,
        &project_thread,
        &EngineEvent::ToolStarted {
            call: "call-1".into(),
            name: "bash".into(),
            summary: "list files".into(),
        },
        at,
    );
    f.live.observe(
        &project_bot,
        &project_thread,
        &EngineEvent::Tool {
            call: "call-1".into(),
            name: "bash".into(),
            command: "ls".into(),
            output: "Cargo.toml".into(),
            is_error: false,
            duration_ms: Some(40),
            exit_code: Some(0),
        },
        at,
    );

    // One dispatch running, one settled with a result, one failed.
    let active_id = Id::parse("dispatch-active").unwrap();
    let mut active = Dispatch::start(
        active_id.clone(),
        project_bot.clone(),
        Some(project_thread.clone()),
        Some(project_id.clone()),
        "inspect the repository",
        at,
    )
    .unwrap();
    active
        .begin(DispatchEngine::new("session-active").unwrap())
        .unwrap();
    store.save_dispatch(&active).unwrap();
    f.live.begin_work(&project_bot, &project_thread, &active_id, at);
    f.live.observe_work(
        &project_bot,
        &project_thread,
        &active_id,
        &EngineEvent::TextDelta {
            id: "d1".into(),
            text: "reading files".into(),
        },
        at,
    );
    f.live.observe_work(
        &project_bot,
        &project_thread,
        &active_id,
        &EngineEvent::ToolStarted {
            call: "call-2".into(),
            name: "read".into(),
            summary: "read main.rs".into(),
        },
        at,
    );

    let done_result = DispatchResult::new(
        "wrote notes\nmore detail follows",
        vec!["notes.txt".into()],
        vec!["one finding".into()],
        Vec::new(),
        None,
    )
    .unwrap();
    let done = Dispatch::restore(
        Id::parse("dispatch-done").unwrap(),
        project_bot.clone(),
        Some(project_thread.clone()),
        Some(project_id.clone()),
        "write notes",
        DispatchState::Settled,
        Timestamp::from_millis(at.millis() + 1_000),
        None,
        Some("omp/task/done".into()),
        None,
        Some(0.25),
        Some(done_result),
        None,
    )
    .unwrap()
    .with_duration_ms(Some(4_200));
    store.save_dispatch(&done).unwrap();

    let failed = Dispatch::restore(
        Id::parse("dispatch-failed").unwrap(),
        project_bot.clone(),
        Some(project_thread.clone()),
        Some(project_id.clone()),
        "do the thing",
        DispatchState::Failed,
        Timestamp::from_millis(at.millis() + 2_000),
        None,
        None,
        None,
        None,
        None,
        Some("the engine stopped".into()),
    )
    .unwrap();
    store.save_dispatch(&failed).unwrap();

    // Open person ask, an answered ask (not open), and an open escalation.
    let open_ask = Ask::new(
        Id::parse("ask-open").unwrap(),
        at,
        "Ship it now?",
        Some("details".into()),
        vec!["Yes".into(), "No".into()],
    )
    .unwrap();
    store.save_ask(&root_id, &root_thread, &open_ask).unwrap();
    let mut answered = Ask::new(
        Id::parse("ask-answered").unwrap(),
        at,
        "Older question?",
        None,
        Vec::new(),
    )
    .unwrap();
    answered.answer("Yes", at).unwrap();
    store.save_ask(&root_id, &root_thread, &answered).unwrap();
    let escalation = Ask::new(
        Id::parse("child-escalation-abc").unwrap(),
        at,
        "The child is stuck",
        Some("needs a person".into()),
        Vec::new(),
    )
    .unwrap();
    store.save_ask(&root_id, &root_thread, &escalation).unwrap();

    // A pending child question: a parent-visible report carrying a typed question.
    let question = "Should I delete the tests?".to_string();
    let child_result = DispatchResult::new(
        "blocked on a question",
        Vec::new(),
        Vec::new(),
        vec![question.clone()],
        None,
    )
    .unwrap();
    let child_dispatch = Dispatch::restore(
        Id::parse("child-dispatch").unwrap(),
        project_bot.clone(),
        Some(project_thread.clone()),
        Some(project_id.clone()),
        "clean up",
        DispatchState::Settled,
        at,
        None,
        None,
        None,
        None,
        Some(child_result.clone()),
        None,
    )
    .unwrap();
    store.save_dispatch(&child_dispatch).unwrap();
    let report = Entry::new(
        Id::parse("child-report").unwrap(),
        at,
        Role::Routine,
        "dispatch report",
    )
    .unwrap()
    .with_work(Some(Id::parse("child-dispatch").unwrap()))
    .with_work_state(Some("settled".into()))
    .with_dispatch_result(Some(child_result));
    store.append_entry(&root_id, &root_thread, &report).unwrap();

    // A routine that has fired once, and a completed issue beside an open one.
    use_cases::add_routine(&*store, &f.project, "morning", 3_600, "read the notes").unwrap();
    let fired = use_cases::fire_due_routines(&*store, &SystemClock).unwrap();
    assert_eq!(fired.len(), 1);
    let done_issue = use_cases::create_issue(
        &*store,
        &SystemClock,
        &f.project,
        &f.project_bot,
        "Done thing",
        "description",
    )
    .unwrap();
    use_cases::set_issue_status(
        &*store,
        &SystemClock,
        &f.project,
        done_issue.id().as_str(),
        IssueStatus::Done,
    )
    .unwrap();
    let open_issue = use_cases::create_issue(
        &*store,
        &SystemClock,
        &f.project,
        &f.project_bot,
        "Unassigned thing",
        "",
    )
    .unwrap();
    assert!(open_issue.status().is_open());
    let asks_before = store.asks(&root_id, &root_thread).unwrap().len();
    let expected_unread = store
        .thread_unread(&project_bot, &project_thread)
        .unwrap()
        .unread_count;
    assert!(expected_unread > unread_before);

    let activity = get(&f.api, "/activity");

    // Roster: both bots, the project thread working with its unread count.
    let bots = activity["roster"]["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 2, "{bots:?}");
    assert_eq!(bots[0]["id"], json!(f.root));
    assert_eq!(bots[0]["kind"], json!("root"));
    assert_eq!(bots[1]["id"], json!(f.project_bot));
    assert_eq!(bots[1]["kind"], json!("project"));
    let threads = bots[1]["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1, "{threads:?}");
    assert_eq!(threads[0]["id"], json!(f.project_thread));
    assert_eq!(threads[0]["project"], json!(f.project));
    assert_eq!(threads[0]["status"], json!("working"));
    assert_eq!(threads[0]["unread"], json!(true));
    assert_eq!(threads[0]["unread_count"], json!(expected_unread));

    // Works: the conversation turn and the dispatch work, with live progress.
    let works = activity["works"].as_array().unwrap();
    assert_eq!(works.len(), 2, "{works:?}");
    let conversation = works
        .iter()
        .find(|work| work["kind"] == json!("conversation"))
        .expect("the conversation turn is listed");
    assert_eq!(conversation["bot"], json!(f.project_bot));
    assert_eq!(conversation["thread"], json!(f.project_thread));
    assert_eq!(conversation["status"], json!("working"));
    let view = &conversation["view"];
    assert_eq!(view["text"], json!("working on it"));
    assert_eq!(view["thinking_blocks"][0]["duration_ms"], json!(1_200));
    assert_eq!(view["thinking_blocks"][0]["text"], json!("considering the options"));
    assert_eq!(view["progress"]["steps"], json!(1));
    assert_eq!(view["tools"][0]["name"], json!("bash"));
    assert_eq!(view["tools"][0]["done"], json!(true));
    assert_eq!(view["tools"][0]["duration_ms"], json!(40));
    assert_eq!(view["tools"][0]["exit_code"], json!(0));
    assert_eq!(view["tools"][0]["status"], json!("ok"));
    assert!(view["started_at"].is_string());
    let dispatch_work = works
        .iter()
        .find(|work| work["kind"] == json!("dispatch"))
        .expect("the dispatch work is listed");
    assert_eq!(dispatch_work["view"]["work"], json!("dispatch-active"));
    assert_eq!(dispatch_work["view"]["text"], json!("reading files"));
    assert_eq!(dispatch_work["view"]["tools"][0]["name"], json!("read"));
    assert_eq!(dispatch_work["view"]["tools"][0]["done"], json!(false));

    // Dispatches per bot: the active one and the recent terminal ones, bounded.
    let dispatch_bots = activity["dispatches"]["bots"].as_array().unwrap();
    let project_dispatches = dispatch_bots
        .iter()
        .find(|row| row["bot"] == json!(f.project_bot))
        .expect("the project bot's dispatches are listed");
    assert_eq!(project_dispatches["total"], json!(4));
    let active_rows = project_dispatches["active"].as_array().unwrap();
    assert_eq!(active_rows.len(), 1, "{active_rows:?}");
    assert_eq!(active_rows[0]["id"], json!("dispatch-active"));
    assert_eq!(active_rows[0]["state"], json!("running"));
    assert!(active_rows[0]["summary"].is_null());
    assert!(active_rows[0]["progress"].is_null());
    let recent_rows = project_dispatches["recent"].as_array().unwrap();
    assert_eq!(recent_rows.len(), 3, "{recent_rows:?}");
    assert_eq!(recent_rows[0]["id"], json!("dispatch-failed"));
    assert_eq!(recent_rows[0]["state"], json!("failed"));
    assert_eq!(recent_rows[0]["reason"], json!("the engine stopped"));
    let done_row = recent_rows
        .iter()
        .find(|row| row["id"] == json!("dispatch-done"))
        .expect("the settled dispatch is listed");
    assert_eq!(done_row["state"], json!("settled"));
    assert_eq!(done_row["duration_ms"], json!(4_200));
    assert_eq!(done_row["branch"], json!("omp/task/done"));
    assert_eq!(done_row["cost"], json!(0.25));
    assert_eq!(done_row["summary"], json!("wrote notes"));
    let root_dispatches = dispatch_bots
        .iter()
        .find(|row| row["bot"] == json!(f.root))
        .expect("the root bot has a dispatch row");
    assert_eq!(root_dispatches["total"], json!(0));
    assert!(root_dispatches["active"].as_array().unwrap().is_empty());

    // Open asks carry decision fields; answered asks are not open.
    let open_rows = activity["asks"]["open"].as_array().unwrap();
    assert_eq!(open_rows.len(), 2, "{open_rows:?}");
    let open_row = open_rows
        .iter()
        .find(|row| row["id"] == json!("ask-open"))
        .expect("the open ask is listed");
    assert_eq!(open_row["bot"], json!(f.root));
    assert_eq!(open_row["thread"], json!(f.root_thread));
    assert_eq!(open_row["title"], json!("Ship it now?"));
    assert_eq!(open_row["options"], json!(["Yes", "No"]));
    assert!(open_row["answered_at"].is_null());
    assert!(open_row["declined_at"].is_null());
    assert!(
        !open_rows.iter().any(|row| row["id"] == json!("ask-answered")),
        "an answered ask is not open: {open_rows:?}"
    );

    // Questions: the pending child question and the open escalation.
    let pending = activity["questions"]["pending_child_questions"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0]["parent_bot"], json!(f.root));
    assert_eq!(pending[0]["parent_thread"], json!(f.root_thread));
    assert_eq!(pending[0]["origin_bot"], json!(f.project_bot));
    assert_eq!(pending[0]["dispatch"], json!("child-dispatch"));
    assert!(pending[0]["thread"].is_null());
    assert_eq!(pending[0]["question"], json!(question));
    assert!(pending[0]["id"].as_str().unwrap().starts_with("child-question-"));
    let escalations = activity["questions"]["open_escalations"].as_array().unwrap();
    assert_eq!(escalations.len(), 1, "{escalations:?}");
    assert_eq!(escalations[0]["id"], json!("child-escalation-abc"));
    assert_eq!(escalations[0]["bot"], json!(f.root));

    // Routines: the record's last run and the wake-up entry in the transcript.
    let routines = &activity["routines"];
    assert_eq!(routines["run_history_stored"], json!(false));
    let rows = routines["routines"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["project"], json!(f.project));
    assert_eq!(rows[0]["name"], json!("morning"));
    assert_eq!(rows[0]["prompt"], json!("read the notes"));
    assert_eq!(rows[0]["every_secs"], json!(3_600));
    assert_eq!(rows[0]["enabled"], json!(true));
    assert_eq!(rows[0]["due"], json!(false));
    let last_run = rows[0]["last_run_ms"].as_u64().expect("a last run");
    assert!(rows[0]["last_run_at"].is_string());
    assert_eq!(rows[0]["next_run_ms"], json!(last_run + 3_600_000));
    let wakes = routines["recent_wakes"].as_array().unwrap();
    assert_eq!(wakes.len(), 1, "{wakes:?}");
    assert_eq!(wakes[0]["project"], json!(f.project));
    assert_eq!(wakes[0]["bot"], json!(f.project_bot));
    assert_eq!(wakes[0]["thread"], json!(f.project_thread));
    assert_eq!(wakes[0]["routine"], json!("morning"));
    assert_eq!(wakes[0]["prompt"], json!("read the notes"));
    assert_eq!(wakes[0]["entry"], json!(fired[0].entry.id().as_str()));

    // Recently completed issues come from home's cultivated list.
    let completed = activity["recently_completed"].as_array().unwrap();
    assert_eq!(completed.len(), 1, "{completed:?}");
    assert_eq!(completed[0]["id"], json!(done_issue.id().as_str()));
    assert_eq!(completed[0]["project"], json!(f.project));
    assert_eq!(
        completed[0]["qualified_id"],
        json!(format!("{}/{}", f.project, done_issue.id().as_str()))
    );
    assert_eq!(completed[0]["title"], json!("Done thing"));
    assert_eq!(completed[0]["status"], json!("done"));
    assert!(completed[0]["completed_at"].is_string());

    // Read-only: the poll created no home-issue ask for the unassigned issue.
    let asks_after = store.asks(&root_id, &root_thread).unwrap().len();
    assert_eq!(asks_after, asks_before, "GET /activity wrote an ask");
    assert_eq!(
        store
            .asks(&root_id, &root_thread)
            .unwrap()
            .iter()
            .filter(|ask| ask.id().as_str().starts_with("home-issue-"))
            .count(),
        0
    );
}

#[test]
fn dispatch_lists_are_bounded_to_the_most_recent_25_per_bot() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, true);
    let store = Arc::clone(&f.api.store);
    let project_bot = Id::parse(&f.project_bot).unwrap();
    let base = 1_700_000_000_000u64;
    for index in 0..30u64 {
        let dispatch = Dispatch::restore(
            Id::parse(format!("bound-{index}")).unwrap(),
            project_bot.clone(),
            None,
            Some(Id::parse(&f.project).unwrap()),
            format!("run {index}"),
            DispatchState::Settled,
            Timestamp::from_millis(base + index * 1_000),
            None,
            Some(format!("omp/task/{index}")),
            None,
            None,
            Some(
                DispatchResult::new(format!("result {index}"), Vec::new(), Vec::new(), Vec::new(), None)
                    .unwrap(),
            ),
            None,
        )
        .unwrap();
        store.save_dispatch(&dispatch).unwrap();
    }
    let activity = get(&f.api, "/activity");
    let row = activity["dispatches"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["bot"] == json!(f.project_bot))
        .expect("the project bot's dispatches are listed");
    assert_eq!(row["total"], json!(30));
    let recent = row["recent"].as_array().unwrap();
    assert_eq!(recent.len(), 25);
    assert_eq!(recent[0]["id"], json!("bound-29"));
    assert_eq!(recent[24]["id"], json!("bound-5"));
    assert!(row["active"].as_array().unwrap().is_empty());
}
