//! Per-bot inbox wire, end to end over the route layer: open asks scoped to a
//! bot's actual threads across projects, with explicit audience and actionability.

use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::thread;

use monkey_app::ports::{
    Clock, Engine, EngineError, EngineKind, EngineStatus, Session, SessionRequest,
};
use monkey_app::{Live, ProjectStore, use_cases};
use monkey_domain::{
    Ask, BotKind, Dispatch, DispatchEngine, DispatchEvidence, DispatchResult, Entry,
    EvidenceKind, Id, IssueStatus, Role, Timestamp,
};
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
    state: PathBuf,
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
    let store = Arc::new(FsStore::open(&state).unwrap());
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

    let api = api_for(Arc::clone(&store));
    Fixture {
        api,
        state,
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

fn api_for(store: Arc<FsStore>) -> Arc<Api> {
    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&store),
        Arc::new(SystemClock),
        None,
    ));
    let image = Arc::new(monkeyd::Images::new(store.root()));
    Arc::new(Api {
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
    })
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

fn completion_ids(inbox: &Value) -> Vec<&str> {
    inbox["completions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["dispatch"]["id"].as_str().unwrap())
        .collect()
}

fn started_dispatch(
    id: &str,
    bot: &str,
    thread: Option<&str>,
    project: Option<&str>,
    offset_ms: u64,
) -> Dispatch {
    Dispatch::start(
        Id::parse(id).unwrap(),
        Id::parse(bot).unwrap(),
        thread.map(|thread| Id::parse(thread).unwrap()),
        project.map(|project| Id::parse(project).unwrap()),
        format!("work for {id}"),
        stamp(offset_ms),
    )
    .unwrap()
}

fn settled_dispatch(
    id: &str,
    bot: &str,
    thread: Option<&str>,
    project: Option<&str>,
    offset_ms: u64,
) -> Dispatch {
    let mut dispatch = started_dispatch(id, bot, thread, project, offset_ms);
    dispatch
        .begin(DispatchEngine::new(format!("session-{id}")).unwrap())
        .unwrap();
    dispatch
        .settle(
            DispatchResult::new(
                format!("summary for {id}"),
                vec!["src/lib.rs".to_string()],
                vec![format!("finding for {id}")],
                vec![format!("question for {id}")],
                Some("report.md".to_string()),
            )
            .unwrap(),
            Some(0.25),
            Some(format!("omp/task/{id}")),
            None,
        )
        .unwrap();
    dispatch
}

fn with_result(dispatch: &Dispatch, result: DispatchResult) -> Dispatch {
    Dispatch::restore(
        dispatch.id().clone(),
        dispatch.bot().clone(),
        dispatch.thread().cloned(),
        dispatch.project().cloned(),
        dispatch.assignment().to_string(),
        dispatch.state(),
        dispatch.at(),
        dispatch.engine().cloned(),
        dispatch.branch().map(str::to_string),
        dispatch.artifact().map(str::to_string),
        dispatch.cost(),
        Some(result),
        dispatch.reason().map(str::to_string),
    )
    .unwrap()
    .with_issue(dispatch.issue().cloned())
    .with_route(dispatch.route().cloned())
    .with_landing(dispatch.applied(), dispatch.pull().cloned())
    .unwrap()
    .with_duration_ms(dispatch.duration_ms())
}

fn ack(api: &Api, bot: &str, dispatch: &str, revision: u64) -> (u16, Value) {
    call(
        api,
        "POST",
        &format!("/bots/{bot}/inbox/completions/{dispatch}/ack"),
        &json!({"revision": revision}).to_string(),
    )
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

#[test]
fn inbox_completions_expose_settled_typed_results_evidence_and_recorded_draft_links() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let evidence_rel = "dispatches/worker-done/evidence/before.png".to_string();
    let evidence_path = f.state.join(&evidence_rel);
    std::fs::create_dir_all(evidence_path.parent().unwrap()).unwrap();
    std::fs::write(&evidence_path, b"before-1").unwrap();
    let result = DispatchResult::new(
        "Worker finished the change\nsecond line",
        vec!["src/lib.rs".to_string()],
        vec!["found a race".to_string()],
        vec!["Should I open the pull request?".to_string()],
        Some("report.md".to_string()),
    )
    .unwrap()
    .with_evidence(vec![
        DispatchEvidence::file(EvidenceKind::ImageBefore, "Before", evidence_rel.clone()).unwrap(),
        DispatchEvidence::text(EvidenceKind::DiagramAfter, "Flow", "a -> b").unwrap(),
    ]);
    let base = settled_dispatch(
        "worker-done",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        5_000,
    );
    let dispatch = with_result(&base, result);
    f.api.store.save_dispatch(&dispatch).unwrap();
    let mut saved = f
        .api
        .store
        .dispatch(&Id::parse("worker-done").unwrap())
        .unwrap();
    saved
        .record_pull("https://github.com/example/repo/pull/12", 12)
        .unwrap();
    f.api.store.save_dispatch(&saved).unwrap();

    let queued = started_dispatch(
        "worker-queued",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        6_000,
    );
    f.api.store.save_dispatch(&queued).unwrap();
    let mut failed = started_dispatch(
        "worker-failed",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        6_500,
    );
    failed.fail("the engine stopped", None).unwrap();
    f.api.store.save_dispatch(&failed).unwrap();
    let mut cancelled = started_dispatch(
        "worker-cancelled",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        6_750,
    );
    cancelled.cancel("stopped by the person").unwrap();
    f.api.store.save_dispatch(&cancelled).unwrap();

    let root_inbox = get(&f.api, &format!("/bots/{}/inbox", f.root));
    assert!(completion_ids(&root_inbox).is_empty());
    let alpha_inbox = get(&f.api, &format!("/bots/{}/inbox", f.alpha_bot));
    assert!(completion_ids(&alpha_inbox).is_empty());
    let inbox = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&inbox), ["worker-done"]);
    let row = &inbox["completions"][0];
    assert_eq!(row["bot"], f.worker.as_str());
    assert!(row["revision"].as_u64().is_some_and(|revision| revision >= 1));
    let dispatch = &row["dispatch"];
    assert_eq!(dispatch["id"], "worker-done");
    assert_eq!(dispatch["bot"], f.worker.as_str());
    assert_eq!(dispatch["thread"], f.worker_alpha_thread.as_str());
    assert_eq!(dispatch["project"], f.alpha.as_str());
    assert_eq!(dispatch["state"], "settled");
    assert_eq!(dispatch["summary"], "Worker finished the change");
    assert_eq!(dispatch["result"]["summary"], "Worker finished the change\nsecond line");
    assert_eq!(dispatch["result"]["changed"], json!(["src/lib.rs"]));
    assert_eq!(dispatch["result"]["findings"], json!(["found a race"]));
    assert_eq!(
        dispatch["result"]["questions"],
        json!(["Should I open the pull request?"])
    );
    assert_eq!(dispatch["result"]["report"], "report.md");
    assert_eq!(dispatch["applied"], false);
    let evidence = dispatch["result"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 2);
    assert_eq!(evidence[0]["index"], 0);
    assert_eq!(evidence[0]["kind"], "image_before");
    assert_eq!(evidence[0]["label"], "Before");
    assert_eq!(evidence[0]["path"], evidence_rel.as_str());
    assert_eq!(evidence[0]["available"], true);
    assert_eq!(evidence[0]["size"], 8);
    assert_eq!(evidence[0]["url"], "/dispatches/worker-done/evidence/0");
    assert_eq!(evidence[0]["raw_url"], "/dispatches/worker-done/evidence/0/raw");
    assert_eq!(evidence[1]["index"], 1);
    assert_eq!(evidence[1]["kind"], "diagram_after");
    assert_eq!(evidence[1]["content"], "a -> b");
    assert_eq!(evidence[1]["available"], true);
    assert_eq!(evidence[1]["raw_url"], Value::Null);
    let pull = &dispatch["pull"];
    assert_eq!(pull["url"], "https://github.com/example/repo/pull/12");
    assert_eq!(pull["number"], 12);
    assert_eq!(pull["repo"], "example/repo");
    for forbidden in ["state", "draft", "checks", "merged", "fetched"] {
        assert!(
            pull.get(forbidden).is_none(),
            "the completion must not fabricate PR state key {forbidden}: {pull}"
        );
    }
    assert_eq!(
        get(&f.api, &format!("/bots/{}/inbox", f.worker)),
        inbox,
        "reading completions writes nothing"
    );
}

#[test]
fn acknowledging_removes_only_that_exact_revision_and_keeps_audit_evidence_across_restart() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let dispatch_id = "worker-acked";
    let base = settled_dispatch(
        dispatch_id,
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        7_000,
    );
    f.api.store.save_dispatch(&base).unwrap();
    let saved = f
        .api
        .store
        .dispatch(&Id::parse(dispatch_id).unwrap())
        .unwrap();
    use_cases::report_dispatch_terminal(&*f.api.store, &SystemClock, &saved).unwrap();
    let pending_before = use_cases::pending_child_questions(&*f.api.store).unwrap();
    assert!(
        !pending_before.is_empty(),
        "the settled question is routed to the parent conversation"
    );

    let mut new = use_cases::NewIssue::new("Follow up work", "Body");
    new.status = IssueStatus::InProgress;
    new.pull_request = Some("https://github.com/example/repo/pull/12".to_string());
    new.dispatch = Some(dispatch_id.to_string());
    let issue = use_cases::file_issue_with(
        &*f.api.store,
        &SystemClock,
        &f.alpha,
        &f.worker,
        new,
    )
    .unwrap();
    let issue_path = f
        .state
        .join("projects")
        .join(&f.alpha)
        .join("issues")
        .join(format!("{}.toml", issue.id()));
    let issue_before = std::fs::read(&issue_path).unwrap();
    let dispatch_path = f.state.join("dispatches").join(format!("{dispatch_id}.toml"));
    let dispatch_before = std::fs::read(&dispatch_path).unwrap();
    let thread_before = f
        .api
        .store
        .thread(
            &Id::parse(&f.worker).unwrap(),
            &Id::parse(&f.worker_alpha_thread).unwrap(),
        )
        .unwrap();

    let inbox = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&inbox), [dispatch_id]);
    let asks_before = ids(&inbox);
    let row = &inbox["completions"][0];
    let r1 = row["revision"].as_u64().unwrap();
    assert_eq!(row["dispatch"]["pull"], Value::Null);

    let (status, ack_body) = ack(&f.api, &f.worker, dispatch_id, r1);
    assert_eq!(status, 200, "{ack_body}");
    assert_eq!(ack_body["bot"], f.worker.as_str());
    assert_eq!(ack_body["dispatch"], dispatch_id);
    assert_eq!(ack_body["revision"], r1);
    assert!(ack_body["acknowledged_at"].is_string());

    let after_ack = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert!(completion_ids(&after_ack).is_empty());
    assert_eq!(ids(&after_ack), asks_before, "asks are untouched");
    let listed = get(&f.api, &format!("/dispatches/{dispatch_id}"));
    assert_eq!(listed["state"], "settled");
    assert_eq!(listed["applied"], false);
    assert_eq!(listed["pull"], Value::Null);
    assert_eq!(
        listed["result"]["questions"],
        json!(["question for worker-acked"])
    );
    assert_eq!(
        std::fs::read(&dispatch_path).unwrap(),
        dispatch_before,
        "acknowledging does not rewrite the dispatch record"
    );
    assert_eq!(
        std::fs::read(&issue_path).unwrap(),
        issue_before,
        "acknowledging does not rewrite the linked issue"
    );
    let thread_after = f
        .api
        .store
        .thread(
            &Id::parse(&f.worker).unwrap(),
            &Id::parse(&f.worker_alpha_thread).unwrap(),
        )
        .unwrap();
    assert_eq!(
        thread_after.entries(),
        thread_before.entries(),
        "acknowledging does not touch parent-routed reports"
    );
    assert_eq!(
        use_cases::pending_child_questions(&*f.api.store).unwrap().len(),
        pending_before.len(),
        "parent-routed questions stay pending after acknowledgement"
    );

    let (status, retried) = ack(&f.api, &f.worker, dispatch_id, r1);
    assert_eq!(status, 200, "{retried}");
    assert_eq!(
        retried, ack_body,
        "the same exact acknowledgement is idempotent"
    );
    assert_eq!(std::fs::read(&dispatch_path).unwrap(), dispatch_before);

    let reopened_store = Arc::new(FsStore::open(&f.state).unwrap());
    let reopened = api_for(Arc::clone(&reopened_store));
    let after_restart = get(&reopened, &format!("/bots/{}/inbox", f.worker));
    assert!(
        completion_ids(&after_restart).is_empty(),
        "the acknowledgement survives a restart"
    );
    assert_eq!(
        reopened_store
            .dispatch(&Id::parse(dispatch_id).unwrap())
            .unwrap()
            .result()
            .unwrap()
            .summary(),
        "summary for worker-acked",
        "the settled result and its evidence stay in the dispatch record"
    );

    let mut late = reopened_store
        .dispatch(&Id::parse(dispatch_id).unwrap())
        .unwrap();
    late.record_pull("https://github.com/example/repo/pull/12", 12)
        .unwrap();
    reopened_store.save_dispatch(&late).unwrap();
    let resurfaced = get(&reopened, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&resurfaced), [dispatch_id]);
    let row = &resurfaced["completions"][0];
    let r2 = row["revision"].as_u64().unwrap();
    assert!(r2 > r1, "the late draft link bumps the exact content revision");
    assert_eq!(
        row["dispatch"]["pull"]["url"],
        "https://github.com/example/repo/pull/12"
    );
    assert_eq!(row["dispatch"]["pull"]["number"], 12);
    assert_eq!(row["dispatch"]["pull"]["repo"], "example/repo");

    let (status, stale) = ack(&reopened, &f.worker, dispatch_id, r1);
    assert_eq!(status, 409, "{stale}");
    assert!(stale["error"].as_str().unwrap().contains(&r2.to_string()));
    assert_eq!(
        completion_ids(&get(&reopened, &format!("/bots/{}/inbox", f.worker))),
        [dispatch_id],
        "a stale acknowledgement cannot hide the newer draft link"
    );
    let dispatch_after_stale = std::fs::read(&dispatch_path).unwrap();
    let (status, acked) = ack(&reopened, &f.worker, dispatch_id, r2);
    assert_eq!(status, 200, "{acked}");
    assert_eq!(acked["revision"], r2);
    assert!(completion_ids(&get(&reopened, &format!("/bots/{}/inbox", f.worker))).is_empty());
    assert_eq!(
        std::fs::read(&dispatch_path).unwrap(),
        dispatch_after_stale,
        "acknowledging the new revision still does not rewrite the dispatch"
    );
    let ack_dir = f.state.join("bots").join(&f.worker).join("dispatch-acks");
    for revision in [r1, r2] {
        let path = ack_dir.join(format!("{dispatch_id}-{revision}.toml"));
        assert!(
            path.exists(),
            "each acknowledged revision remains as audit evidence: {}",
            path.display()
        );
    }
    let reopened_again = api_for(Arc::new(FsStore::open(&f.state).unwrap()));
    assert!(
        completion_ids(&get(&reopened_again, &format!("/bots/{}/inbox", f.worker))).is_empty(),
        "the latest acknowledgement also survives a restart"
    );
}

#[test]
fn a_late_result_or_evidence_change_resurfaces_after_acknowledgement() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let dispatch_id = "worker-late-result";
    let base = settled_dispatch(
        dispatch_id,
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        8_000,
    );
    f.api.store.save_dispatch(&base).unwrap();
    let inbox = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    let row = &inbox["completions"][0];
    let r1 = row["revision"].as_u64().unwrap();
    assert_eq!(row["dispatch"]["result"]["evidence"], json!([]));
    let (status, acked) = ack(&f.api, &f.worker, dispatch_id, r1);
    assert_eq!(status, 200, "{acked}");
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty());

    let evidence_rel = "dispatches/worker-late-result/evidence/after.png".to_string();
    let evidence_path = f.state.join(&evidence_rel);
    std::fs::create_dir_all(evidence_path.parent().unwrap()).unwrap();
    std::fs::write(&evidence_path, b"after").unwrap();
    let loaded = f
        .api
        .store
        .dispatch(&Id::parse(dispatch_id).unwrap())
        .unwrap();
    let changed = with_result(
        &loaded,
        DispatchResult::new(
            "revised summary",
            vec!["src/lib.rs".to_string()],
            vec!["new finding".to_string()],
            vec!["question for worker-late-result".to_string()],
            Some("revised-report.md".to_string()),
        )
        .unwrap()
        .with_evidence(vec![
            DispatchEvidence::file(EvidenceKind::ImageAfter, "After", evidence_rel.clone()).unwrap(),
        ]),
    );
    f.api.store.save_dispatch(&changed).unwrap();

    let resurfaced = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&resurfaced), [dispatch_id]);
    let row = &resurfaced["completions"][0];
    let r2 = row["revision"].as_u64().unwrap();
    assert!(r2 > r1);
    assert_eq!(row["dispatch"]["result"]["summary"], "revised summary");
    assert_eq!(row["dispatch"]["result"]["findings"], json!(["new finding"]));
    let evidence = &row["dispatch"]["result"]["evidence"][0];
    assert_eq!(evidence["kind"], "image_after");
    assert_eq!(evidence["path"], evidence_rel.as_str());
    assert_eq!(evidence["available"], true);
    assert_eq!(evidence["size"], 5);

    let (status, stale) = ack(&f.api, &f.worker, dispatch_id, r1);
    assert_eq!(status, 409, "{stale}");
    assert_eq!(
        completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))),
        [dispatch_id],
        "the stale acknowledgement cannot hide the revised result and evidence"
    );
    let (status, acked) = ack(&f.api, &f.worker, dispatch_id, r2);
    assert_eq!(status, 200, "{acked}");
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty());
    let listed = get(&f.api, &format!("/dispatches/{dispatch_id}"));
    assert_eq!(listed["result"]["summary"], "revised summary");
    assert_eq!(listed["result"]["evidence"][0]["path"], evidence_rel.as_str());
    assert_eq!(listed["applied"], false);
}

#[test]
fn a_legacy_settled_dispatch_without_a_revision_acknowledges_and_bumps_on_change() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let legacy_id = "worker-legacy";
    let legacy = format!(
        "id = \"{legacy_id}\"\nbot = \"{}\"\nthread = \"{}\"\nproject = \"{}\"\nassignment = \"legacy work\"\nstate = \"settled\"\nat = \"2026-12-20T12:00:00.000Z\"\nbranch = \"omp/task/{legacy_id}\"\n\n[result]\nsummary = \"legacy summary\"\nchanged = [\"src/lib.rs\"]\n",
        f.worker, f.worker_alpha_thread, f.alpha
    );
    std::fs::write(
        f.state.join("dispatches").join(format!("{legacy_id}.toml")),
        legacy,
    )
    .unwrap();
    let inbox = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&inbox), [legacy_id]);
    let row = &inbox["completions"][0];
    assert_eq!(row["revision"], 0, "a legacy file reads as revision 0");
    assert_eq!(row["dispatch"]["result"]["summary"], "legacy summary");
    let (status, acked) = ack(&f.api, &f.worker, legacy_id, 0);
    assert_eq!(status, 200, "{acked}");
    assert_eq!(acked["revision"], 0);
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty());

    let mut loaded = f
        .api
        .store
        .dispatch(&Id::parse(legacy_id).unwrap())
        .unwrap();
    assert_eq!(loaded.revision(), 0);
    loaded
        .record_pull("https://github.com/example/repo/pull/33", 33)
        .unwrap();
    let saved = f.api.store.save_dispatch(&loaded).unwrap();
    assert_eq!(saved.revision(), 1, "the first content change bumps a legacy record");
    let resurfaced = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&resurfaced), [legacy_id]);
    assert_eq!(resurfaced["completions"][0]["revision"], 1);
    assert_eq!(
        resurfaced["completions"][0]["dispatch"]["pull"]["number"],
        33
    );
    let (status, stale) = ack(&f.api, &f.worker, legacy_id, 0);
    assert_eq!(status, 409, "{stale}");
    let (status, acked) = ack(&f.api, &f.worker, legacy_id, 1);
    assert_eq!(status, 200, "{acked}");
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty());
}

#[test]
fn acknowledgement_validates_ownership_settlement_and_request_body() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let worker_done = settled_dispatch(
        "worker-settled",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        9_000,
    );
    f.api.store.save_dispatch(&worker_done).unwrap();
    let root_done = settled_dispatch(
        "root-settled",
        &f.root,
        Some(&f.root_thread),
        None,
        9_100,
    );
    f.api.store.save_dispatch(&root_done).unwrap();
    let queued = started_dispatch(
        "worker-queued",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        9_200,
    );
    f.api.store.save_dispatch(&queued).unwrap();
    let mut failed = started_dispatch(
        "worker-failed",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        9_300,
    );
    failed.fail("the engine stopped", None).unwrap();
    f.api.store.save_dispatch(&failed).unwrap();
    let mut cancelled = started_dispatch(
        "worker-cancelled",
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        9_350,
    );
    cancelled.cancel("stopped").unwrap();
    f.api.store.save_dispatch(&cancelled).unwrap();

    let worker_inbox = get(&f.api, &format!("/bots/{}/inbox", f.worker));
    assert_eq!(completion_ids(&worker_inbox), ["worker-settled"]);
    let worker_revision = worker_inbox["completions"][0]["revision"].as_u64().unwrap();
    let root_inbox = get(&f.api, &format!("/bots/{}/inbox", f.root));
    assert_eq!(completion_ids(&root_inbox), ["root-settled"]);
    let root_revision = root_inbox["completions"][0]["revision"].as_u64().unwrap();
    let alpha_inbox = get(&f.api, &format!("/bots/{}/inbox", f.alpha_bot));
    assert!(completion_ids(&alpha_inbox).is_empty());

    let (status, missing_bot) = ack(&f.api, "missing-bot", "worker-settled", worker_revision);
    assert_eq!(status, 404, "{missing_bot}");
    let (status, missing_dispatch) = ack(&f.api, &f.worker, "missing-dispatch", 1);
    assert_eq!(status, 404, "{missing_dispatch}");
    let (status, wrong_bot) = ack(&f.api, &f.root, "worker-settled", worker_revision);
    assert_eq!(status, 404, "{wrong_bot}");
    let (status, wrong_owner) = ack(&f.api, &f.worker, "root-settled", root_revision);
    assert_eq!(status, 404, "{wrong_owner}");
    assert_eq!(
        completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))),
        ["worker-settled"],
        "a wrong-bot acknowledgement changes nothing"
    );
    assert_eq!(
        completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.root))),
        ["root-settled"]
    );

    for nonterminal in ["worker-queued", "worker-failed", "worker-cancelled"] {
        let revision = f
            .api
            .store
            .dispatch(&Id::parse(nonterminal).unwrap())
            .unwrap()
            .revision();
        let (status, refused) = ack(&f.api, &f.worker, nonterminal, revision);
        assert_eq!(status, 409, "{nonterminal}: {refused}");
        assert!(refused["error"].as_str().unwrap().contains("only settled"));
    }

    let path = format!("/bots/{}/inbox/completions/worker-settled/ack", f.worker);
    for body in [
        "",
        "not json",
        "{}",
        r#"{"revision":"1"}"#,
        r#"{"revision":-1}"#,
        r#"{"revision":1.5}"#,
        "[1]",
    ] {
        let (status, error) = call(&f.api, "POST", &path, body);
        assert_eq!(status, 400, "body {body:?}: {error}");
    }
    assert_eq!(
        completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))),
        ["worker-settled"]
    );

    let (status, acked) = ack(&f.api, &f.worker, "worker-settled", worker_revision);
    assert_eq!(status, 200, "{acked}");
    let (status, acked_root) = ack(&f.api, &f.root, "root-settled", root_revision);
    assert_eq!(status, 200, "{acked_root}");
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty());
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.root))).is_empty());
}

#[test]
fn concurrent_acknowledgements_are_idempotent_and_stale_requests_cannot_hide_newer_content() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let dispatch_id = "worker-race";
    let base = settled_dispatch(
        dispatch_id,
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        10_000,
    );
    f.api.store.save_dispatch(&base).unwrap();
    let r1 = f
        .api
        .store
        .dispatch(&Id::parse(dispatch_id).unwrap())
        .unwrap()
        .revision();
    let mut late = f
        .api
        .store
        .dispatch(&Id::parse(dispatch_id).unwrap())
        .unwrap();
    late.record_pull("https://github.com/example/repo/pull/21", 21)
        .unwrap();
    f.api.store.save_dispatch(&late).unwrap();
    let r2 = f
        .api
        .store
        .dispatch(&Id::parse(dispatch_id).unwrap())
        .unwrap()
        .revision();
    assert!(r2 > r1);
    assert_eq!(
        completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))),
        [dispatch_id]
    );

    let barrier = Arc::new(Barrier::new(2));
    let current_api = Arc::clone(&f.api);
    let current_barrier = Arc::clone(&barrier);
    let current_bot = f.worker.clone();
    let current_id = dispatch_id.to_string();
    let current = thread::spawn(move || {
        current_barrier.wait();
        ack(&current_api, &current_bot, &current_id, r2)
    });
    let stale_api = Arc::clone(&f.api);
    let stale_barrier = Arc::clone(&barrier);
    let stale_bot = f.worker.clone();
    let stale_id = dispatch_id.to_string();
    let stale = thread::spawn(move || {
        stale_barrier.wait();
        ack(&stale_api, &stale_bot, &stale_id, r1)
    });
    let (status_current, body_current) = current.join().unwrap();
    let (status_stale, body_stale) = stale.join().unwrap();
    assert_eq!(status_current, 200, "{body_current}");
    assert_eq!(status_stale, 409, "{body_stale}");
    assert!(
        completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty(),
        "the current revision is acknowledged and the stale request hid nothing"
    );
    let stored = get(&f.api, &format!("/dispatches/{dispatch_id}"));
    assert_eq!(stored["pull"]["number"], 21);
    assert_eq!(
        stored["pull"]["url"],
        "https://github.com/example/repo/pull/21"
    );

    let retry_id = "worker-retry";
    let retry = settled_dispatch(
        retry_id,
        &f.worker,
        Some(&f.worker_alpha_thread),
        Some(&f.alpha),
        10_500,
    );
    f.api.store.save_dispatch(&retry).unwrap();
    let retry_revision = get(&f.api, &format!("/bots/{}/inbox", f.worker))
        ["completions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["dispatch"]["id"] == retry_id)
        .unwrap()["revision"]
        .as_u64()
        .unwrap();
    let retry_barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let api = Arc::clone(&f.api);
        let barrier = Arc::clone(&retry_barrier);
        let bot = f.worker.clone();
        let id = retry_id.to_string();
        handles.push(thread::spawn(move || {
            barrier.wait();
            ack(&api, &bot, &id, retry_revision)
        }));
    }
    for handle in handles {
        let (status, body) = handle.join().unwrap();
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["revision"], retry_revision);
    }
    assert!(completion_ids(&get(&f.api, &format!("/bots/{}/inbox", f.worker))).is_empty());
    let ack_dir = f.state.join("bots").join(&f.worker).join("dispatch-acks");
    let copies = std::fs::read_dir(&ack_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{retry_id}-"))
        })
        .count();
    assert_eq!(copies, 1, "concurrent retries persist one acknowledgement");
}

#[test]
fn inbox_wait_orders_handshake_before_get_and_surfaces_changed_timeout_and_reset() {
    use std::time::{Duration, Instant};

    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let _ = &f.alpha_bot;
    let _ = &f.worker_beta_thread;

    let handshake = get(&f.api, &format!("/bots/{}/inbox/wait", f.root));
    assert_eq!(handshake["bot"], f.root.as_str());
    assert_eq!(handshake["reason"], "handshake");
    assert_eq!(handshake["timeout_ms"], 8_000);
    let cursor = handshake["cursor"].as_str().unwrap().to_string();
    assert!(handshake.get("asks").is_none(), "wait is never a snapshot");
    assert!(handshake.get("completions").is_none());

    let clamped = get(
        &f.api,
        &format!("/bots/{}/inbox/wait?timeout_ms=999999", f.root),
    );
    assert_eq!(clamped["reason"], "handshake");
    assert_eq!(clamped["timeout_ms"], 30_000);

    let root_thread = Id::parse(&f.root_thread).unwrap();
    f.api
        .store
        .save_ask(
            &Id::parse(&f.root).unwrap(),
            &root_thread,
            &open_ask("between-cursor-and-get", 9_000, "Arrived during GET"),
        )
        .unwrap();
    let changed = get(
        &f.api,
        &format!("/bots/{}/inbox/wait?since={cursor}&timeout_ms=1000", f.root),
    );
    assert_eq!(changed["reason"], "changed");
    assert_ne!(changed["cursor"], cursor.as_str());
    let after_get = get(&f.api, &format!("/bots/{}/inbox", f.root));
    assert!(ids(&after_get).contains(&"between-cursor-and-get"));

    let next = changed["cursor"].as_str().unwrap().to_string();
    let started = Instant::now();
    let timeout = get(
        &f.api,
        &format!("/bots/{}/inbox/wait?since={next}&timeout_ms=60", f.root),
    );
    assert_eq!(timeout["reason"], "timeout");
    assert_eq!(timeout["cursor"], next.as_str());
    assert!(started.elapsed() >= Duration::from_millis(45));
    assert!(started.elapsed() < Duration::from_secs(1));

    let foreign = get(
        &f.api,
        &format!(
            "/bots/{}/inbox/wait?since=i1:old-epoch:{}:0&timeout_ms=0",
            f.root, f.root
        ),
    );
    assert_eq!(foreign["reason"], "reset");
    let (epoch, rest) = next.strip_prefix("i1:").unwrap().split_once(':').unwrap();
    let (bot, _) = rest.rsplit_once(':').unwrap();
    let future = get(
        &f.api,
        &format!(
            "/bots/{}/inbox/wait?since=i1:{epoch}:{bot}:99&timeout_ms=0",
            f.root
        ),
    );
    assert_eq!(future["reason"], "reset");

    let (status, _) = call(
        &f.api,
        "GET",
        &format!(
            "/bots/{}/inbox/wait?since=not-a-cursor&timeout_ms=0",
            f.root
        ),
        "",
    );
    assert_eq!(status, 400);
    let (status, _) = call(
        &f.api,
        "GET",
        &format!("/bots/{}/inbox/wait?timeout_ms=-1", f.root),
        "",
    );
    assert_eq!(status, 400);
    let (status, _) = call(
        &f.api,
        "GET",
        &format!("/bots/{}/inbox/wait?timeout_ms=", f.root),
        "",
    );
    assert_eq!(status, 400);
    let (status, _) = call(&f.api, "GET", "/bots/missing-bot/inbox/wait", "");
    assert_eq!(status, 404);

    let second_handshake = get(&f.api, &format!("/bots/{}/inbox/wait", f.root));
    let since = second_handshake["cursor"].as_str().unwrap().to_string();
    let api = Arc::clone(&f.api);
    let path = format!("/bots/{}/inbox/wait?since={since}&timeout_ms=5000", f.root);
    let waiter = thread::spawn(move || {
        let started = Instant::now();
        let (_, outcome) = call(&api, "GET", &path, "");
        (outcome, started.elapsed())
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while f.api.store.changes().waiters() == 0 {
        assert!(Instant::now() < deadline, "wait never registered");
        thread::sleep(Duration::from_millis(5));
    }
    f.api
        .store
        .save_ask(
            &Id::parse(&f.root).unwrap(),
            &root_thread,
            &open_ask("wakes-blocked-wait", 9_500, "Arrived while waiting"),
        )
        .unwrap();
    let (outcome, elapsed) = waiter.join().unwrap();
    assert_eq!(outcome["reason"], "changed");
    assert!(
        elapsed < Duration::from_secs(1),
        "blocked wait woke in {elapsed:?}"
    );
}

#[test]
fn inbox_wait_caps_waiters_and_releases_a_disconnected_wait() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp);
    let _ = &f.alpha_bot;
    let _ = &f.worker_beta_thread;
    let root_thread = Id::parse(&f.root_thread).unwrap();
    let cursor = get(&f.api, &format!("/bots/{}/inbox/wait", f.root))["cursor"]
        .as_str()
        .unwrap()
        .to_string();

    let mut handles = Vec::new();
    for _ in 0..monkey_app::INBOX_WAIT_MAX_WAITERS {
        let api = Arc::clone(&f.api);
        let path = format!(
            "/bots/{}/inbox/wait?since={cursor}&timeout_ms=10000",
            f.root
        );
        handles.push(thread::spawn(move || call(&api, "GET", &path, "")));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while f.api.store.changes().waiters() < monkey_app::INBOX_WAIT_MAX_WAITERS {
        assert!(Instant::now() < deadline, "waiters never reached the cap");
        thread::sleep(Duration::from_millis(5));
    }
    let (status, body) = call(
        &f.api,
        "GET",
        &format!("/bots/{}/inbox/wait?since={cursor}&timeout_ms=5000", f.root),
        "",
    );
    assert_eq!(status, 503, "{body}");
    assert!(body["error"].as_str().unwrap().contains("capacity"));

    f.api
        .store
        .save_ask(
            &Id::parse(&f.root).unwrap(),
            &root_thread,
            &open_ask("wake-cap", 9_700, "Wake every waiter"),
        )
        .unwrap();
    for handle in handles {
        let (status, body) = handle.join().unwrap();
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["reason"], "changed");
    }
    assert_eq!(f.api.store.changes().waiters(), 0);

    let current = get(&f.api, &format!("/bots/{}/inbox/wait", f.root))["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let api = Arc::clone(&f.api);
    let path = format!(
        "/bots/{}/inbox/wait?since={current}&timeout_ms=30000",
        f.root
    );
    let disconnected = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&disconnected);
    let started = Instant::now();
    let waiter = thread::spawn(move || {
        let request = Request {
            method: "GET".into(),
            path,
            body: String::new(),
            authorization: None,
        };
        let response = api.handle_while_connected(&request, &|| flag.load(Ordering::SeqCst));
        let value: Value = serde_json::from_str(&response.text_of()).unwrap_or(Value::Null);
        (response.status, value)
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while f.api.store.changes().waiters() == 0 {
        assert!(Instant::now() < deadline, "wait never registered");
        thread::sleep(Duration::from_millis(5));
    }
    disconnected.store(true, Ordering::SeqCst);
    let (status, body) = waiter.join().unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["reason"], "timeout");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(
        f.api.store.changes().waiters(),
        0,
        "disconnect released the slot"
    );
}
