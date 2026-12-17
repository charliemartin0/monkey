//! The GitHub PR tools through the daemon and `monkeyd mcp`, against a fake
//! `gh` script. No live GitHub, no token, and no path that merges or marks a
//! pull request ready.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::{BIN, Daemon};
use serde_json::{Value, json};
use tempfile::TempDir;

const FAKE_GH: &str = include_str!("fixtures/fake_gh.py");

fn install_fake_gh(dir: &Path) -> PathBuf {
    let path = dir.join("fake-gh.py");
    fs::write(&path, FAKE_GH).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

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

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let mut bytes = serde_json::to_string(&message).unwrap().into_bytes();
        bytes.push(b'\n');
        self.stdin.write_all(&bytes).unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).unwrap();
        assert!(read > 0, "monkeyd mcp closed stdout without answering");
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], json!(id), "{response}");
        response
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert!(
            response.get("error").is_none(),
            "{name} protocol error: {response}"
        );
        assert_eq!(
            response["result"]["isError"], false,
            "{name} failed: {response}"
        );
        response["result"]["structuredContent"].clone()
    }

    fn protocol_error(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert!(
            response.get("error").is_some(),
            "{name} should be refused: {response}"
        );
        response["error"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_pr_tools_read_open_a_draft_comment_and_edit_against_a_fake_gh() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let log = tmp.path().join("gh.log");
    let fake = install_fake_gh(tmp.path());
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GH", fake.clone().into_os_string()),
            ("FAKE_GH_LOG", log.clone().into_os_string()),
            ("FAKE_GH_SCENARIO", "ok".into()),
            ("GH_TOKEN", "should-be-stripped".into()),
            ("GITHUB_TOKEN", "should-be-stripped".into()),
        ],
    );

    let mut mcp = Mcp::start(&daemon.state);
    let listed = mcp.request(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test" } }),
    );
    assert!(listed.get("error").is_none(), "{listed}");
    let message = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let mut bytes = serde_json::to_string(&message).unwrap().into_bytes();
    bytes.push(b'\n');
    mcp.stdin.write_all(&bytes).unwrap();
    mcp.stdin.flush().unwrap();

    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    for name in [
        "pr_get",
        "pr_checks",
        "pr_comments",
        "pr_create",
        "pr_comment",
        "pr_edit",
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is missing from tools/list"));
        let description = tool["description"].as_str().unwrap();
        let lower = description.to_ascii_lowercase();
        assert!(lower.contains("never merges"), "{name}: {description}");
        assert!(lower.contains("ready"), "{name}: {description}");
    }
    for absent in ["pr_merge", "pr_ready", "pr_approve", "pr_review"] {
        assert!(
            !tools.iter().any(|tool| tool["name"] == absent),
            "{absent} must not exist"
        );
    }

    // A refused argument never asks the daemon.
    let error = mcp.protocol_error("pr_get", json!({ "repo": "acme/demo" }));
    assert_eq!(error["code"], -32602, "{error}");
    let error = mcp.protocol_error("pr_edit", json!({ "repo": "acme/demo", "number": 12 }));
    assert_eq!(error["code"], -32602, "{error}");

    let folder = tmp.path().join("repo");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("notes.txt"), "hello\n").unwrap();
    let project = mcp.call(
        "projects_create",
        json!({ "folder": folder.to_str().unwrap() }),
    );
    let project_id = project["id"].as_str().unwrap().to_string();
    let issue = mcp.call(
        "issues_file",
        json!({
            "project": project_id,
            "title": "Add PR tools",
            "description": "Read, comment, edit.",
        }),
    );
    let issue_id = issue["id"].as_str().unwrap().to_string();

    let overview = mcp.call("pr_get", json!({ "repo": "acme/demo", "number": 12 }));
    assert_eq!(overview["title"], "Add PR tools");
    assert_eq!(overview["state"], "open");
    assert_eq!(overview["draft"], true);
    assert_eq!(overview["base"], "main");
    assert_eq!(overview["head"], "feat/pr-tools");
    assert_eq!(overview["mergeable"], "mergeable");
    assert_eq!(overview["review_decision"], "approved");
    assert_eq!(overview["approvals"], 1);
    assert_eq!(overview["additions"], 40);
    assert_eq!(overview["deletions"], 7);
    assert_eq!(overview["body"], "body from gh");
    assert_eq!(overview["url"], "https://github.com/acme/demo/pull/12");

    let by_url = mcp.call(
        "pr_get",
        json!({ "url": "https://github.com/acme/demo/pull/12" }),
    );
    assert_eq!(by_url["number"], 12);

    let checks = mcp.call("pr_checks", json!({ "repo": "acme/demo", "number": 12 }));
    assert_eq!(checks["verdict"], "failing");
    assert_eq!(checks["total"], 3);
    assert_eq!(checks["failing"][0]["name"], "build");
    assert_eq!(checks["failing"][0]["conclusion"], "failure");
    assert_eq!(
        checks["failing"][0]["url"],
        "https://github.com/acme/demo/runs/9"
    );
    assert_eq!(checks["pending"].as_array().unwrap().len(), 1);
    assert_eq!(checks["pending"][0]["name"], "ci/pending");

    let comments = mcp.call("pr_comments", json!({ "repo": "acme/demo", "number": 12 }));
    let list = comments["comments"].as_array().unwrap();
    let bodies: Vec<&str> = list.iter().map(|c| c["body"].as_str().unwrap()).collect();
    assert_eq!(
        bodies,
        vec![
            "newest issue note",
            "inline note",
            "older issue note",
            "resolved inline"
        ]
    );
    let inline = &list[1];
    assert_eq!(inline["kind"], "review");
    assert_eq!(inline["path"], "src/lib.rs");
    assert_eq!(inline["line"], 42);
    assert_eq!(inline["resolved"], false);
    assert!(list[0]["resolved"].is_null());
    assert_eq!(list[3]["line"], 7);
    assert_eq!(list[3]["resolved"], true);

    let created = mcp.call(
        "pr_create",
        json!({
            "repo": "acme/demo",
            "title": "Add PR tools",
            "body": "read, comment, edit",
            "base": "main",
            "head": "feat/pr-tools",
            "project": project_id,
            "issue": issue_id,
        }),
    );
    assert_eq!(created["draft"], true);
    assert_eq!(created["url"], "https://github.com/acme/demo/pull/12");
    assert_eq!(created["linked_issue"], issue_id);
    let issue_after = mcp.call(
        "issues_get",
        json!({ "project": project_id, "issue": issue_id }),
    );
    assert_eq!(
        issue_after["pull_request"],
        "https://github.com/acme/demo/pull/12"
    );

    let commented = mcp.call(
        "pr_comment",
        json!({ "repo": "acme/demo", "number": 12, "body": "looks good" }),
    );
    assert_eq!(
        commented["url"],
        "https://github.com/acme/demo/pull/12#issuecomment-99"
    );

    let edited = mcp.call(
        "pr_edit",
        json!({ "url": "https://github.com/acme/demo/pull/12", "title": "Better title" }),
    );
    assert_eq!(edited["title"], "Add PR tools");

    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains("pr create --draft --repo acme/demo"),
        "{logged}"
    );
    assert!(
        logged.contains("pr comment 12 --repo acme/demo --body looks good"),
        "{logged}"
    );
    assert!(
        logged.contains("pr edit 12 --repo acme/demo --title Better title"),
        "{logged}"
    );
    assert!(
        logged.contains("env:GH_TOKEN=unset GITHUB_TOKEN=unset"),
        "{logged}"
    );
    for line in logged.lines().filter(|line| line.starts_with("pr ")) {
        assert!(!line.starts_with("pr merge"), "{line}");
        assert!(!line.contains(" --ready"), "{line}");
        assert!(!line.contains("approve"), "{line}");
        assert!(!line.contains("--admin"), "{line}");
    }
    assert!(!logged.contains("should-be-stripped"), "{logged}");

    daemon.stop();
}

#[test]
fn pr_tool_errors_are_typed_for_missing_gh_logged_out_and_refusal() {
    let tmp = TempDir::new().unwrap();
    let fake = install_fake_gh(tmp.path());

    // Missing gh: the binary does not exist.
    let state = tmp.path().join("state-missing");
    let daemon = Daemon::start_with_env(
        &state,
        &[("MONKEY_GH", tmp.path().join("no-such-gh").into_os_string())],
    );
    let (status, body) = call(
        &daemon,
        "/pulls/get",
        json!({ "repo": "acme/demo", "number": 12 }),
    );
    assert_eq!(status, 503, "{body}");
    assert!(body.to_string().contains("gh is not available"), "{body}");
    daemon.stop();

    // Not logged in.
    let state = tmp.path().join("state-logged-out");
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GH", fake.clone().into_os_string()),
            ("FAKE_GH_SCENARIO", "logged_out".into()),
        ],
    );
    let (status, body) = call(
        &daemon,
        "/pulls/get",
        json!({ "repo": "acme/demo", "number": 12 }),
    );
    assert_eq!(status, 503, "{body}");
    assert!(body.to_string().contains("not logged in"), "{body}");
    daemon.stop();

    // A non-zero exit is a refusal, redacted.
    let state = tmp.path().join("state-refused");
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GH", fake.clone().into_os_string()),
            ("FAKE_GH_SCENARIO", "refused".into()),
        ],
    );
    let (status, body) = call(
        &daemon,
        "/pulls/get",
        json!({ "repo": "acme/demo", "number": 12 }),
    );
    assert_eq!(status, 502, "{body}");
    let text = body.to_string();
    assert!(text.contains("gh refused"), "{text}");
    assert!(!text.contains("ghp_supersecret"), "{text}");
    daemon.stop();
}

fn call(daemon: &Daemon, path: &str, body: Value) -> (u16, Value) {
    let client = daemon.client();
    match client.post(path, &body) {
        Ok(value) => (200, value),
        Err(monkeyd::ClientError::Refused { status, message }) => {
            (status, json!({ "error": message }))
        }
        Err(error) => panic!("unexpected client error: {error}"),
    }
}
