//! Attention wire, end to end over the route layer: per-thread unread state
//! with a seen endpoint, ask decision timestamps and proposal bot/time rows.

use std::sync::Arc;

use monkey_app::ports::{
    Clock, Engine, EngineError, EngineKind, EngineStatus, Session, SessionRequest,
};
use monkey_app::{Live, ProjectStore, use_cases};
use monkey_domain::{Ask, Entry, Id, Role};
use monkey_fs::FsStore;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use serde_json::{Value, json};
use tempfile::TempDir;

struct UnusedEngine;

impl Engine for UnusedEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Err(EngineError::Unavailable {
            engine: EngineKind::Omp,
            status: EngineStatus::Unchecked,
            detail: "this test answers asks that need no engine".into(),
        })
    }
}

struct Fixture {
    api: Arc<Api>,
    project: String,
    thread: String,
    root: String,
    root_thread: String,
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
        .unwrap();
    let root_thread = store
        .threads()
        .unwrap()
        .into_iter()
        .find(|named| &named.bot == root.id())
        .unwrap()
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
        engine: Arc::new(UnusedEngine),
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
        root: root.id().as_str().to_string(),
        root_thread: root_thread.as_str().to_string(),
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

fn get(api: &Api, path: &str) -> Value {
    let (status, value) = call(api, "GET", path, "");
    assert_eq!(status, 200, "{path}: {value}");
    value
}

#[test]
fn unread_state_lists_on_the_wire_and_the_seen_mark_persists() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let root = Id::parse(&f.root).unwrap();
    let root_thread = Id::parse(&f.root_thread).unwrap();
    let project = Id::parse(&f.project).unwrap();
    let thread = Id::parse(&f.thread).unwrap();

    let first = Entry::new(
        Id::parse("e1").unwrap(),
        SystemClock.now(),
        Role::Captain,
        "first answer",
    )
    .unwrap();
    f.api
        .store
        .append_entry(&root, &root_thread, &first)
        .unwrap();

    let listed = get(&f.api, &format!("/bots/{}/threads", f.root));
    let row = &listed["threads"][0];
    assert_eq!(row["id"], f.root_thread.as_str());
    assert_eq!(row["unread"], true);
    assert_eq!(row["unread_count"], 1);

    let bot = get(&f.api, &format!("/bots/{}", f.root));
    assert_eq!(bot["threads"][0]["unread"], true);
    assert_eq!(bot["threads"][0]["unread_count"], 1);

    let projects = get(&f.api, "/projects");
    let threads = &projects["projects"][0]["captains"][0]["threads"];
    let row = threads
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == f.thread.as_str())
        .unwrap();
    assert_eq!(row["unread"], false);
    assert_eq!(row["unread_count"], 0);

    let home = get(&f.api, "/home");
    let row = home["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == f.root_thread.as_str())
        .unwrap();
    assert_eq!(row["unread"], true);
    assert_eq!(row["unread_count"], 1);

    let live = get(&f.api, &format!("/projects/{}/live", f.project));
    let row = live["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == f.thread.as_str())
        .unwrap();
    assert_eq!(row["unread"], false);
    assert_eq!(row["unread_count"], 0);

    // Marking seen through the first entry clears it and reports the cursor.
    let (status, seen) = call(
        &f.api,
        "POST",
        &format!("/bots/{}/threads/{}/seen", f.root, f.root_thread),
        "",
    );
    assert_eq!(status, 200, "{seen}");
    assert_eq!(seen["id"], f.root_thread.as_str());
    assert_eq!(seen["seen"], 1);
    assert_eq!(seen["unread"], false);
    assert_eq!(seen["unread_count"], 0);

    let second = Entry::new(
        Id::parse("e2").unwrap(),
        SystemClock.now(),
        Role::Captain,
        "second answer",
    )
    .unwrap();
    f.api
        .store
        .append_entry(&root, &root_thread, &second)
        .unwrap();
    // A stale mark naming an older entry never resurrects unread entries.
    let (status, _) = call(
        &f.api,
        "POST",
        &format!("/bots/{}/threads/{}/seen", f.root, f.root_thread),
        &json!({"entry": "e1"}).to_string(),
    );
    assert_eq!(status, 200);
    let listed = get(&f.api, &format!("/bots/{}/threads", f.root));
    assert_eq!(listed["threads"][0]["unread"], true);
    assert_eq!(listed["threads"][0]["unread_count"], 1);

    // The project alias marks through the named entry.
    let (status, seen) = call(
        &f.api,
        "POST",
        &format!("/projects/{}/threads/{}/seen", f.project, f.thread),
        &json!({"entry": "none"}).to_string(),
    );
    assert_eq!(status, 400, "an entry not in the thread is refused: {seen}");
    let project_first = Entry::new(
        Id::parse("p1").unwrap(),
        SystemClock.now(),
        Role::Captain,
        "project answer",
    )
    .unwrap();
    f.api
        .store
        .append_entry(&project, &thread, &project_first)
        .unwrap();
    let (status, seen) = call(
        &f.api,
        "POST",
        &format!("/projects/{}/threads/{}/seen", f.project, f.thread),
        &json!({"entry": "p1"}).to_string(),
    );
    assert_eq!(status, 200, "{seen}");
    assert_eq!(seen["seen"], 1);
    assert_eq!(seen["unread_count"], 0);

    // The mark is in the store, so a fresh store over the same root reads it.
    drop(f);
    let reopened = FsStore::open(tmp.path().join("state")).unwrap();
    let stored = reopened.thread(&root, &root_thread).unwrap();
    assert_eq!(stored.seen(), Some(1));
    assert_eq!(stored.unread_count(), 1);
}

#[test]
fn asks_serve_decision_times_and_proposal_rows_carry_bot_and_time() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let store = &*f.api.store;
    let root = Id::parse(&f.root).unwrap();
    let root_thread = Id::parse(&f.root_thread).unwrap();
    let project = Id::parse(&f.project).unwrap();
    let thread = Id::parse(&f.thread).unwrap();

    for (entry_id, text) in [("ev1", "release checklist"), ("ev2", "ship notes")] {
        let entry = Entry::new(
            Id::parse(entry_id).unwrap(),
            SystemClock.now(),
            Role::Captain,
            text,
        )
        .unwrap();
        store.append_entry(&root, &root_thread, &entry).unwrap();
    }
    let accept = use_cases::file_bot_proposal(
        store,
        &SystemClock,
        &f.root_thread,
        "release",
        "Release helper",
        "Prepare releases.",
        &["release checklist".to_string(), "ship notes".to_string()],
    )
    .unwrap();
    let decline = use_cases::file_bot_proposal(
        store,
        &SystemClock,
        &f.root_thread,
        "triage",
        "Triage helper",
        "Triage incoming issues.",
        &["release checklist".to_string(), "ship notes".to_string()],
    )
    .unwrap();

    let home = get(&f.api, "/home");
    let proposal = home["needs"]["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == accept.id().as_str())
        .unwrap();
    assert_eq!(proposal["bot"], f.root.as_str());
    assert!(proposal["created_at"].is_string(), "{proposal}");
    let ask = home["needs"]["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == accept.ask().as_str())
        .unwrap();
    assert_eq!(ask["answered_at"], Value::Null);
    assert_eq!(ask["declined_at"], Value::Null);
    assert_eq!(ask["proposal"]["bot"], f.root.as_str());
    assert!(ask["proposal"]["created_at"].is_string());

    let (status, answered) = call(
        &f.api,
        "POST",
        &format!("/asks/{}/answer", accept.ask().as_str()),
        &json!({"answer": "Accept"}).to_string(),
    );
    assert_eq!(status, 200, "{answered}");
    assert!(answered["answered_at"].is_string(), "{answered}");
    assert_eq!(answered["declined_at"], Value::Null);

    let (status, declined) = call(
        &f.api,
        "POST",
        &format!("/asks/{}/answer", decline.ask().as_str()),
        &json!({"decline": true}).to_string(),
    );
    assert_eq!(status, 200, "{declined}");
    assert!(declined["declined_at"].is_string(), "{declined}");
    assert_eq!(declined["answered_at"], Value::Null);

    // An open ask on the wire carries both times as null.
    let open = Ask::new(
        Id::parse("open-ask").unwrap(),
        SystemClock.now(),
        "Which branch?",
        None,
        vec!["main".into()],
    )
    .unwrap();
    store.save_ask(&project, &thread, &open).unwrap();
    let listed = get(&f.api, &format!("/projects/{}/asks", f.project));
    let row = listed["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "open-ask")
        .unwrap();
    assert_eq!(row["answered_at"], Value::Null);
    assert_eq!(row["declined_at"], Value::Null);

    // A decided ask in the project listing carries its time.
    let mut decided = Ask::new(
        Id::parse("decided-ask").unwrap(),
        SystemClock.now(),
        "Which folder?",
        None,
        vec!["tmp".into()],
    )
    .unwrap();
    decided
        .answer("tmp", monkey_domain::Timestamp::from_millis(1_700_000_123_000))
        .unwrap();
    store.save_ask(&project, &thread, &decided).unwrap();
    let listed = get(&f.api, &format!("/projects/{}/asks", f.project));
    let row = listed["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "decided-ask")
        .unwrap();
    assert_eq!(row["answered_at"], "2023-11-14T22:15:23.000Z");
    assert_eq!(row["declined_at"], Value::Null);
}
