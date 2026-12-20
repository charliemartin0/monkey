//! The MCP server end to end: real newline-delimited JSON-RPC bytes over the
//! stdio of a `monkeyd mcp` process, talking to a real `monkeyd serve` on an
//! isolated state root, with a fake engine that drives both a root turn and a
//! dispatch. One whole workflow, the way an external agent would run it.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{BIN, Daemon, MockModel, folder};
use monkeyd::config;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A dummy key: nothing here reaches a model, and no engine key is involved.
const KEY: &str = "mcp-conformance-not-a-secret";

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn start(state: &Path) -> Mcp {
        let mut child = Command::new(BIN)
            .arg("--state")
            .arg(state)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("monkeyd mcp starts");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Mcp {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn send_line(&mut self, message: &Value) {
        let mut bytes = serde_json::to_string(message).unwrap().into_bytes();
        bytes.push(b'\n');
        self.stdin.write_all(&bytes).unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_response(&mut self) -> Value {
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).unwrap();
        assert!(read > 0, "monkeyd mcp closed stdout without answering");
        assert!(!line.trim().is_empty(), "monkeyd mcp wrote a blank line");
        let response: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("not JSON-RPC: {error}: {line:?}"));
        assert_eq!(response["jsonrpc"], "2.0", "{response}");
        response
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send_line(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        let response = self.read_response();
        assert_eq!(response["id"], json!(id), "{response}");
        response
    }

    /// A tools/call that must succeed: no protocol error, and no tool error.
    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({ "name": name, "arguments": arguments }));
        assert!(
            response.get("error").is_none(),
            "{name} was a protocol error: {response}"
        );
        assert_eq!(
            response["result"]["isError"], false,
            "{name} was a tool error: {response}"
        );
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{name} carried no text: {response}"
        );
        response["result"]["structuredContent"].clone()
    }

    /// A tools/call that must fail as a typed tool error, not a protocol error.
    fn call_error(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({ "name": name, "arguments": arguments }));
        assert!(
            response.get("error").is_none(),
            "{name} should be a tool error, not a protocol error: {response}"
        );
        assert_eq!(
            response["result"]["isError"], true,
            "{name} should have failed: {response}"
        );
        response["result"]["structuredContent"]["error"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn init_repo(root: &Path) {
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "mcp@example.com"]);
    git(root, &["config", "user.name", "mcp conformance"]);
    fs::write(root.join("notes.txt"), "retry backoff grows without bound\n").unwrap();
    git(root, &["add", "notes.txt"]);
    git(root, &["commit", "-m", "notes"]);
}

fn state_with_engine(tmp: &TempDir) -> PathBuf {
    let state = tmp.path().join("state");
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    config::save_key(&state, KEY).unwrap();
    let agent_dir = state.join("engine/omp");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::write(agent_dir.join("models.yml"), "apiKey: TEST_KEY\n").unwrap();
    config::save_engine(&state, "local/test", None, None, Some("engine/omp")).unwrap();
    state
}

fn fake_omp(tmp: &TempDir) -> PathBuf {
    let executable = tmp.path().join("omp-double");
    fs::write(&executable, include_str!("fixtures/mcp-engine.py")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&executable, permissions).unwrap();
    }
    executable
}

fn until(what: &str, mut read: impl FnMut() -> Value, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let value = read();
        if done(&value) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {value}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn an_external_agent_drives_a_whole_workflow_over_stdio() {
    let tmp = TempDir::new().unwrap();
    let state = state_with_engine(&tmp);
    let project_folder = folder(tmp.path(), "otter-notes");
    init_repo(&project_folder);
    let omp = fake_omp(&tmp);
    let daemon = Daemon::start_with_omp(&state, Some(&omp));
    let mut mcp = Mcp::start(&state);

    // --- the handshake -------------------------------------------------------
    let opened = mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "monkey-conformance", "version": "1.0" },
        }),
    );
    assert_eq!(opened["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(opened["result"]["serverInfo"]["name"], "monkeyd");
    assert_eq!(
        opened["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
    mcp.send_line(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));

    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 30, "the tool table is thin: {}", tools.len());
    assert!(
        tools.iter().any(|tool| tool["name"] == "dispatches_evidence"),
        "the evidence tool is listed"
    );
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
    }

    // --- a project -----------------------------------------------------------
    let project = mcp.call("projects_create", json!({ "folder": project_folder }));
    let project_id = project["id"].as_str().unwrap().to_string();
    let project_bot = project["bots"][0].as_str().unwrap().to_string();
    assert_eq!(project["name"], "otter-notes");
    let projects = mcp.call("projects_list", json!({}));
    assert_eq!(projects["projects"][0]["id"], project_id);
    let read = mcp.call("projects_get", json!({ "project": project_id }));
    assert_eq!(read["id"], project_id);

    // --- an issue ------------------------------------------------------------
    let issue = mcp.call(
        "issues_file",
        json!({
            "project": project_id,
            "title": "Bound the retry backoff",
            "description": "notes.txt says the backoff grows without bound.",
        }),
    );
    let issue_id = issue["id"].as_str().unwrap().to_string();
    assert_eq!(issue["status"], "todo");
    assert!(issue["assignee"].is_null());
    let todo = mcp.call("issues_list", json!({ "project": project_id, "status": "todo" }));
    assert_eq!(todo["issues"].as_array().unwrap().len(), 1);
    let done = mcp.call("issues_list", json!({ "project": project_id, "status": "done" }));
    assert!(done["issues"].as_array().unwrap().is_empty());
    let assigned = mcp.call(
        "issues_assign",
        json!({ "project": project_id, "issue": issue_id, "bot": project_bot }),
    );
    assert_eq!(assigned["assignee"], project_bot);
    let commented = mcp.call(
        "issues_comment",
        json!({
            "project": project_id,
            "issue": issue_id,
            "bot": project_bot,
            "body": "Dispatching a read of notes.txt.",
        }),
    );
    assert_eq!(commented["comments"].as_array().unwrap().len(), 1);
    let moved = mcp.call(
        "issues_set_status",
        json!({ "project": project_id, "issue": issue_id, "status": "in_progress" }),
    );
    assert_eq!(moved["status"], "in_progress");
    let reread = mcp.call(
        "issues_get",
        json!({ "project": project_id, "issue": issue_id }),
    );
    assert_eq!(reread["status"], "in_progress");
    assert_eq!(
        reread["comments"][0]["body"],
        "Dispatching a read of notes.txt."
    );

    // --- a dispatch, its progress, its steer and its typed result ------------
    let bot_threads = mcp.call("bots_threads", json!({ "bot": project_bot }));
    let bot_thread = bot_threads["threads"][0]["id"].as_str().unwrap().to_string();
    let bad_retry = mcp.request("tools/call", json!({
        "name": "dispatches_file",
        "arguments": {
            "bot": project_bot, "project": project_id,
            "instruction": "Read notes.txt", "retry": "resume"
        }
    }));
    assert_eq!(bad_retry["error"]["code"], -32602);
    assert!(bad_retry["error"]["message"].as_str().unwrap().contains("fresh"), "{bad_retry}");
    let filed = mcp.call(
        "dispatches_file",
        json!({
            "bot": project_bot,
            "project": project_id,
            "instruction": "Read notes.txt and report what the retry backoff does.",
            "thread": bot_thread,
            "issue": issue_id,
            "retry": "fresh",
        }),
    );
    let dispatch_id = filed["id"].as_str().unwrap().to_string();
    assert_eq!(filed["bot"], project_bot);
    assert_eq!(filed["issue"], issue_id);
    let linked = mcp.call(
        "issues_get",
        json!({ "project": project_id, "issue": issue_id }),
    );
    assert_eq!(
        linked["assignee"], project_bot,
        "a dispatch assigns the issue it works"
    );

    let running = until(
        "the dispatch to report progress",
        || mcp.call("dispatches_get", json!({ "dispatch": dispatch_id })),
        |value| {
            value["state"] == "running"
                && value["progress"]["text"] == "reading the notes"
                && value["progress"]["tools"]
                    .as_array()
                    .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "read"))
        },
    );
    assert_eq!(running["state"], "running");
    assert_eq!(running["progress"]["text"], "reading the notes");
    assert_eq!(running["thread"], bot_thread);
    let linked = until(
        "the issue execution thread to be linked",
        || mcp.call("issues_get", json!({ "project": project_id, "issue": issue_id })),
        |value| value["threads"].as_array().is_some_and(|threads| {
            threads.iter().any(|thread| thread["id"] != bot_thread)
        }),
    );
    let execution_thread = linked["threads"].as_array().unwrap().iter()
        .find(|thread| thread["id"] != bot_thread)
        .unwrap()["id"].as_str().unwrap().to_string();

    let live = until(
        "the live works to show the dispatch",
        || {
            mcp.call(
                "bots_thread_live",
                json!({ "bot": project_bot, "thread": execution_thread }),
            )
        },
        |value| {
            value["works"].as_array().is_some_and(|works| {
                works.iter().any(|work| {
                    work["work"] == dispatch_id
                        && work["text"] == "reading the notes"
                        && work["tools"][0]["name"] == "read"
                })
            })
        },
    );
    let working = live["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["work"] == dispatch_id)
        .expect("the executing thread's live works name the dispatch");
    assert_eq!(working["text"], "reading the notes");
    assert_eq!(working["tools"][0]["name"], "read");
    assert!(
        working["thinking_blocks"].is_array(),
        "the live work carries the additive thinking-blocks list: {working}"
    );

    let steered = mcp.call(
        "dispatches_steer",
        json!({ "dispatch": dispatch_id, "text": "wrap it up with what you found" }),
    );
    assert_eq!(steered["id"], dispatch_id);

    let settled = until(
        "the dispatch to settle",
        || mcp.call("dispatches_get", json!({ "dispatch": dispatch_id })),
        |value| value["state"] == "settled",
    );
    assert_eq!(
        settled["result"]["summary"],
        "Read the notes and found the retry loop."
    );
    assert_eq!(settled["result"]["changed"][0], "notes.txt");
    assert_eq!(
        settled["result"]["findings"][0],
        "retry backoff is unbounded"
    );
    assert!(settled["result"]["questions"].as_array().unwrap().is_empty());
    let evidence = settled["result"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 3, "{settled}");
    assert_eq!(evidence[0]["kind"], "note");
    assert_eq!(evidence[0]["label"], "Before screenshot");
    assert!(
        evidence[0]["content"]
            .as_str()
            .is_some_and(|text| text.starts_with("missing:")),
        "{settled}"
    );
    assert!(evidence[0]["size"].as_u64().is_some(), "{settled}");
    assert_eq!(evidence[1]["kind"], "diagram_before");
    assert_eq!(evidence[1]["content"], "flowchart LR\n  a --> b");
    assert_eq!(evidence[2]["kind"], "proof_after");
    assert_eq!(evidence[2]["content"], "input -> ok");

    let listed_evidence =
        mcp.call("dispatches_evidence", json!({ "dispatch": dispatch_id }));
    assert_eq!(listed_evidence["dispatch"], dispatch_id.as_str());
    assert_eq!(
        listed_evidence["evidence"].as_array().unwrap().len(),
        3,
        "{listed_evidence}"
    );
    let read_evidence =
        mcp.call("dispatches_evidence", json!({ "dispatch": dispatch_id, "index": 1 }));
    assert_eq!(read_evidence["kind"], "diagram_before");
    assert_eq!(read_evidence["content"], "flowchart LR\n  a --> b");
    let read_note =
        mcp.call("dispatches_evidence", json!({ "dispatch": dispatch_id, "index": 0 }));
    assert_eq!(read_note["kind"], "note");
    assert!(
        read_note["content"]
            .as_str()
            .is_some_and(|text| text.starts_with("missing:")),
        "{read_note}"
    );
    let traversal = mcp.request(
        "tools/call",
        json!({
            "name": "dispatches_evidence",
            "arguments": { "dispatch": dispatch_id, "path": "../secret" }
        }),
    );
    assert_eq!(traversal["error"]["code"], -32602, "{traversal}");
    assert_eq!(
        settled["branch"],
        json!(format!("omp/task/{dispatch_id}")),
        "the settled dispatch names the branch its work is on"
    );
    assert!(
        settled["progress"].is_null(),
        "a settled dispatch reports no live progress"
    );
    assert!(
        settled["duration_ms"].as_u64().is_some(),
        "a settled dispatch carries its elapsed time: {settled}"
    );

    // --- the journal entry in the executing bot's thread ---------------------
    // The daemon writes the settled journal entry just after the dispatch
    // record settles, so the journal is read until the settlement lands.
    let journal = until(
        "the settled journal entry in the executing bot's thread",
        || {
            mcp.call(
                "bots_thread_get",
                json!({ "bot": project_bot, "thread": execution_thread }),
            )
        },
        |journal| {
            journal["entries"].as_array().is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry["work"] == dispatch_id && entry["work_state"] == "settled")
            })
        },
    );
    let entries = journal["entries"].as_array().unwrap();
    let states: Vec<&str> = entries
        .iter()
        .filter(|entry| entry["work"] == dispatch_id)
        .filter_map(|entry| entry["work_state"].as_str())
        .collect();
    assert!(
        states.contains(&"queued"),
        "the journal names the queue: {states:?}"
    );
    assert!(
        states.contains(&"settled"),
        "the journal names the settlement: {states:?}"
    );
    let settled_entry = entries
        .iter()
        .find(|entry| entry["work"] == dispatch_id && entry["work_state"] == "settled")
        .expect("the journal has the settled entry");
    assert_eq!(
        settled_entry["dispatch_result"]["summary"],
        "Read the notes and found the retry loop."
    );
    assert!(
        settled_entry["duration_ms"].as_u64().is_some(),
        "the terminal journal entry carries its elapsed time: {settled_entry}"
    );
    assert_eq!(settled_entry["dispatch_result"]["changed"][0], "notes.txt");
    assert!(
        entries
            .iter()
            .any(|entry| entry["role"] == "person" && entry["work"] == dispatch_id),
        "the assignment itself heads the journal"
    );
    let settled_live = until(
        "the executing thread's works to empty",
        || {
            mcp.call(
                "bots_thread_live",
                json!({ "bot": project_bot, "thread": execution_thread }),
            )
        },
        |live| live["works"].as_array().is_some_and(Vec::is_empty),
    );
    assert!(settled_live["works"].as_array().is_some_and(Vec::is_empty));
    let remaining = mcp.call(
        "dispatches_list",
        json!({ "project": project_id, "state": "running" }),
    );
    assert!(remaining["dispatches"].as_array().unwrap().is_empty());
    let listed_dispatches = mcp.call("dispatches_list", json!({ "bot": project_bot }));
    assert_eq!(listed_dispatches["dispatches"][0]["id"], dispatch_id);

    // --- a bot's rules -------------------------------------------------------
    let rules = mcp.call(
        "bots_rules",
        json!({ "bot": project_bot, "project": project_id }),
    );
    assert!(
        !rules["charter"].as_str().unwrap_or_default().is_empty(),
        "{rules}"
    );

    // --- an ask opened and answered, including a proposal ask ----------------
    let bots = mcp.call("bots_list", json!({}));
    let root = bots["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bot| bot["kind"] == "root")
        .expect("the root bot exists")
        .clone();
    let root_id = root["id"].as_str().unwrap().to_string();
    let root_threads = mcp.call("bots_threads", json!({ "bot": root_id }));
    let root_thread = root_threads["threads"][0]["id"].as_str().unwrap().to_string();

    // A proposal's evidence must cite text already in the root bot's thread.
    {
        use monkey_domain::{Entry, Id, Role, Timestamp};
        let store = monkey_fs::FsStore::open(&state).unwrap();
        let bot = Id::parse(root_id.as_str()).unwrap();
        let thread = Id::parse(root_thread.as_str()).unwrap();
        for (id, text) in [
            ("evidence1", "Prepare the weekly release"),
            ("evidence2", "Prepare the monthly release"),
        ] {
            let entry = Entry::new(
                Id::parse(id).unwrap(),
                Timestamp::from_millis(1),
                Role::Person,
                text,
            )
            .unwrap();
            monkey_app::ProjectStore::append_entry(&store, &bot, &thread, &entry).unwrap();
        }
    }

    let proposed = mcp.call(
        "bots_say",
        json!({
            "bot": root_id,
            "thread": root_thread,
            "text": json!({
                "__tool": "monkey.propose_bot",
                "pattern": "release",
                "name": "Release helper",
                "charter": "Prepare releases.",
                "evidence": ["weekly release", "monthly release"],
            })
            .to_string(),
        }),
    );
    assert!(
        proposed["entries"].is_array(),
        "saying something returns the turn's entries: {proposed}"
    );
    let open_asks = mcp.call("asks_list", json!({}));
    let ask = open_asks["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ask| ask["proposal"]["name"] == "Release helper")
        .cloned()
        .expect("the proposal is an ask waiting on the person");
    let ask_id = ask["id"].as_str().unwrap().to_string();
    assert_eq!(ask["bot"], root_id);
    assert_eq!(ask["thread"], root_thread);
    let activity = mcp.call("activity_get", json!({}));
    assert!(
        activity["roster"]["bots"].as_array().is_some_and(|bots| !bots.is_empty()),
        "activity lists the roster: {activity}"
    );
    assert!(
        activity["health"]["version"].as_str().is_some(),
        "activity carries the daemon version: {activity}"
    );
    let home = mcp.call("home_get", json!({}));
    assert!(
        home["needs"]["asks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == ask_id),
        "home names the ask that needs the person: {home}"
    );
    let answered = mcp.call(
        "asks_answer",
        json!({ "ask": ask_id, "answer": "Accept" }),
    );
    assert_eq!(answered["resolution"], "answered");
    assert_eq!(answered["proposal"]["state"], "accepted");
    let after = mcp.call("asks_list", json!({}));
    assert!(
        !after["asks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == ask_id),
        "an answered ask is no longer open"
    );
    let bots = mcp.call("bots_list", json!({}));
    assert!(
        bots["bots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|bot| bot["name"] == "Release helper"),
        "accepting the proposal created the bot: {bots}"
    );

    // A second proposal, declined this time.
    mcp.call(
        "bots_say",
        json!({
            "bot": root_id,
            "thread": root_thread,
            "text": json!({
                "__tool": "monkey.propose_bot",
                "pattern": "release",
                "name": "Declined helper",
                "charter": "Prepare releases.",
                "evidence": ["weekly release", "monthly release"],
            })
            .to_string(),
        }),
    );
    let open_asks = mcp.call("asks_list", json!({}));
    let second = open_asks["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ask| ask["proposal"]["name"] == "Declined helper")
        .cloned()
        .expect("the second proposal is an ask");
    let declined = mcp.call(
        "asks_decline",
        json!({ "ask": second["id"].as_str().unwrap() }),
    );
    assert_eq!(declined["resolution"], "declined");
    assert_eq!(declined["proposal"]["state"], "dismissed");

    // --- typed errors, never invented results --------------------------------
    let missing = mcp.call_error("projects_get", json!({ "project": "no-such-project" }));
    assert_eq!(missing["type"], "not_found");
    assert_eq!(missing["status"], 404);
    let bad = mcp.request(
        "tools/call",
        json!({ "name": "issues_set_status", "arguments": { "project": project_id, "issue": issue_id, "status": "blocked" } }),
    );
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    assert!(
        bad["error"]["message"]
            .as_str()
            .unwrap()
            .contains("is not an issue status"),
        "{bad}"
    );

    // --- with the daemon gone, a tool says so and starts nothing -------------
    daemon.stop();
    let offline = mcp.call_error("projects_list", json!({}));
    assert_eq!(offline["type"], "daemon_not_running", "{offline}");
    let message = offline["message"].as_str().unwrap();
    assert!(message.contains("monkeyd is not running"), "{message}");
    assert!(
        message.contains("monkeyd --state"),
        "it names how to start it: {message}"
    );
}

#[test]
fn bots_say_and_thread_get_carry_attachments_and_reply_to_over_mcp() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("mcp noted");
    let state = tmp.path().join("state");
    config::save_config(&state, &mock.base_url, "mock-model", None).unwrap();
    config::save_key(&state, KEY).unwrap();
    let project_folder = folder(tmp.path(), "composer-mcp");
    let attached = tmp.path().join("attached.txt");
    fs::write(&attached, b"mcp attached bytes").unwrap();
    let big = tmp.path().join("big.bin");
    let big_file = fs::File::create(&big).unwrap();
    big_file
        .set_len(monkey_app::ports::MAX_ATTACHMENT_FILE_BYTES + 1)
        .unwrap();

    let daemon = Daemon::start(&state);
    let mut mcp = Mcp::start(&state);
    let opened = mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "composer-conformance", "version": "1.0" },
        }),
    );
    assert_eq!(opened["result"]["serverInfo"]["name"], "monkeyd");
    mcp.send_line(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));

    let tools = mcp.request("tools/list", json!({}))["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        tools.len(),
        45,
        "43 tools plus pulls_list for the cross-project pull list and activity_get for the snapshot"
    );
    let say = tools
        .iter()
        .find(|tool| tool["name"] == "bots_say")
        .unwrap();
    assert_eq!(say["inputSchema"]["properties"]["attachments"]["type"], "array");
    assert_eq!(say["inputSchema"]["properties"]["reply_to"]["type"], "string");
    assert_eq!(
        say["inputSchema"]["properties"]["attachments"]["items"]["required"][0],
        "path"
    );

    let project = mcp.call("projects_create", json!({ "folder": project_folder }));
    let project_bot = project["bots"][0].as_str().unwrap().to_string();
    let thread = project["thread"].as_str().unwrap().to_string();

    let first = mcp.call(
        "bots_say",
        json!({ "bot": project_bot, "thread": thread, "text": "first" }),
    );
    assert!(first["entries"][0]["reply_to"].is_null());
    let first_id = first["entries"][0]["id"].as_str().unwrap().to_string();

    let second = mcp.call(
        "bots_say",
        json!({
            "bot": project_bot,
            "thread": thread,
            "text": "with file",
            "attachments": [{ "path": attached.to_string_lossy(), "name": "Attached.txt" }],
            "reply_to": first_id,
        }),
    );
    let person = &second["entries"][0];
    assert_eq!(person["reply_to"], json!(first_id));
    let parts = person["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2, "{person}");
    assert_eq!(parts[1]["kind"], "file");
    assert_eq!(parts[1]["name"], "Attached.txt");
    assert_eq!(parts[1]["size"], 18);
    let stored = parts[1]["path"].as_str().unwrap().to_string();
    assert_eq!(fs::read(&stored).unwrap(), b"mcp attached bytes");

    let transcript = mcp.call(
        "bots_thread_get",
        json!({ "bot": project_bot, "thread": thread }),
    );
    let served = transcript["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == person["id"])
        .expect("bots_thread_get serves the attached entry");
    assert_eq!(served["reply_to"], json!(first_id));
    assert_eq!(served["parts"], person["parts"]);

    // Attachment-only messages work through the tool too.
    let only_file = mcp.call(
        "bots_say",
        json!({
            "bot": project_bot,
            "thread": thread,
            "attachments": [{ "path": stored }],
        }),
    );
    assert_eq!(only_file["entries"][0]["parts"].as_array().unwrap().len(), 1);
    assert_eq!(only_file["entries"][0]["parts"][0]["kind"], "file");

    let entries_now = |mcp: &mut Mcp, bot: &str, thread: &str| {
        mcp.call(
            "bots_thread_get",
            json!({ "bot": bot, "thread": thread }),
        )["entries"]
            .as_array()
            .unwrap()
            .len()
    };
    let before = entries_now(&mut mcp, &project_bot, &thread);

    // Missing file: the daemon's typed 400 comes through as invalid_request.
    let missing_path = tmp.path().join("missing.txt");
    let missing = mcp.call_error(
        "bots_say",
        json!({
            "bot": project_bot,
            "thread": thread,
            "text": "draft missing",
            "attachments": [{ "path": missing_path.to_string_lossy() }],
        }),
    );
    assert_eq!(missing["type"], "invalid_request", "{missing}");
    assert_eq!(missing["status"], 400);
    assert!(
        missing["message"]
            .as_str()
            .unwrap()
            .contains(&missing_path.to_string_lossy().to_string()),
        "{missing}"
    );

    // Over the per-file cap: typed 400 naming the file and the cap.
    let too_large = mcp.call_error(
        "bots_say",
        json!({
            "bot": project_bot,
            "thread": thread,
            "text": "draft big",
            "attachments": [{ "path": big.to_string_lossy() }],
        }),
    );
    assert_eq!(too_large["type"], "invalid_request", "{too_large}");
    assert_eq!(too_large["status"], 400);
    assert!(
        too_large["message"]
            .as_str()
            .unwrap()
            .contains(&monkey_app::ports::MAX_ATTACHMENT_FILE_BYTES.to_string()),
        "{too_large}"
    );
    assert_eq!(
        entries_now(&mut mcp, &project_bot, &thread),
        before,
        "refused drafts are not stored"
    );

    // Malformed attachment shape is refused at the schema, before the daemon.
    let bad_shape = mcp.request(
        "tools/call",
        json!({
            "name": "bots_say",
            "arguments": {
                "bot": project_bot,
                "thread": thread,
                "text": "draft shape",
                "attachments": [{ "name": "no path" }],
            },
        }),
    );
    assert_eq!(bad_shape["error"]["code"], -32602, "{bad_shape}");

    // A reply naming an entry in another thread is a typed 404.
    let bots = mcp.call("bots_list", json!({}));
    let root_id = bots["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bot| bot["kind"] == "root")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let root_thread = mcp.call("bots_threads", json!({ "bot": root_id }))["threads"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let root_message = mcp.call(
        "bots_say",
        json!({ "bot": root_id, "thread": root_thread, "text": "root first" }),
    );
    let root_entry = root_message["entries"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let foreign = mcp.call_error(
        "bots_say",
        json!({
            "bot": project_bot,
            "thread": thread,
            "text": "draft foreign reply",
            "reply_to": root_entry,
        }),
    );
    assert_eq!(foreign["type"], "not_found", "{foreign}");
    assert_eq!(foreign["status"], 404);
    assert!(
        foreign["message"].as_str().unwrap().contains(&root_entry),
        "{foreign}"
    );
    assert_eq!(entries_now(&mut mcp, &project_bot, &thread), before);

    daemon.stop();
}
