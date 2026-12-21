//! `GET /briefing`: the grounded root projection over persisted home facts
//! and dispatch results with recorded linked pull references only. Covers the
//! empty daemon, a populated daemon (child routing, evidence, draft references,
//! no GitHub calls and no mutation), recorded-link bounds/unknown status, an
//! unaddressable recorded link and a store read failure.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use monkey_app::ports::{
    Engine, EngineError, GitHub, GitHubError, PullChecks, PullComments, PullOverview, Session,
    SessionRequest,
};
use monkey_app::{Live, ProjectStore, use_cases};
use monkey_domain::{
    Ask, Dispatch, DispatchEngine, DispatchEvidence, DispatchResult, Evidence as ProposalEvidence,
    EvidenceKind, EvidenceSource, Id, Issue, IssuePriority, IssueStatus, Proposal, Timestamp,
};
use monkey_fs::FsStore;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::http::Request;
use serde_json::{Value, json};
use tempfile::TempDir;

struct QuietEngine;

impl Engine for QuietEngine {
    fn open(&self, _request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Err(EngineError::Unconfigured(
            "a briefing reads state, it starts no turn".to_string(),
        ))
    }
}

#[derive(Default)]
struct ObservedGitHub {
    calls: Mutex<Vec<String>>,
}

impl ObservedGitHub {
    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl GitHub for ObservedGitHub {
    fn pull(&self, repo: &str, number: u64) -> Result<PullOverview, GitHubError> {
        self.record(format!("pull {repo}#{number}"));
        Err(GitHubError::Refused(
            "GET /briefing must not call GitHub".to_string(),
        ))
    }

    fn checks(&self, repo: &str, number: u64) -> Result<PullChecks, GitHubError> {
        self.record(format!("checks {repo}#{number}"));
        Err(GitHubError::Refused(
            "GET /briefing must not call GitHub".to_string(),
        ))
    }

    fn comments(&self, repo: &str, number: u64) -> Result<PullComments, GitHubError> {
        self.record(format!("comments {repo}#{number}"));
        Err(GitHubError::Refused(
            "GET /briefing must not call GitHub".to_string(),
        ))
    }

    fn open_draft(
        &self,
        repo: &str,
        _title: &str,
        _body: &str,
        _base: &str,
        _head: &str,
    ) -> Result<PullOverview, GitHubError> {
        self.record(format!("open_draft {repo}"));
        Err(GitHubError::Refused(
            "GET /briefing must not call GitHub".to_string(),
        ))
    }

    fn comment(&self, repo: &str, number: u64, _body: &str) -> Result<String, GitHubError> {
        self.record(format!("comment {repo}#{number}"));
        Err(GitHubError::Refused(
            "GET /briefing must not call GitHub".to_string(),
        ))
    }

    fn edit(
        &self,
        repo: &str,
        number: u64,
        _title: Option<&str>,
        _body: Option<&str>,
    ) -> Result<PullOverview, GitHubError> {
        self.record(format!("edit {repo}#{number}"));
        Err(GitHubError::Refused(
            "GET /briefing must not call GitHub".to_string(),
        ))
    }
}

struct Fixture {
    api: Arc<Api>,
    github: Arc<ObservedGitHub>,
    root: Id,
    root_thread: Id,
    project: Option<Id>,
    project_bot: Option<Id>,
    project_thread: Option<Id>,
}

fn fixture(tmp: &TempDir, with_project: bool) -> Fixture {
    let state = tmp.path().join("state");
    let store = Arc::new(FsStore::open(&state).unwrap());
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
        .find(|named| named.bot == *root.id() && named.project.is_none())
        .expect("the root bot has a projectless thread")
        .thread;
    let (project, project_bot, project_thread) = if with_project {
        let folder = tmp.path().join("demo");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
        let project =
            use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap()).unwrap();
        let first = store.roster(project.id()).unwrap().remove(0);
        (
            Some(project.id().clone()),
            Some(first.bot.clone()),
            Some(first.thread.clone()),
        )
    } else {
        (None, None, None)
    };
    let github = Arc::new(ObservedGitHub::default());
    let github_dyn: Arc<dyn GitHub> = github.clone();
    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&store),
        Arc::new(SystemClock),
        None,
    ));
    let image = Arc::new(monkeyd::Images::new(store.root()));
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store,
        engine: Arc::new(QuietEngine),
        omp: None,
        binding: None,
        clock: Arc::new(SystemClock),
        live: Arc::new(Live::new()),
        dispatches,
        image,
        github: github_dyn,
    });
    Fixture {
        api,
        github,
        root: root.id().clone(),
        root_thread,
        project,
        project_bot,
        project_thread,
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

fn stamp(offset_ms: u64) -> Timestamp {
    Timestamp::from_millis(1_700_000_000_000 + offset_ms)
}

fn ask(id: &str, offset_ms: u64, title: &str) -> Ask {
    Ask::new(
        Id::parse(id).unwrap(),
        stamp(offset_ms),
        title,
        None,
        vec!["Yes".into(), "No".into()],
    )
    .unwrap()
}

fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .to_string();
                out.push((rel, fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn empty_daemon_serves_a_well_formed_briefing_without_inventing_data() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, false);
    let briefing = get(&f.api, "/briefing");

    assert_eq!(briefing["briefing_version"], json!(1));
    assert!(briefing["generated_at"].is_string());
    assert_eq!(briefing["root"]["bot"], json!(f.root.as_str()));
    assert!(briefing["root"]["name"].is_string());
    assert!(briefing["root"]["catch_up"].is_string());
    assert!(briefing["root"]["updated_at"].is_string());
    assert!(briefing["needs"]["asks"].as_array().unwrap().is_empty());
    assert!(briefing["needs"]["proposals"].as_array().unwrap().is_empty());
    assert_eq!(briefing["child_routing"]["open_child_asks"], json!(0));
    assert!(briefing["child_routing"]["note"].is_string());

    let bots = briefing["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0]["id"], json!(f.root.as_str()));
    assert_eq!(bots[0]["is_root"], json!(true));
    assert_eq!(bots[0]["threads"][0]["id"], json!(f.root_thread.as_str()));

    assert!(briefing["projects"].as_array().unwrap().is_empty());
    assert!(briefing["active_dispatches"].as_array().unwrap().is_empty());
    assert!(briefing["completed"].as_array().unwrap().is_empty());
    assert!(briefing["linked_pulls"].as_array().unwrap().is_empty());
    assert!(briefing.get("pulls").is_none());

    assert_eq!(briefing["coverage"]["state"]["status"], json!("ok"));
    assert!(briefing["coverage"]["state"]["read_at"].is_string());
    let github = &briefing["coverage"]["github_pulls"];
    assert_eq!(github["availability"], json!("via_daemon_pull_routes"));
    assert_eq!(github["read_via_daemon"], json!(true));
    assert_eq!(github["read_in_briefing"], json!(false));
    assert_eq!(github["fetched"], json!(false));
    assert_eq!(github["auth_checked"], json!(false));
    assert_eq!(github["linked_refs"], json!(0));
    assert_eq!(github["addressable_refs"], json!(0));
    assert_eq!(github["unaddressable_refs"], json!(0));
    assert_eq!(github["routes"]["list"], json!("GET /pulls"));
    assert_eq!(github["routes"]["overview"], json!("POST /pulls/get"));
    assert_eq!(github["routes"]["checks"], json!("POST /pulls/checks"));
    assert!(
        github["note"]
            .as_str()
            .unwrap()
            .contains("does not check whether gh is installed"),
        "{github}"
    );
    assert_eq!(
        briefing["coverage"]["external_trackers"]["available"],
        json!(false)
    );
    assert_eq!(
        briefing["coverage"]["communications"]["available"],
        json!(false)
    );
    assert!(
        briefing["coverage"].get("external_integrations").is_none(),
        "the ambiguous external_integrations flag is replaced"
    );
    assert_eq!(briefing["coverage"]["model_generated"]["included"], json!(false));
    assert_eq!(
        briefing["coverage"]["model_generated"]["suggestions_included"],
        json!(false)
    );
    let limits = briefing["coverage"]["limitations"].as_array().unwrap();
    assert!(!limits.is_empty());
    assert!(
        limits
            .iter()
            .any(|line| line.as_str().unwrap().contains("suggestions"))
    );
    assert!(
        limits
            .iter()
            .any(|line| line.as_str().unwrap().contains("no GitHub or gh call"))
    );
    assert!(
        briefing.get("suggestions").is_none(),
        "the briefing never fabricates suggestions"
    );
    assert!(
        f.github.calls().is_empty(),
        "briefing performs no GitHub reads"
    );
}

#[test]
fn briefing_grounds_child_routing_issues_completed_evidence_and_linked_refs() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, true);
    let store = Arc::clone(&f.api.store);
    let project = f.project.clone().unwrap();
    let project_bot = f.project_bot.clone().unwrap();
    let project_thread = f.project_thread.clone().unwrap();
    let project_name = store.project(&project).unwrap().name().to_string();

    let pr_a = "https://github.com/acme/demo/pull/12";
    let pr_b = "https://github.com/acme/demo/pull/99";

    let mut open_issue = Issue::new(
        Id::parse("issue-open").unwrap(),
        f.root.clone(),
        "Open issue",
        "the open goal",
    )
    .unwrap();
    open_issue.set_status(IssueStatus::InProgress, stamp(50));
    open_issue.set_priority(Some(IssuePriority::High));
    open_issue.set_labels(["ci", "backend"]);
    open_issue.set_assignee(Some(project_bot.clone()));
    open_issue.link_pull_request(pr_b).unwrap();
    store.save_issue(&project, &open_issue).unwrap();

    let mut done_issue = Issue::new(
        Id::parse("issue-done").unwrap(),
        f.root.clone(),
        "Done issue",
        "the done goal",
    )
    .unwrap();
    done_issue.set_status(IssueStatus::Done, stamp(500));
    done_issue.link_pull_request(pr_a).unwrap();
    store.save_issue(&project, &done_issue).unwrap();

    let root_ask = ask("root-ask", 1_000, "Create a CI bot?");
    store.save_ask(&f.root, &f.root_thread, &root_ask).unwrap();
    let proposal_evidence = vec![
        ProposalEvidence::new(
            EvidenceSource::Thread {
                thread: f.root_thread.clone(),
                entry: Id::parse("entry-1").unwrap(),
            },
            stamp(300),
            "Saw the same CI fix again",
        )
        .unwrap(),
        ProposalEvidence::new(
            EvidenceSource::Dispatch(Id::parse("dispatch-1").unwrap()),
            stamp(400),
            "The fix ran by hand",
        )
        .unwrap(),
    ];
    let proposal = Proposal::start(
        Id::parse("proposal-1").unwrap(),
        "ci",
        proposal_evidence,
        "charter",
        root_ask.id().clone(),
    )
    .unwrap()
    .with_name("CI bot")
    .unwrap()
    .with_proposer(f.root.clone())
    .with_created(stamp(900));
    store.save_proposal(&f.root, &proposal).unwrap();
    let child_ask = ask("child-ask", 1_500, "Should I touch the tests?");
    store
        .save_ask(&project_bot, &project_thread, &child_ask)
        .unwrap();

    let evidence_path = "dispatches/dispatch-1/evidence/before.png".to_string();
    let captured = store.root().join(&evidence_path);
    fs::create_dir_all(captured.parent().unwrap()).unwrap();
    fs::write(&captured, b"before").unwrap();
    let result = DispatchResult::new(
        "Fixed the bug\nMore detail that is not the summary line.",
        vec!["src/lib.rs".into()],
        vec!["Found the race".into()],
        vec!["Should I make the PR ready?".into()],
        Some("report.md".into()),
    )
    .unwrap()
    .with_evidence(vec![
        DispatchEvidence::file(EvidenceKind::ImageBefore, "Before", evidence_path.clone()).unwrap(),
        DispatchEvidence::text(EvidenceKind::DiagramAfter, "Flow", "a -> b").unwrap(),
        DispatchEvidence::file(
            EvidenceKind::ImageAfter,
            "After",
            "dispatches/dispatch-1/evidence/missing.png",
        )
        .unwrap(),
    ]);
    let mut settled = Dispatch::start(
        Id::parse("dispatch-1").unwrap(),
        project_bot.clone(),
        Some(project_thread.clone()),
        Some(project.clone()),
        "Fix the bug",
        stamp(600),
    )
    .unwrap();
    settled
        .begin(DispatchEngine::new("session-1").unwrap())
        .unwrap();
    settled.tie(Id::parse("issue-done").unwrap()).unwrap();
    settled
        .settle(
            result,
            Some(0.42),
            Some("omp/task/dispatch-1".into()),
            Some("report.md".into()),
        )
        .unwrap();
    settled.record_pull(pr_a, 12).unwrap();
    settled.mark_applied().unwrap();
    let settled = settled.with_duration_ms(Some(1_234));
    store.save_dispatch(&settled).unwrap();

    let mut running = Dispatch::start(
        Id::parse("dispatch-active").unwrap(),
        project_bot.clone(),
        Some(project_thread.clone()),
        Some(project.clone()),
        "Work the open issue",
        stamp(700),
    )
    .unwrap();
    running
        .begin(DispatchEngine::new("session-2").unwrap())
        .unwrap();
    running.tie(Id::parse("issue-open").unwrap()).unwrap();
    store.save_dispatch(&running).unwrap();

    let before = tree(store.root());
    let briefing = get(&f.api, "/briefing");
    let after = tree(store.root());
    assert_eq!(before, after, "GET /briefing must not mutate state");

    let asks = briefing["needs"]["asks"].as_array().unwrap();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0]["id"], json!("root-ask"));
    assert_eq!(asks[0]["thread"], json!(f.root_thread.as_str()));
    assert_eq!(asks[0]["proposal"]["id"], json!("proposal-1"));
    assert_eq!(asks[0]["proposal"]["pattern"], json!("ci"));
    assert_eq!(asks[0]["proposal"]["evidence"].as_array().unwrap().len(), 2);
    assert_eq!(briefing["needs"]["proposals"].as_array().unwrap().len(), 1);
    assert_eq!(briefing["child_routing"]["open_child_asks"], json!(1));
    assert!(
        !asks.iter().any(|row| row["id"] == json!("child-ask")),
        "child asks stay routed to their parent"
    );

    let bots = briefing["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 2);
    assert_eq!(bots[0]["id"], json!(f.root.as_str()));
    let project_bot_row = bots
        .iter()
        .find(|bot| bot["id"] == json!(project_bot.as_str()))
        .unwrap();
    assert_eq!(project_bot_row["kind"], json!("project"));
    let project_thread_row = project_bot_row["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|thread| thread["id"] == json!(project_thread.as_str()))
        .unwrap();
    assert_eq!(project_thread_row["open_asks"], json!(1));
    assert_eq!(project_thread_row["status"], json!("waiting"));

    let projects = briefing["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    let issues = projects[0]["issues"].as_array().unwrap();
    let open_row = issues
        .iter()
        .find(|row| row["id"] == json!("issue-open"))
        .unwrap();
    assert_eq!(
        open_row["qualified_id"],
        json!(format!("{}/issue-open", project.as_str()))
    );
    assert_eq!(open_row["status"], json!("in_progress"));
    assert_eq!(open_row["assignee"], json!(project_bot.as_str()));
    assert_eq!(open_row["priority"], json!("high"));
    assert_eq!(open_row["labels"], json!(["ci", "backend"]));
    assert_eq!(open_row["dispatch_running"], json!(true));
    assert_eq!(open_row["pull_request"], json!(pr_b));
    let completed_issue = projects[0]["recently_completed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!("issue-done"))
        .unwrap();
    assert_eq!(completed_issue["project"], json!(project.as_str()));
    assert_eq!(completed_issue["project_name"], json!(project_name));
    assert_eq!(completed_issue["status"], json!("done"));
    assert_eq!(completed_issue["pull_request"], json!(pr_a));
    assert!(completed_issue["completed_at"].is_string());

    let active = briefing["active_dispatches"].as_array().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["id"], json!("dispatch-active"));
    assert_eq!(active[0]["state"], json!("running"));

    let completed = briefing["completed"].as_array().unwrap();
    assert_eq!(completed.len(), 1);
    let row = &completed[0];
    assert_eq!(row["dispatch"]["id"], json!("dispatch-1"));
    assert_eq!(row["dispatch"]["state"], json!("settled"));
    assert_eq!(row["dispatch"]["applied"], json!(true));
    assert_eq!(row["dispatch"]["cost"], json!(0.42));
    assert_eq!(row["dispatch"]["duration_ms"], json!(1234));
    assert_eq!(row["dispatch"]["summary"], json!("Fixed the bug"));
    assert_eq!(
        row["dispatch"]["result"]["summary"],
        json!("Fixed the bug\nMore detail that is not the summary line.")
    );
    assert_eq!(row["dispatch"]["result"]["changed"], json!(["src/lib.rs"]));
    assert_eq!(
        row["dispatch"]["result"]["findings"],
        json!(["Found the race"])
    );
    assert_eq!(
        row["dispatch"]["result"]["questions"],
        json!(["Should I make the PR ready?"])
    );
    assert_eq!(row["dispatch"]["result"]["report"], json!("report.md"));
    let evidence = row["dispatch"]["result"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 3);
    assert_eq!(evidence[0]["index"], json!(0));
    assert_eq!(evidence[0]["kind"], json!("image_before"));
    assert_eq!(evidence[0]["label"], json!("Before"));
    assert_eq!(evidence[0]["size"], json!(6));
    assert_eq!(evidence[0]["available"], json!(true));
    assert_eq!(evidence[0]["path"], json!(evidence_path));
    assert_eq!(
        evidence[0]["url"],
        json!("/dispatches/dispatch-1/evidence/0")
    );
    assert_eq!(
        evidence[0]["raw_url"],
        json!("/dispatches/dispatch-1/evidence/0/raw")
    );
    assert_eq!(evidence[1]["content"], json!("a -> b"));
    assert_eq!(evidence[1]["size"], json!(6));
    assert_eq!(evidence[1]["available"], json!(true));
    assert_eq!(evidence[1]["raw_url"], Value::Null);
    assert_eq!(evidence[2]["kind"], json!("image_after"));
    assert!(evidence[2]["size"].is_null());
    assert_eq!(evidence[2]["available"], json!(false));
    assert_eq!(
        evidence[2]["url"],
        json!("/dispatches/dispatch-1/evidence/2")
    );
    assert_eq!(row["dispatch"]["pull"]["url"], json!(pr_a));
    assert_eq!(row["dispatch"]["pull"]["number"], json!(12));
    assert_eq!(row["dispatch"]["pull"]["repo"], json!("acme/demo"));
    assert!(
        row["dispatch"]["pull"].get("state").is_none(),
        "a recorded pull link carries no PR state"
    );
    assert!(row["dispatch"]["pull"].get("draft").is_none());
    assert_eq!(row["issue"]["id"], json!("issue-done"));
    assert_eq!(
        row["issue"]["qualified_id"],
        json!(format!("{}/issue-done", project.as_str()))
    );
    assert_eq!(row["issue"]["status"], json!("done"));

    // Recorded PR links are deduplicated and never fetched or given a state.
    let linked = briefing["linked_pulls"].as_array().unwrap();
    assert_eq!(linked.len(), 2, "{linked:?}");
    for url in [pr_a, pr_b] {
        let pull = linked
            .iter()
            .find(|pull| pull["url"] == json!(url))
            .unwrap();
        assert_eq!(pull["repo"], json!("acme/demo"));
        assert_eq!(pull["status"], json!("unknown"));
        assert_eq!(pull["fetched"], json!(false));
        assert_eq!(pull["valid_github_url"], json!(true));
        for absent in ["title", "state", "draft", "checks", "error", "fetched_at"] {
            assert!(
                pull.get(absent).is_none(),
                "linked PR references must not claim {absent}: {pull}"
            );
        }
    }
    let pull_a = linked
        .iter()
        .find(|pull| pull["url"] == json!(pr_a))
        .unwrap();
    assert_eq!(pull_a["number"], json!(12));
    let pull_b = linked
        .iter()
        .find(|pull| pull["url"] == json!(pr_b))
        .unwrap();
    assert_eq!(pull_b["number"], json!(99));

    let github = &briefing["coverage"]["github_pulls"];
    assert_eq!(github["linked_refs"], json!(2));
    assert_eq!(github["addressable_refs"], json!(2));
    assert_eq!(github["unaddressable_refs"], json!(0));
    assert_eq!(github["fetched"], json!(false));
    assert_eq!(github["auth_checked"], json!(false));
    assert_eq!(github["read_in_briefing"], json!(false));
    assert_eq!(github["read_via_daemon"], json!(true));
    assert_eq!(briefing["coverage"]["external_trackers"]["available"], json!(false));
    assert_eq!(briefing["coverage"]["communications"]["available"], json!(false));
    assert!(
        f.github.calls().is_empty(),
        "briefing performs no GitHub calls even with linked references"
    );
}

#[test]
fn briefing_returns_all_recorded_linked_refs_without_github_calls() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, true);
    let store = Arc::clone(&f.api.store);
    let project = f.project.clone().unwrap();
    for number in 1..=26_u64 {
        let mut issue = Issue::new(
            Id::parse(format!("issue-{number:02}")).unwrap(),
            f.root.clone(),
            format!("Issue {number}"),
            "",
        )
        .unwrap();
        issue
            .link_pull_request(&format!("https://github.com/acme/demo/pull/{number}"))
            .unwrap();
        store.save_issue(&project, &issue).unwrap();
    }

    let briefing = get(&f.api, "/briefing");
    let linked = briefing["linked_pulls"].as_array().unwrap();
    assert_eq!(linked.len(), 26, "recorded references are not truncated by a fetch cap");
    assert!(
        linked
            .iter()
            .any(|pull| pull["url"] == json!("https://github.com/acme/demo/pull/26"))
    );
    assert!(linked.iter().all(|pull| pull["status"] == json!("unknown")));
    assert!(linked.iter().all(|pull| pull["fetched"] == json!(false)));
    assert!(linked.iter().all(|pull| pull["valid_github_url"] == json!(true)));
    let github = &briefing["coverage"]["github_pulls"];
    assert_eq!(github["linked_refs"], json!(26));
    assert_eq!(github["addressable_refs"], json!(26));
    assert_eq!(github["unaddressable_refs"], json!(0));
    assert!(github.get("omitted").is_none());
    assert!(
        f.github.calls().is_empty(),
        "briefing performs no GitHub calls for any number of recorded references"
    );
}

#[test]
fn unaddressable_recorded_pull_ref_is_kept_unknown_without_fetching() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, true);
    let store = Arc::clone(&f.api.store);
    let project = f.project.clone().unwrap();
    let project_bot = f.project_bot.clone().unwrap();
    let project_thread = f.project_thread.clone().unwrap();

    let mut dispatch = Dispatch::start(
        Id::parse("dispatch-invalid-pull").unwrap(),
        project_bot,
        Some(project_thread),
        Some(project.clone()),
        "Try a link",
        stamp(100),
    )
    .unwrap();
    dispatch
        .begin(DispatchEngine::new("session-1").unwrap())
        .unwrap();
    dispatch
        .settle(
            DispatchResult::new("Done", Vec::new(), Vec::new(), Vec::new(), None).unwrap(),
            None,
            None,
            None,
        )
        .unwrap();
    dispatch
        .record_pull("https://example.com/not-a-pr", 7)
        .unwrap();
    store.save_dispatch(&dispatch).unwrap();

    let briefing = get(&f.api, "/briefing");
    let linked = briefing["linked_pulls"].as_array().unwrap();
    assert_eq!(linked.len(), 1, "{linked:?}");
    let pull = &linked[0];
    assert_eq!(pull["url"], json!("https://example.com/not-a-pr"));
    assert!(pull["repo"].is_null());
    assert!(pull["number"].is_null());
    assert_eq!(pull["status"], json!("unknown"));
    assert_eq!(pull["fetched"], json!(false));
    assert_eq!(pull["valid_github_url"], json!(false));
    for absent in ["title", "state", "draft", "checks", "error"] {
        assert!(
            pull.get(absent).is_none(),
            "an unaddressable reference must not claim {absent}: {pull}"
        );
    }
    let github = &briefing["coverage"]["github_pulls"];
    assert_eq!(github["linked_refs"], json!(1));
    assert_eq!(github["addressable_refs"], json!(0));
    assert_eq!(github["unaddressable_refs"], json!(1));
    assert_eq!(github["fetched"], json!(false));
    assert_eq!(github["auth_checked"], json!(false));
    assert!(f.github.calls().is_empty());
}

#[test]
fn a_store_failure_fails_the_route_instead_of_returning_empty_data() {
    let tmp = TempDir::new().unwrap();
    let f = fixture(&tmp, true);
    let project = f.project.clone().unwrap();
    let path = f
        .api
        .store
        .root()
        .join("projects")
        .join(project.as_str())
        .join("project.toml");
    fs::write(&path, "this is not valid toml = [").unwrap();

    let (status, body) = call(&f.api, "GET", "/briefing", "");
    assert_eq!(status, 500, "{body}");
    assert!(
        body.get("briefing_version").is_none() && body.get("projects").is_none(),
        "a failed read is never returned as an empty briefing: {body}"
    );
    let error = body["error"].as_str().unwrap_or_default();
    assert!(error.contains("not valid"), "{error}");
}
