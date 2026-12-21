//! Grounded assistant digest routes end to end: read-only GET, explicit POST,
//! validation/drop coverage, staleness, 409 in-flight, cache-only GitHub
//! enrichment and zero-write / zero-model-call paths.

mod common;

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use common::MockModel;
use monkey_app::ports::{
    Engine, EngineError, GitHub, GitHubError, PullChecks, PullComments, PullOverview, Session,
    SessionRequest, Summarizer,
};
use monkey_app::{
    Live, ModelError, ProjectStore, Prompt, PullListItem, use_cases,
};
use monkey_domain::{Ask, BotKind, Id, Issue, Timestamp};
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
            "a digest test reads or generates cards; it starts no turn".to_string(),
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
            "a digest must not call gh".to_string(),
        ))
    }

    fn checks(&self, repo: &str, number: u64) -> Result<PullChecks, GitHubError> {
        self.record(format!("checks {repo}#{number}"));
        Err(GitHubError::Refused(
            "a digest must not call gh".to_string(),
        ))
    }

    fn comments(&self, repo: &str, number: u64) -> Result<PullComments, GitHubError> {
        self.record(format!("comments {repo}#{number}"));
        Err(GitHubError::Refused(
            "a digest must not call gh".to_string(),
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
            "a digest must not call gh".to_string(),
        ))
    }

    fn comment(&self, repo: &str, number: u64, _body: &str) -> Result<String, GitHubError> {
        self.record(format!("comment {repo}#{number}"));
        Err(GitHubError::Refused(
            "a digest must not call gh".to_string(),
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
            "a digest must not call gh".to_string(),
        ))
    }
}

enum Reply {
    Ok(String),
    Err(ModelError),
}

struct ScriptedSummarizer {
    replies: Mutex<VecDeque<Reply>>,
    seen: Mutex<Vec<(Prompt, Duration)>>,
}

impl ScriptedSummarizer {
    fn new(replies: Vec<Reply>) -> ScriptedSummarizer {
        ScriptedSummarizer {
            replies: Mutex::new(replies.into()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn prompts(&self) -> Vec<Prompt> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|(prompt, _)| prompt.clone())
            .collect()
    }

    fn timeouts(&self) -> Vec<Duration> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|(_, timeout)| *timeout)
            .collect()
    }
}

impl Summarizer for ScriptedSummarizer {
    fn summarize(&self, prompt: &Prompt, timeout: Duration) -> Result<String, ModelError> {
        self.seen.lock().unwrap().push((prompt.clone(), timeout));
        match self.replies.lock().unwrap().pop_front() {
            Some(Reply::Ok(text)) => Ok(text),
            Some(Reply::Err(error)) => Err(error),
            None => Err(ModelError::Empty),
        }
    }
}

struct HeldSummarizer {
    gate: Mutex<(usize, bool)>,
    cond: Condvar,
    seen: Mutex<Vec<Prompt>>,
    reply: String,
}

impl HeldSummarizer {
    fn new(reply: String) -> HeldSummarizer {
        HeldSummarizer {
            gate: Mutex::new((0, false)),
            cond: Condvar::new(),
            seen: Mutex::new(Vec::new()),
            reply,
        }
    }

    fn wait_entered(&self) {
        let mut gate = self.gate.lock().unwrap();
        while gate.0 == 0 {
            gate = self.cond.wait(gate).unwrap();
        }
    }

    fn release(&self) {
        let mut gate = self.gate.lock().unwrap();
        gate.1 = true;
        self.cond.notify_all();
    }

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

impl Summarizer for HeldSummarizer {
    fn summarize(&self, prompt: &Prompt, _timeout: Duration) -> Result<String, ModelError> {
        self.seen.lock().unwrap().push(prompt.clone());
        let mut gate = self.gate.lock().unwrap();
        gate.0 += 1;
        self.cond.notify_all();
        while !gate.1 {
            gate = self.cond.wait(gate).unwrap();
        }
        Ok(self.reply.clone())
    }
}

struct Fixture {
    api: Arc<Api>,
    github: Arc<ObservedGitHub>,
    state: PathBuf,
    root: Id,
    root_thread: Id,
    project: Option<Id>,
    project_bot: Option<Id>,
    project_thread: Option<Id>,
    project_folder: Option<PathBuf>,
}

fn fixture(tmp: &TempDir, with_project: bool, summarizer: Arc<dyn Summarizer>) -> Fixture {
    let state = tmp.path().join("state");
    let store = Arc::new(FsStore::open(&state).unwrap());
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
        .find(|named| named.bot == *root.id() && named.project.is_none())
        .unwrap()
        .thread;
    let (project, project_bot, project_thread, project_folder) = if with_project {
        let folder = tmp.path().join("demo");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
        let project =
            use_cases::create_project(&*store, &SystemClock, folder.to_str().unwrap()).unwrap();
        let first = store.roster(project.id()).unwrap().remove(0);
        (
            Some(project.id().clone()),
            Some(first.bot),
            Some(first.thread),
            Some(folder),
        )
    } else {
        (None, None, None, None)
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
        summarizer,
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
        state,
        root: root.id().clone(),
        root_thread,
        project,
        project_bot,
        project_thread,
        project_folder,
    }
}

fn configure_model(state: &Path, digest_section: Option<&str>) {
    let mut config = "[model]\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"base-model\"\n".to_string();
    if let Some(section) = digest_section {
        config.push_str(section);
    }
    fs::write(state.join("config.toml"), config).unwrap();
    let key = state.join("model.key");
    fs::write(&key, "test-secret-key\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    }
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
        vec!["Yes".into(), "No".into()],
    )
    .unwrap()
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

fn valid_root_answer(root_ask: &str, project: &Id) -> String {
    serde_json::json!({
        "lines": [
            {"kind": "attention", "text": "One ask waits for you", "refs": [format!("ask:{root_ask}")]},
            {"kind": "fact", "text": "An issue is open", "refs": [format!("project:{project}")]},
        ],
        "suggestions": [
            {"kind": "answer_ask", "target": {"ask": root_ask}, "title": "Answer the ask", "detail": null, "refs": [format!("ask:{root_ask}")]},
        ],
    })
    .to_string()
}

#[test]
fn get_digest_is_read_only_and_reports_generation_availability() {
    let tmp = TempDir::new().unwrap();
    let summarizer = Arc::new(ScriptedSummarizer::new(vec![]));
    let f = fixture(&tmp, false, summarizer.clone());
    let before = tree(&f.state);
    let (status, body) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["digest"], Value::Null);
    assert_eq!(body["generated"]["available"], json!(false));
    assert_eq!(body["generated"]["note"], json!("no model endpoint configured"));
    assert_eq!(summarizer.calls(), 0);
    assert_eq!(tree(&f.state), before, "GET writes nothing");
    assert!(!tree(&f.state).iter().any(|(path, _)| path.starts_with("digests")));

    configure_model(&f.state, None);
    let before = tree(&f.state);
    let (status, body) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["digest"], Value::Null);
    assert_eq!(body["generated"]["available"], json!(true));
    assert!(body["generated"]["note"].is_null());
    assert_eq!(summarizer.calls(), 0);
    assert_eq!(tree(&f.state), before, "GET writes nothing with an endpoint");

    let (status, body) = call(&f.api, "GET", "/bots/missing-bot/digest", "");
    assert_eq!(status, 404, "{body}");
    assert_eq!(summarizer.calls(), 0);

    let dir = f.state.join("digests").join(f.root.as_str());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("current.toml"), "digest_version = [\n").unwrap();
    let before = tree(&f.state);
    let (status, body) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 500, "a store failure must fail the route, not serve null: {body}");
    assert_eq!(tree(&f.state), before, "a failed GET still writes nothing");
    assert_eq!(summarizer.calls(), 0);
}

#[test]
fn post_generates_stores_and_get_reports_staleness_while_unchanged_and_force_are_bounded() {
    let tmp = TempDir::new().unwrap();
    let summarizer = Arc::new(ScriptedSummarizer::new(vec![]));
    let f = fixture(&tmp, true, summarizer.clone());
    let project = f.project.clone().unwrap();
    let root_ask = open_ask("root-ask", 1_000, "Answer this");
    f.api
        .store
        .save_ask(&f.root, &f.root_thread, &root_ask)
        .unwrap();
    let mut issue = Issue::new(
        Id::parse("issue-open").unwrap(),
        f.root.clone(),
        "Open issue",
        "goal",
    )
    .unwrap();
    issue.set_status(monkey_domain::IssueStatus::InProgress, stamp(50));
    f.api.store.save_issue(&project, &issue).unwrap();
    configure_model(&f.state, None);
    let answer = valid_root_answer("root-ask", &project);
    let scripted = Arc::new(ScriptedSummarizer::new(vec![
        Reply::Ok(answer.clone()),
        Reply::Ok(answer.clone()),
        Reply::Ok(answer),
    ]));
    let f = fixture_from(&f, scripted.clone());

    let before = tree(&f.state);
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["regenerated"], json!(true));
    assert_eq!(body["digest_version"], json!(1));
    assert_eq!(body["bot"], json!(f.root.as_str()));
    assert_eq!(body["kind"], json!("root"));
    assert_eq!(body["scope"], json!("root"));
    assert!(body["generated_at"].is_string());
    assert!(body["input_at"].is_string());
    assert_eq!(body["input_fingerprint"].as_str().unwrap().len(), 64);
    assert_eq!(body["lines"].as_array().unwrap().len(), 2);
    assert_eq!(body["lines"][0]["kind"], json!("attention"));
    assert_eq!(body["lines"][0]["text"], json!("One ask waits for you"));
    assert_eq!(body["lines"][0]["refs"], json!(["ask:root-ask"]));
    assert_eq!(body["suggestions"].as_array().unwrap().len(), 1);
    assert_eq!(body["suggestions"][0]["kind"], json!("answer_ask"));
    assert_eq!(body["suggestions"][0]["target"], json!({"ask": "root-ask"}));
    assert_eq!(body["suggestions"][0]["detail"], Value::Null);
    assert_eq!(body["coverage"]["state"]["status"], json!("ok"));
    assert!(body["coverage"]["state"]["read_at"].is_string());
    assert_eq!(body["coverage"]["model"]["model"], json!("base-model"));
    assert!(body["coverage"]["model"]["generated_ms"].is_number());
    assert_eq!(body["coverage"]["github_pulls"]["read"], json!("cache_only"));
    assert_eq!(body["coverage"]["github_pulls"]["cached_rows"], json!(0));
    assert_eq!(body["coverage"]["github_pulls"]["unknown_refs"], json!(0));
    assert_eq!(body["coverage"]["dropped"]["lines"], json!(0));
    assert_eq!(body["coverage"]["dropped"]["suggestions"], json!(0));
    assert_eq!(body["coverage"]["dropped"]["unresolved_refs"], json!(0));
    assert!(!body["coverage"]["limitations"].as_array().unwrap().is_empty());
    assert!(!body.to_string().contains("test-secret-key"));
    assert_eq!(scripted.calls(), 1);
    assert_eq!(scripted.timeouts(), vec![Duration::from_secs(20)]);
    assert!(scripted.prompts()[0].system.contains("You write one bot's short digest card"));
    assert!(scripted.prompts()[0].history[0].text.contains("  - id=root-ask title=\"Answer this\""));
    assert!(scripted.prompts()[0].history[0].text.contains("<<<UNTRUSTED_LOCAL_STATE_DATA>>>"));
    assert_ne!(tree(&f.state), before, "POST writes the current digest record");
    assert!(f.state.join("digests").join(f.root.as_str()).join("current.toml").exists());
    assert_eq!(
        f.api.store.digest(&f.root).unwrap().unwrap().input_fingerprint(),
        body["input_fingerprint"].as_str().unwrap()
    );
    assert_eq!(f.github.calls().len(), 0, "generation makes no GitHub call");

    let before = tree(&f.state);
    let (status, read) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["regenerated"], Value::Null);
    assert_eq!(read["stale"], json!("unchanged"));
    assert_eq!(read["generated"]["available"], json!(true));
    assert_eq!(read["lines"], body["lines"]);
    assert_eq!(read["suggestions"], body["suggestions"]);
    assert_eq!(tree(&f.state), before, "GET digest writes nothing");
    assert_eq!(scripted.calls(), 1, "GET staleness costs no model call");

    let before = tree(&f.state);
    let (status, unchanged) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "{}");
    assert_eq!(status, 200, "{unchanged}");
    assert_eq!(unchanged["regenerated"], json!(false));
    assert_eq!(unchanged["input_fingerprint"], body["input_fingerprint"]);
    assert_eq!(scripted.calls(), 1, "unchanged POST costs no model call");
    assert_eq!(tree(&f.state), before, "unchanged POST writes nothing");

    let second = open_ask("root-ask-2", 2_000, "Another ask");
    f.api
        .store
        .save_ask(&f.root, &f.root_thread, &second)
        .unwrap();
    let before = tree(&f.state);
    let (status, read) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["stale"], json!("changed"));
    assert_eq!(scripted.calls(), 1);
    assert_eq!(tree(&f.state), before);

    let (status, regenerated) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{regenerated}");
    assert_eq!(regenerated["regenerated"], json!(true));
    assert_eq!(scripted.calls(), 2);
    let (status, forced) = call(
        &f.api,
        "POST",
        &format!("/bots/{}/digest", f.root),
        r#"{"force": true}"#,
    );
    assert_eq!(status, 200, "{forced}");
    assert_eq!(forced["regenerated"], json!(true));
    assert_eq!(scripted.calls(), 3);
    assert_eq!(f.github.calls().len(), 0);
}

fn fixture_from(base: &Fixture, summarizer: Arc<dyn Summarizer>) -> Fixture {
    let github = Arc::new(ObservedGitHub::default());
    let github_dyn: Arc<dyn GitHub> = github.clone();
    let dispatches = Arc::new(monkeyd::Dispatches::new(
        Arc::clone(&base.api.store),
        Arc::new(SystemClock),
        None,
    ));
    let image = Arc::new(monkeyd::Images::new(base.api.store.root()));
    let api = Arc::new(Api {
        summarizer,
        store: Arc::clone(&base.api.store),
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
        state: base.state.clone(),
        root: base.root.clone(),
        root_thread: base.root_thread.clone(),
        project: base.project.clone(),
        project_bot: base.project_bot.clone(),
        project_thread: base.project_thread.clone(),
        project_folder: base.project_folder.clone(),
    }
}

#[test]
fn empty_input_is_zero_cost_and_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let summarizer = Arc::new(ScriptedSummarizer::new(vec![]));
    let f = fixture(&tmp, false, summarizer.clone());
    configure_model(&f.state, None);
    let before = tree(&f.state);
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body, json!({"status": "empty"}));
    assert_eq!(summarizer.calls(), 0, "empty input costs no model call");
    assert_eq!(tree(&f.state), before, "empty input writes no record");
    assert!(!f.state.join("digests").exists());

    let child = use_cases::create_bot(
        &*f.api.store,
        &SystemClock,
        "idle",
        BotKind::Specialist,
        "has nothing to report",
    )
    .unwrap();
    let before = tree(&f.state);
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", child.id()), "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body, json!({"status": "empty"}));
    assert_eq!(summarizer.calls(), 0);
    assert_eq!(tree(&f.state), before);
}

#[test]
fn post_errors_map_cleanly_and_failed_generation_keeps_the_previous_record() {
    let tmp = TempDir::new().unwrap();
    let base = fixture(
        &tmp,
        true,
        Arc::new(ScriptedSummarizer::new(vec![])),
    );
    let project = base.project.clone().unwrap();
    base.api
        .store
        .save_ask(&base.root, &base.root_thread, &open_ask("root-ask", 1_000, "Answer this"))
        .unwrap();
    let answer = valid_root_answer("root-ask", &project);
    let summarizer = Arc::new(ScriptedSummarizer::new(vec![
        Reply::Ok(answer),
        Reply::Ok("not json".to_string()),
        Reply::Err(ModelError::Refused {
            status: 500,
            message: "upstream failed".to_string(),
        }),
        Reply::Err(ModelError::Unreachable("down".to_string())),
        Reply::Err(ModelError::Empty),
        Reply::Err(ModelError::Unconfigured("no model endpoint configured".to_string())),
    ]));
    let f = fixture_from(&base, summarizer.clone());

    for bad in ["not json", "[]", r#"{"force": "yes"}"#] {
        let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), bad);
        assert_eq!(status, 400, "{bad}: {body}");
        assert_eq!(summarizer.calls(), 0);
    }
    let (status, body) = call(&f.api, "POST", "/bots/missing-bot/digest", "");
    assert_eq!(status, 404, "{body}");

    let before = tree(&f.state);
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("no model endpoint configured"),
        "{body}"
    );
    assert_eq!(summarizer.calls(), 0);
    assert_eq!(tree(&f.state), before);

    configure_model(&f.state, None);
    let (status, generated) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{generated}");
    assert_eq!(generated["regenerated"], json!(true));
    assert_eq!(summarizer.calls(), 1);
    let previous = f.api.store.digest(&f.root).unwrap().unwrap();

    let second = open_ask("root-ask-2", 2_000, "Another ask");
    f.api
        .store
        .save_ask(&f.root, &f.root_thread, &second)
        .unwrap();

    let before = tree(&f.state);
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 502, "unparseable answer is 502, nothing written: {body}");
    assert_eq!(f.api.store.digest(&f.root).unwrap(), Some(previous.clone()));
    assert_eq!(tree(&f.state), before);
    assert_eq!(summarizer.calls(), 2);

    for expected in [502, 502, 502] {
        let before = tree(&f.state);
        let (status, body) = call(
            &f.api,
            "POST",
            &format!("/bots/{}/digest", f.root),
            r#"{"force": true}"#,
        );
        assert_eq!(status, expected, "{body}");
        assert_eq!(f.api.store.digest(&f.root).unwrap(), Some(previous.clone()));
        assert_eq!(tree(&f.state), before);
    }
    assert_eq!(summarizer.calls(), 5);

    let (status, body) = call(
        &f.api,
        "POST",
        &format!("/bots/{}/digest", f.root),
        r#"{"force": true}"#,
    );
    assert_eq!(status, 409, "an unconfigured model error maps like the endpoint absence: {body}");
    assert_eq!(f.api.store.digest(&f.root).unwrap(), Some(previous));

    let dir = f.state.join("digests").join(f.root.as_str());
    fs::write(dir.join("current.toml"), "digest_version = [\n").unwrap();
    let before = tree(&f.state);
    let (status, _) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 500);
    let (status, _) = call(
        &f.api,
        "POST",
        &format!("/bots/{}/digest", f.root),
        r#"{"force": true}"#,
    );
    assert_eq!(status, 500, "a store read failure is 500 and writes nothing");
    assert_eq!(tree(&f.state), before);
}

#[test]
fn one_generation_in_flight_per_bot_returns_409_and_leaves_the_first_running() {
    let tmp = TempDir::new().unwrap();
    let base = fixture(
        &tmp,
        true,
        Arc::new(ScriptedSummarizer::new(vec![])),
    );
    let project = base.project.clone().unwrap();
    base.api
        .store
        .save_ask(&base.root, &base.root_thread, &open_ask("root-ask", 1_000, "Answer this"))
        .unwrap();
    configure_model(&base.state, None);
    let held = Arc::new(HeldSummarizer::new(valid_root_answer("root-ask", &project)));
    let f = fixture_from(&base, held.clone());

    let api = Arc::clone(&f.api);
    let root = f.root.as_str().to_string();
    let first = thread::spawn(move || call(&api, "POST", &format!("/bots/{root}/digest"), ""));
    held.wait_entered();
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 409, "{body}");
    assert!(body["error"].as_str().unwrap().contains("in flight"), "{body}");
    assert_eq!(held.calls(), 1, "the second POST does not reach the model");
    held.release();
    let (status, body) = first.join().unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["regenerated"], json!(true));
    assert!(f.api.store.digest(&f.root).unwrap().is_some());

    let (status, body) = call(
        &f.api,
        "POST",
        &format!("/bots/{}/digest", f.root),
        r#"{"force": true}"#,
    );
    assert_eq!(status, 200, "the guard releases after the first generation: {body}");
    assert_eq!(held.calls(), 2);
}

struct SeedGitHub {
    row: PullListItem,
}

impl GitHub for SeedGitHub {
    fn pull(&self, _repo: &str, _number: u64) -> Result<PullOverview, GitHubError> {
        Err(GitHubError::Refused("seed only lists".to_string()))
    }

    fn checks(&self, _repo: &str, _number: u64) -> Result<PullChecks, GitHubError> {
        Err(GitHubError::Refused("seed only lists".to_string()))
    }

    fn comments(&self, _repo: &str, _number: u64) -> Result<PullComments, GitHubError> {
        Err(GitHubError::Refused("seed only lists".to_string()))
    }

    fn list_pulls(
        &self,
        _repo: &str,
        _include_closed: bool,
    ) -> Result<Vec<PullListItem>, GitHubError> {
        Ok(vec![self.row.clone()])
    }

    fn open_draft(
        &self,
        _repo: &str,
        _title: &str,
        _body: &str,
        _base: &str,
        _head: &str,
    ) -> Result<PullOverview, GitHubError> {
        Err(GitHubError::Refused("seed only lists".to_string()))
    }

    fn comment(&self, _repo: &str, _number: u64, _body: &str) -> Result<String, GitHubError> {
        Err(GitHubError::Refused("seed only lists".to_string()))
    }

    fn edit(
        &self,
        _repo: &str,
        _number: u64,
        _title: Option<&str>,
        _body: Option<&str>,
    ) -> Result<PullOverview, GitHubError> {
        Err(GitHubError::Refused("seed only lists".to_string()))
    }
}

#[test]
fn digest_enriches_only_from_the_resident_pull_cache_and_never_calls_github_or_gh() {
    let tmp = TempDir::new().unwrap();
    let base = fixture(
        &tmp,
        true,
        Arc::new(ScriptedSummarizer::new(vec![])),
    );
    let project = base.project.clone().unwrap();
    let folder = base.project_folder.clone().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&folder)
            .args(args)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "https://github.com/acme/demo.git"]);

    let mut cached_issue = Issue::new(
        Id::parse("issue-cached").unwrap(),
        base.root.clone(),
        "Cached PR issue",
        "goal",
    )
    .unwrap();
    cached_issue
        .link_pull_request("https://github.com/acme/demo/pull/12")
        .unwrap();
    base.api.store.save_issue(&project, &cached_issue).unwrap();
    let mut unknown_issue = Issue::new(
        Id::parse("issue-unknown").unwrap(),
        base.root.clone(),
        "Unknown PR issue",
        "goal",
    )
    .unwrap();
    unknown_issue
        .link_pull_request("https://github.com/acme/demo/pull/99")
        .unwrap();
    base.api.store.save_issue(&project, &unknown_issue).unwrap();
    base.api
        .store
        .save_ask(&base.root, &base.root_thread, &open_ask("root-ask", 1_000, "Answer this"))
        .unwrap();
    configure_model(&base.state, None);

    let row = PullListItem {
        repo: "acme/demo".into(),
        number: 12,
        title: "Draft work".into(),
        state: "open".into(),
        draft: true,
        url: "https://github.com/acme/demo/pull/12".into(),
        author: "bot".into(),
        base: "main".into(),
        head: "branch".into(),
        additions: 3,
        deletions: 1,
        created_at: None,
        updated_at: None,
        verdict: "passing".into(),
        total_checks: 2,
    };
    let seed = SeedGitHub { row };
    let projects = base.api.store.projects().unwrap();
    let listing = monkeyd::pull_list::list(
        base.api.store.root(),
        &projects,
        &seed,
        false,
        1_700_000_000_000,
    );
    assert_eq!(listing.pulls.len(), 1, "the seed fake populated the pull cache");

    let answer = serde_json::json!({
        "lines": [
            {"kind": "fact", "text": "Cached draft PR is open", "refs": ["pull_row:acme/demo"]},
            {"kind": "fact", "text": "Other PR is unknown", "refs": ["pull:https://github.com/acme/demo/pull/99"]},
        ],
        "suggestions": [
            {"kind": "check_pull", "target": {"pull": "https://github.com/acme/demo/pull/12"}, "title": "Check PR 12", "detail": null, "refs": ["pull:https://github.com/acme/demo/pull/12", "pull_row:acme/demo"]},
        ],
    })
    .to_string();
    let summarizer = Arc::new(ScriptedSummarizer::new(vec![Reply::Ok(answer)]));
    let f = fixture_from(&base, summarizer.clone());
    let (status, body) = call(&f.api, "POST", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["coverage"]["github_pulls"]["read"], json!("cache_only"));
    assert_eq!(body["coverage"]["github_pulls"]["cached_rows"], json!(1));
    assert_eq!(body["coverage"]["github_pulls"]["unknown_refs"], json!(1));
    assert_eq!(body["suggestions"][0]["kind"], json!("check_pull"));
    assert_eq!(
        body["suggestions"][0]["target"],
        json!({"pull": "https://github.com/acme/demo/pull/12"})
    );
    let prompts = summarizer.prompts();
    let snapshot = &prompts[0].history[0].text;
    assert!(snapshot.contains("cached_pull_rows (shown 1 of 1 matched recorded references"));
    assert!(snapshot.contains("title=\"Draft work\""));
    assert!(snapshot.contains("verdict=\"passing\""));
    assert!(
        f.github.calls().is_empty(),
        "digest must not call GitHub or gh: {:?}",
        f.github.calls()
    );

    let (status, read) = call(&f.api, "GET", &format!("/bots/{}/digest", f.root), "");
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["stale"], json!("unchanged"));
    assert!(f.github.calls().is_empty());
}

#[test]
fn digest_chat_adapter_uses_the_model_endpoint_pin_and_key_without_leaking_it() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let mock = MockModel::start(
        r#"{"lines":[{"kind":"fact","text":"Grounded","refs":["ask:a1"]}],"suggestions":[]}"#,
    );
    fs::write(
        state.join("config.toml"),
        format!(
            "[model]\nbase_url = \"{}\"\nmodel = \"base-model\"\n\n[digest]\nmodel = \"digest-model\"\ntimeout_ms = 1000\n",
            mock.base_url
        ),
    )
    .unwrap();
    let key = state.join("model.key");
    fs::write(&key, "adapter-secret\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let chat = monkeyd::DigestChat::new(&state);
    let settings = monkeyd::digest::settings(&state).unwrap();
    assert_eq!(settings.model, "digest-model");
    assert_eq!(settings.timeout, Duration::from_secs(5), "timeout clamps to 5000ms");
    let prompt = Prompt {
        system: "scene".into(),
        history: vec![monkey_app::PromptLine {
            speaker: monkey_app::Speaker::Person,
            text: "snapshot".into(),
        }],
    };
    let reply = chat.summarize(&prompt, settings.timeout).unwrap();
    assert!(reply.contains("Grounded"));
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer adapter-secret")
    );
    assert_eq!(requests[0].body["model"], json!("digest-model"));
    assert_eq!(requests[0].body["messages"][0]["role"], json!("system"));
    assert_eq!(requests[0].body["messages"][0]["content"], json!("scene"));
    assert_eq!(requests[0].body["messages"][1]["role"], json!("user"));
    assert_eq!(requests[0].body["messages"][1]["content"], json!("snapshot"));
    assert!(!reply.contains("adapter-secret"));
    assert!(!format!("{settings:?}").contains("adapter-secret"));

    let no_config = tmp.path().join("none");
    fs::create_dir_all(&no_config).unwrap();
    let missing = chat_for(&no_config).summarize(&prompt, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(missing, ModelError::Unconfigured(_)), "{missing}");
    assert!(monkeyd::digest::settings(&no_config).is_err());

    mock.set_reply("");
    let empty = chat.summarize(&prompt, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(empty, ModelError::Empty), "{empty}");
}

fn chat_for(state: &Path) -> monkeyd::DigestChat {
    monkeyd::DigestChat::new(state)
}

#[test]
fn digest_chat_adapter_refuses_an_oversized_answer() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let mock = MockModel::start(&"x".repeat(140 * 1024));
    fs::write(
        state.join("config.toml"),
        format!(
            "[model]\nbase_url = \"{}\"\nmodel = \"base-model\"\n",
            mock.base_url
        ),
    )
    .unwrap();
    let key = state.join("model.key");
    fs::write(&key, "adapter-secret\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let chat = monkeyd::DigestChat::new(&state);
    let prompt = Prompt {
        system: "scene".into(),
        history: vec![],
    };
    let error = chat.summarize(&prompt, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(error, ModelError::Unreachable(_)), "{error}");
}
