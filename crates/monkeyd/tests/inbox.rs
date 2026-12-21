//! Per-bot inbox wire, end to end over the route layer: open asks scoped to a
//! bot's actual threads across projects, with explicit audience and actionability.

use std::sync::Arc;

use monkey_app::ports::{
    Clock, Engine, EngineError, EngineKind, EngineStatus, Session, SessionRequest,
};
use monkey_app::{Live, ProjectStore, use_cases};
use monkey_domain::{Ask, BotKind, Entry, Id, Role, Timestamp};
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
    root: String,
    root_thread: String,
    alpha: String,
    alpha_thread: String,
    alpha_bot: String,
    beta: String,
    worker: String,
    worker_alpha_thread: String,
    worker_beta_thread: String,
}

fn stamp(offset_ms: u64) -> Timestamp {
    Timestamp::from_millis(1_700_000_000_000 + offset_ms)
}

fn open_ask(id: &str, offset_ms: u64, title: &str) -> Ask {
    Ask::new(
        Id::parse(id).unwrap(),
        stamp(offset_ms),
        title,
        None,
        vec!["Action it".into(), "Leave it".into()],
    )
    .unwrap()
}

fn fixture(tmp: &TempDir) -> Fixture {
    let state = tmp.path().join("state");
    let store = Arc::new(FsStore::open(state).unwrap());
    let alpha_folder = tmp.path().join("alpha");
    let beta_folder = tmp.path().join("beta");
    for folder in [&alpha_folder, &beta_folder] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
    }
    let alpha =
        use_cases::create_project(&*store, &SystemClock, alpha_folder.to_str().unwrap()).unwrap();
    let beta =
        use_cases::create_project(&*store, &SystemClock, beta_folder.to_str().unwrap()).unwrap();
    let alpha_bot = alpha.default_bot().clone();
    let alpha_thread = store
        .roster(alpha.id())
        .unwrap()
        .into_iter()
        .find(|entry| entry.bot == alpha_bot)
        .unwrap()
        .thread;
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
        .find(|named| &named.bot == root.id() && named.project.is_none())
        .unwrap()
        .thread;
    let root_alpha_thread = use_cases::start_thread(
        &*store,
        &SystemClock,
        root.id().as_str(),
        Some(alpha.id().as_str()),
    )
    .unwrap();
    let worker = use_cases::create_bot(
        &*store,
        &SystemClock,
        "worker",
        BotKind::Specialist,
        "does the work",
    )
    .unwrap();
    for project in [&alpha, &beta] {
        let mut stored = store.project(project.id()).unwrap();
        stored.add_bot(worker.id().clone()).unwrap();
        store.save_project(&stored).unwrap();
    }
    let worker_alpha_thread = use_cases::start_thread(
        &*store,
        &SystemClock,
        worker.id().as_str(),
        Some(alpha.id().as_str()),
    )
    .unwrap();
    let worker_beta_thread = use_cases::start_thread(
        &*store,
        &SystemClock,
        worker.id().as_str(),
        Some(beta.id().as_str()),
    )
    .unwrap();

    store
        .save_ask(
            root.id(),
            &root_thread,
            &open_ask("root-open", 1_000, "Root open ask"),
        )
        .unwrap();
    store
        .save_ask(
            root.id(),
            &root_thread,
            &open_ask("home-issue-resolve", 1_800, "Root ask to resolve"),
        )
        .unwrap();
    store
        .save_ask(
            root.id(),
            root_alpha_thread.id(),
            &open_ask("root-alpha", 2_000, "Root project ask"),
        )
        .unwrap();
    store
        .save_ask(
            &alpha_bot,
            &alpha_thread,
            &open_ask("child-open", 1_500, "Child ask"),
        )
        .unwrap();
    store
        .save_ask(
            worker.id(),
            worker_alpha_thread.id(),
            &open_ask("worker-alpha", 1_200, "Worker alpha ask"),
        )
        .unwrap();
    store
        .save_ask(
            worker.id(),
            worker_beta_thread.id(),
            &open_ask("worker-beta", 2_200, "Worker beta ask"),
        )
        .unwrap();

    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&store),
        Arc::new(SystemClock),
        None,
    ));
    let image = Arc::new(monkeyd::Images::new(store.root()));
    let api = Arc::new(Api {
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
        root: root.id().as_str().to_string(),
        root_thread: root_thread.as_str().to_string(),
        alpha: alpha.id().as_str().to_string(),
        alpha_thread: alpha_thread.as_str().to_string(),
        alpha_bot: alpha_bot.as_str().to_string(),
        beta: beta.id().as_str().to_string(),
        worker: worker.id().as_str().to_string(),
        worker_alpha_thread: worker_alpha_thread.id().as_str().to_string(),
        worker_beta_thread: worker_beta_thread.id().as_str().to_string(),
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

fn ids(inbox: &Value) -> Vec<&str> {
    inbox["asks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["ask"]["id"].as_str().unwrap())
        .collect()
}

#[test]
fn a_bots_inbox_lists_open_asks_with_ownership_audience_and_actionability() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);

    let root_inbox = get(&f.api, &format!("/bots/{}/inbox", f.root));
    assert_eq!(root_inbox["bot"], f.root.as_str());
    assert_eq!(root_inbox["kind"], "root");
    assert_eq!(
        ids(&root_inbox),
        ["root-open", "home-issue-resolve", "root-alpha"],
        "open asks only, oldest first across the bot's actual threads"
    );
    for row in root_inbox["asks"].as_array().unwrap() {
        assert_eq!(row["bot"], f.root.as_str());
        assert_eq!(row["audience"], "person");
        assert_eq!(row["actionable"], true);
        let ask = row["ask"].as_object().unwrap();
        assert_eq!(ask["resolution"], "open");
        assert_eq!(ask["answer"], Value::Null);
        assert!(ask["id"].is_string() && ask["title"].is_string() && ask["at"].is_string());
        assert!(
            ask.get("proposal").is_none(),
            "an ask with no linked proposal keeps the existing ask shape without a proposal key"
        );
    }
    let root_open = &root_inbox["asks"][0];
    assert_eq!(root_open["thread"], f.root_thread.as_str());
    assert_eq!(root_open["project"], Value::Null);
    let root_alpha = &root_inbox["asks"][2];
    assert_eq!(root_alpha["project"], f.alpha.as_str());
    assert_ne!(root_alpha["thread"], f.root_thread.as_str());

    let child_inbox = get(&f.api, &format!("/bots/{}/inbox", f.alpha_bot));
    assert_eq!(child_inbox["kind"], "project");
    assert_eq!(ids(&child_inbox), ["child-open"]);
    let child = &child_inbox["asks"][0];
    assert_eq!(child["bot"], f.alpha_bot.as_str());
    assert_eq!(child["thread"], f.alpha_thread.as_str());
    assert_eq!(child["project"], f.alpha.as_str());
    assert_eq!(child["audience"], "parent");
    assert_eq!(child["actionable"], false);

    let worker_inbox = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(worker_inbox["kind"], "specialist");
    assert_eq!(ids(&worker_inbox), ["worker-alpha", "worker-beta"]);
    let worker_alpha = &worker_inbox["asks"][0];
    assert_eq!(worker_alpha["thread"], f.worker_alpha_thread.as_str());
    assert_eq!(worker_alpha["project"], f.alpha.as_str());
    assert_eq!(worker_alpha["audience"], "parent");
    assert_eq!(worker_alpha["actionable"], false);
    let worker_beta = &worker_inbox["asks"][1];
    assert_eq!(worker_beta["thread"], f.worker_beta_thread.as_str());
    assert_eq!(worker_beta["project"], f.beta.as_str());
    assert_eq!(worker_beta["audience"], "parent");
    assert_eq!(worker_beta["actionable"], false);

    assert_eq!(
        get(&f.api, &format!("/bots/{}/inbox", f.root)),
        root_inbox,
        "reading the inbox writes nothing"
    );

    let (status, missing) = call(&f.api, "GET", "/bots/missing-bot/inbox", "");
    assert_eq!(status, 404, "{missing}");
    assert!(missing["error"].as_str().unwrap().contains("missing-bot"));
}

#[test]
fn root_proposal_ask_rows_keep_proposal_metadata_and_remain_answerable() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let root = Id::parse(&f.root).unwrap();
    let root_thread = Id::parse(&f.root_thread).unwrap();
    let first = Entry::new(
        Id::parse("proposal-evidence-1").unwrap(),
        SystemClock.now(),
        Role::Captain,
        "we release every Friday",
    )
    .unwrap();
    let second = Entry::new(
        Id::parse("proposal-evidence-2").unwrap(),
        SystemClock.now(),
        Role::Captain,
        "the release checklist is repeated",
    )
    .unwrap();
    f.api
        .store
        .append_entry(&root, &root_thread, &first)
        .unwrap();
    f.api
        .store
        .append_entry(&root, &root_thread, &second)
        .unwrap();
    let proposal = use_cases::file_bot_proposal(
        &*f.api.store,
        &SystemClock,
        &f.root_thread,
        "release",
        "Release helper",
        "Prepare releases.",
        &[
            first.id().as_str().to_string(),
            second.id().as_str().to_string(),
        ],
    )
    .unwrap();

    let inbox = get(&f.api, &format!("/bots/{}/inbox", f.root));
    let row = inbox["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["ask"]["id"] == proposal.ask().as_str())
        .expect("the open proposal ask is in the root bot's inbox");
    assert_eq!(row["audience"], "person");
    assert_eq!(row["actionable"], true);
    let metadata = &row["ask"]["proposal"];
    assert_eq!(metadata["id"], proposal.id().as_str());
    assert_eq!(metadata["pattern"], "release");
    assert_eq!(metadata["name"], "Release helper");
    assert_eq!(metadata["charter_draft"], "Prepare releases.");
    assert_eq!(metadata["state"], "open");
    assert_eq!(metadata["bot"], f.root.as_str());
    assert_eq!(metadata["ask"], proposal.ask().as_str());
    assert!(metadata["created_at"].is_string());
    let evidence = metadata["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 2);
    assert_eq!(evidence[0]["thread"], f.root_thread.as_str());
    assert_eq!(evidence[0]["entry"], first.id().as_str());
    assert_eq!(evidence[0]["line"], "we release every Friday");

    let listed = get(&f.api, "/asks");
    let listed_row = listed["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == proposal.ask().as_str())
        .unwrap();
    assert_eq!(
        metadata, &listed_row["proposal"],
        "the inbox row embeds the same proposal metadata as the existing /asks row"
    );
    let plain = inbox["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["ask"]["id"] == "root-open")
        .unwrap();
    assert!(plain["ask"].get("proposal").is_none());

    assert_eq!(
        get(&f.api, &format!("/bots/{}/inbox", f.root)),
        inbox,
        "reading proposal-bearing inbox rows writes nothing"
    );
    let (status, answered) = call(
        &f.api,
        "POST",
        &format!("/asks/{}/answer", proposal.ask()),
        &json!({"answer": "Accept"}).to_string(),
    );
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["resolution"], "answered");
    assert_eq!(answered["answer"], "Accept");
    assert_eq!(answered["proposal"]["state"], "accepted");

    let after = get(&f.api, &format!("/bots/{}/inbox", f.root));
    assert!(
        !ids(&after).contains(&proposal.ask().as_str()),
        "the answered proposal ask disappears from the inbox"
    );
}

#[test]
fn the_existing_asks_read_is_unchanged_and_resolving_an_ask_removes_it_from_the_inbox() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);

    let listed = get(&f.api, "/asks");
    assert_eq!(
        listed["asks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["root-open", "home-issue-resolve", "root-alpha"],
        "the person list stays root-owned only and keeps its flat ask shape"
    );
    let row = &listed["asks"][0];
    assert_eq!(row["bot"], f.root.as_str());
    assert_eq!(row["captain"], f.root.as_str());
    assert_eq!(row["thread"], f.root_thread.as_str());
    assert!(row.get("ask").is_none());
    assert!(row["resolution"].is_string());

    let (status, answered) = call(
        &f.api,
        "POST",
        "/asks/home-issue-resolve/answer",
        &json!({"answer": "Action it"}).to_string(),
    );
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["resolution"], "answered");
    assert_eq!(answered["answer"], "Action it");

    let root_inbox = get(&f.api, &format!("/bots/{}/inbox", f.root));
    assert_eq!(ids(&root_inbox), ["root-open", "root-alpha"]);
    let listed = get(&f.api, "/asks");
    assert_eq!(
        listed["asks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["root-open", "root-alpha"]
    );
}
