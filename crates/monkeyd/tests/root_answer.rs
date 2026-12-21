//! Typed root answer end to end through the daemon and the omp host-tool bridge:
//! default-off gate, one validated annotation on the final settled entry, sync
//! response and thread GET visibility, live/prose compatibility, and no extra
//! GitHub, digest or model call.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use monkey_app::ports::{
    GitHub, GitHubError, PullChecks, PullComments, PullOverview,
};
use monkey_app::{Clock, Live, ProjectStore, use_cases};
use monkey_domain::{Id, Issue, IssueStatus};
use monkey_fs::FsStore;
use monkeyd::Dispatches;
use monkeyd::SystemClock;
use monkeyd::api::Api;
use monkeyd::engine::{Binding, Started, VersionStatus};
use monkeyd::http::Request;
use serde_json::{Value, json};
use tempfile::TempDir;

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
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
    }

    fn checks(&self, repo: &str, number: u64) -> Result<PullChecks, GitHubError> {
        self.record(format!("checks {repo}#{number}"));
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
    }

    fn comments(&self, repo: &str, number: u64) -> Result<PullComments, GitHubError> {
        self.record(format!("comments {repo}#{number}"));
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
    }

    fn list_pulls(
        &self,
        repo: &str,
        include_closed: bool,
    ) -> Result<Vec<monkey_app::PullListItem>, GitHubError> {
        self.record(format!("list_pulls {repo} {include_closed}"));
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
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
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
    }

    fn comment(&self, repo: &str, number: u64, _body: &str) -> Result<String, GitHubError> {
        self.record(format!("comment {repo}#{number}"));
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
    }

    fn edit(
        &self,
        repo: &str,
        number: u64,
        _title: Option<&str>,
        _body: Option<&str>,
    ) -> Result<PullOverview, GitHubError> {
        self.record(format!("edit {repo}#{number}"));
        Err(GitHubError::Refused("no gh call in root answer tests".into()))
    }
}

struct Setup {
    api: Arc<Api>,
    github: Arc<ObservedGitHub>,
    state: std::path::PathBuf,
    root: Id,
    root_thread: Id,
    issue_ref: String,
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

fn build_setup(tmp: &TempDir, root_answer_config: Option<&str>) -> Setup {
    let state = tmp.path().join("state");
    let store = Arc::new(FsStore::open(&state).unwrap());
    if let Some(config) = root_answer_config {
        fs::write(state.join("config.toml"), config).unwrap();
    }
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatches = Arc::new(Dispatches::new(
        Arc::clone(&store),
        Arc::clone(&clock),
        None,
    ));
    let folder = tmp.path().join("demo");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
    let project = use_cases::create_project(
        &*store,
        &SystemClock,
        fs::canonicalize(&folder).unwrap().to_str().unwrap(),
    )
    .unwrap();
    let mut issue = Issue::new(
        Id::parse("ra-issue").unwrap(),
        project.default_bot().clone(),
        "Typed root answer issue",
        "goal",
    )
    .unwrap();
    issue.set_status(IssueStatus::InReview, SystemClock.now());
    store.save_issue(project.id(), &issue).unwrap();
    let issue_ref = format!("issue:{}:ra-issue", project.id());

    let engine_dir = tmp.path().join("engine");
    fs::create_dir_all(&engine_dir).unwrap();
    fs::write(engine_dir.join("models.yml"), "apiKey: TEST_KEY\n").unwrap();
    let key = tmp.path().join("key");
    fs::write(&key, "local-test").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let executable = tmp.path().join("omp-double");
    fs::write(&executable, include_str!("fixtures/host-tool-engine.py")).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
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
    let github = Arc::new(ObservedGitHub::default());
    let binding = Arc::new(Binding::new(
        Started {
            engine: Arc::clone(&omp) as Arc<dyn monkey_app::ports::Engine>,
            omp: Some(Arc::clone(&omp)),
            dispatcher: None,
        },
        VersionStatus::Ok,
    ));
    binding.set_state(&state);
    binding.set_dispatches(&dispatches);
    binding.set_github(Arc::clone(&github) as Arc<dyn GitHub>);
    let live = Arc::new(Live::new());
    dispatches.bind_live(Arc::clone(&live));
    let api = Arc::new(Api {
        summarizer: Arc::new(monkeyd::digest::DigestChat::new(store.root())),
        store: Arc::clone(&store),
        engine: binding.clone(),
        omp: Some(omp),
        binding: Some(binding),
        clock,
        live,
        dispatches,
        image: Arc::new(monkeyd::Images::new(&state)),
        github: Arc::clone(&github) as Arc<dyn GitHub>,
    });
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
        .find(|thread| thread.bot == *root.id())
        .unwrap()
        .thread;
    Setup {
        api,
        github,
        state,
        root: root.id().clone(),
        root_thread,
        issue_ref,
    }
}

fn root_input(issue_ref: &str, summary: &str, reply: &str) -> String {
    json!({
        "__tool": "monkey.submit_root_answer",
        "summary": summary,
        "sections": [{
            "kind": "status",
            "title": "Needs attention",
            "items": [
                {"text": "A recorded issue is in review.", "refs": [issue_ref]}
            ]
        }],
        "actions": [
            {"kind": "open_issue", "refs": [issue_ref]}
        ],
        "__text": reply
    })
    .to_string()
}

fn post_turn(setup: &Setup, input: &str) -> (u16, Value) {
    call(
        &setup.api,
        "POST",
        &format!("/bots/{}/threads/{}/messages", setup.root, setup.root_thread),
        &json!({ "text": input }).to_string(),
    )
}

fn thread_entries(setup: &Setup) -> Vec<Value> {
    let (status, body) = call(
        &setup.api,
        "GET",
        &format!("/bots/{}/threads/{}", setup.root, setup.root_thread),
        "",
    );
    assert_eq!(status, 200, "{body}");
    body["entries"].as_array().cloned().unwrap_or_default()
}

fn text_of(entry: &Value) -> String {
    entry["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["kind"] == "text")
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_output(entry: &Value, name: &str) -> String {
    entry["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|part| part["kind"] == "tool" && part["name"] == name)
        .and_then(|part| part["output"].as_array())
        .map(|lines| {
            lines
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[test]
fn enabled_root_answer_is_validated_persisted_and_visible_in_sync_get_and_restart() {
    let tmp = TempDir::new().unwrap();
    let setup = build_setup(&tmp, Some("[root_answer]\nenabled = true\n"));
    let (status, body) = post_turn(
        &setup,
        &root_input(&setup.issue_ref, "Two issues need attention.", "Here is the plain reply."),
    );
    assert_eq!(status, 201, "{body}");
    let sync_entries = body["entries"].as_array().unwrap();
    assert_eq!(sync_entries.len(), 2, "person entry and final answer entry");
    let person = &sync_entries[0];
    let sync_answer = &sync_entries[1];
    assert_eq!(sync_answer["role"], "captain");
    let answer = &sync_answer["root_answer"];
    assert_eq!(answer["version"], 1);
    assert_eq!(answer["person_entry_id"], person["id"]);
    assert_eq!(answer["status"], "complete");
    assert!(answer["observed_at"].as_str().is_some());
    assert_eq!(answer["coverage"], json!([]));
    assert_eq!(answer["sections"][0]["kind"], "status");
    assert_eq!(answer["sections"][0]["title"], "Needs attention");
    assert_eq!(answer["sections"][0]["items"][0]["text"], "A recorded issue is in review.");
    assert_eq!(answer["sections"][0]["items"][0]["refs"], json!([setup.issue_ref]));
    assert_eq!(answer["sources"].as_array().unwrap().len(), 1);
    let source = &answer["sources"][0];
    assert_eq!(source["ref"], setup.issue_ref);
    assert_eq!(source["kind"], "issue");
    assert_eq!(source["label"], "Recorded issue");
    assert!(source["observed_at"].as_str().is_some());
    assert_eq!(source["target"]["kind"], "issue");
    assert!(source["target"]["project"].as_str().is_some());
    assert_eq!(source["target"]["issue"], "ra-issue");
    assert_eq!(answer["actions"][0]["kind"], "open_issue");
    assert_eq!(answer["actions"][0]["label"], "Open issue");
    assert_eq!(answer["actions"][0]["refs"], json!([setup.issue_ref]));
    assert_eq!(answer["actions"][0]["target"], source["target"]);
    assert_eq!(sync_answer["parts"], json!([{"kind": "text", "text": "Two issues need attention."}]));

    let entries = thread_entries(&setup);
    let typed: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry.get("root_answer").is_some())
        .collect();
    assert_eq!(typed.len(), 1, "exactly one final typed entry: {entries:?}");
    let stored = typed[0];
    assert_eq!(stored["id"], sync_answer["id"]);
    assert_eq!(stored["role"], "captain");
    assert_eq!(text_of(stored), "Two issues need attention.");
    assert_eq!(stored["root_answer"], *answer);
    assert_eq!(stored["root_answer"]["person_entry_id"], person["id"]);
    assert_eq!(
        entries.iter().filter(|entry| entry["id"] == person["id"]).count(),
        1
    );
    assert!(
        entries
            .iter()
            .filter(|entry| entry["id"] != sync_answer["id"])
            .all(|entry| entry.get("root_answer").is_none()),
        "only the final entry carries the annotation"
    );
    let prose: Vec<String> = entries
        .iter()
        .filter(|entry| entry["role"] == "captain" && entry["id"] != sync_answer["id"])
        .map(text_of)
        .collect();
    assert!(prose.contains(&"Here is the plain reply.".to_string()), "{prose:?}");
    let tool_output = entries
        .iter()
        .map(|entry| tool_output(entry, "monkey.submit_root_answer"))
        .find(|output| !output.is_empty())
        .expect("the host tool result is stored as a tool entry");
    assert!(tool_output.contains("\"accepted\":true"), "{tool_output}");
    assert!(!tool_output.contains("A recorded issue is in review."), "tool result carries no source content: {tool_output}");

    let (live_status, live) = call(
        &setup.api,
        "GET",
        &format!("/bots/{}/threads/{}/live", setup.root, setup.root_thread),
        "",
    );
    assert_eq!(live_status, 200, "{live}");
    assert!(
        !live.to_string().contains("root_answer"),
        "live progress exposes no structured candidate: {live}"
    );

    let reopened = FsStore::open(&setup.state).unwrap();
    let persisted = reopened.thread(&setup.root, &setup.root_thread).unwrap();
    let persisted_typed: Vec<_> = persisted
        .entries()
        .iter()
        .filter(|entry| entry.root_answer().is_some())
        .collect();
    assert_eq!(persisted_typed.len(), 1);
    let saved = persisted_typed[0].root_answer().unwrap();
    assert_eq!(saved.person_entry_id().as_str(), person["id"].as_str().unwrap());
    assert_eq!(saved.sources()[0].reference(), setup.issue_ref);
    assert!(saved.sources()[0].fields().is_empty());
    assert_eq!(persisted_typed[0].text(), "Two issues need attention.");

    assert!(setup.github.calls().is_empty(), "no gh call: {:?}", setup.github.calls());
    assert!(
        !setup.state.join("digests").exists(),
        "no digest record or digest model call was made"
    );
}

#[test]
fn default_off_gate_leaves_prose_untouched_even_when_the_engine_calls_the_tool() {
    let tmp = TempDir::new().unwrap();
    let setup = build_setup(&tmp, None);
    let (status, body) = post_turn(
        &setup,
        &root_input(
            &setup.issue_ref,
            "Must not attach.",
            "Plain answer with the gate off.",
        ),
    );
    assert_eq!(status, 201, "{body}");
    let answer = &body["entries"].as_array().unwrap()[1];
    assert!(answer.get("root_answer").is_none(), "no annotation when disabled: {answer}");
    assert_eq!(text_of(answer), "Plain answer with the gate off.");
    let entries = thread_entries(&setup);
    assert!(entries.iter().all(|entry| entry.get("root_answer").is_none()));
    assert_eq!(entries.len(), 3, "person, failed tool call, prose answer");
    let tool_output = entries
        .iter()
        .map(|entry| tool_output(entry, "monkey.submit_root_answer"))
        .find(|output| !output.is_empty())
        .expect("the tool refusal is stored");
    assert!(
        tool_output.contains("root answer turn context is missing or stale"),
        "{tool_output}"
    );
    assert!(
        !entries.iter().any(|entry| text_of(entry) == "Must not attach."),
        "the rejected candidate never becomes an entry"
    );
    assert!(setup.github.calls().is_empty());
}

#[test]
fn invalid_ref_returns_an_error_to_the_engine_and_keeps_the_plain_reply() {
    let tmp = TempDir::new().unwrap();
    let setup = build_setup(&tmp, Some("[root_answer]\nenabled = true\n"));
    let (status, body) = post_turn(
        &setup,
        &root_input("issue:missing:ref", "Bad summary.", "Plain reply after invalid call."),
    );
    assert_eq!(status, 201, "{body}");
    let answer = &body["entries"].as_array().unwrap()[1];
    assert!(answer.get("root_answer").is_none());
    assert_eq!(text_of(answer), "Plain reply after invalid call.");
    let entries = thread_entries(&setup);
    assert!(entries.iter().all(|entry| entry.get("root_answer").is_none()));
    let tool_output = entries
        .iter()
        .map(|entry| tool_output(entry, "monkey.submit_root_answer"))
        .find(|output| !output.is_empty())
        .expect("the validation error is stored as the tool result");
    assert!(tool_output.contains("no valid section or item cited"), "{tool_output}");
    assert!(entries.iter().any(|entry| text_of(entry) == "Plain reply after invalid call."));
    assert!(setup.github.calls().is_empty());
    assert!(!setup.state.join("digests").exists());
}

