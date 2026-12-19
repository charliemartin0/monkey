//! `GET /pulls` and the `pulls_list` MCP tool against a fake `gh` script and
//! git repos: open/closed/draft scoping, per-repo degradation, verdict rollup
//! and the short in-process cache.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::{BIN, Daemon};
use monkeyd::ClientError;
use serde_json::{Value, json};
use tempfile::TempDir;

const FAKE_GH: &str = include_str!("fixtures/fake_gh.py");

fn install_fake_gh(dir: &Path) -> PathBuf {
    let path = dir.join("fake-gh.py");
    fs::write(&path, FAKE_GH).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn git_repo(dir: &Path, remote: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let init = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["init", "-q"])
        .status()
        .expect("git init runs");
    assert!(init.success(), "git init failed in {}", dir.display());
    let added = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["remote", "add", "origin", remote])
        .status()
        .expect("git remote add runs");
    assert!(added.success(), "git remote add failed in {}", dir.display());
    fs::canonicalize(dir).unwrap()
}

fn pr_list_lines(log: &Path) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with("pr list"))
        .map(str::to_string)
        .collect()
}

fn row<'a>(body: &'a Value, repo: &str, number: u64) -> &'a Value {
    body["pulls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["repo"] == repo && row["number"] == number)
        .unwrap_or_else(|| panic!("missing {repo}#{number} in {body}"))
}

fn repo_row<'a>(body: &'a Value, repo: &str) -> &'a Value {
    body["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["repo"] == repo)
        .unwrap_or_else(|| panic!("missing repo {repo} in {body}"))
}

fn has_project(row: &Value, project: &str) -> bool {
    row["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == project)
}

#[test]
fn pulls_lists_open_closed_and_drafts_with_degradation_rollup_and_cache() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let log = tmp.path().join("gh.log");
    let fake = install_fake_gh(tmp.path());
    let alpha = git_repo(&tmp.path().join("alpha"), "https://github.com/acme/alpha.git");
    let alpha2 = git_repo(&tmp.path().join("alpha2"), "git@github.com:acme/alpha.git");
    let beta = git_repo(
        &tmp.path().join("beta"),
        "ssh://git@github.com/acme/beta.git",
    );
    let broken = git_repo(
        &tmp.path().join("broken"),
        "https://x-access-token:ghp_remotesecret@github.com/acme/broken.git",
    );
    let gitlab = git_repo(
        &tmp.path().join("gamma"),
        "https://gitlab.com/acme/gamma.git",
    );
    let plain = tmp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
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
    let client = daemon.client();
    let create = |folder: &Path| {
        client
            .post("/projects", &json!({ "folder": folder.to_str().unwrap() }))
            .unwrap()
    };
    let p_alpha = create(&alpha);
    let p_alpha2 = create(&alpha2);
    let p_beta = create(&beta);
    let p_broken = create(&broken);
    let p_gitlab = create(&gitlab);
    let p_plain = create(&plain);
    let alpha_id = p_alpha["id"].as_str().unwrap().to_string();
    let alpha2_id = p_alpha2["id"].as_str().unwrap().to_string();
    let beta_id = p_beta["id"].as_str().unwrap().to_string();
    let broken_id = p_broken["id"].as_str().unwrap().to_string();
    let gitlab_id = p_gitlab["id"].as_str().unwrap().to_string();
    let plain_id = p_plain["id"].as_str().unwrap().to_string();

    // Default: every open PR across every project's GitHub repos, with drafts
    // kept distinct and the broken repo degraded instead of dropped.
    let first = client.get("/pulls").unwrap();
    assert_eq!(first["cached"], false);
    assert_eq!(first["ttl_secs"], 30);
    assert_eq!(first["bounds"]["open_per_repo"], 100);
    assert_eq!(first["bounds"]["closed_per_repo"], 25);
    assert!(first["fetched_at"].is_string());
    let names: Vec<&str> = first["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["repo"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["acme/alpha", "acme/beta", "acme/broken"]);
    assert!(
        !names.contains(&"acme/gamma"),
        "a non-GitHub origin contributes no repo"
    );

    let alpha_repo = repo_row(&first, "acme/alpha");
    assert_eq!(alpha_repo["readable"], true);
    assert!(alpha_repo["error"].is_null());
    assert!(has_project(alpha_repo, &alpha_id));
    assert!(has_project(alpha_repo, &alpha2_id));
    assert!(alpha_repo["fetched_at"].is_string());

    let broken_repo = repo_row(&first, "acme/broken");
    assert_eq!(broken_repo["readable"], false);
    let error_text = broken_repo["error"].as_str().unwrap();
    assert!(error_text.contains("gh refused"), "{error_text}");
    assert!(!error_text.contains("ghp_supersecret"), "{error_text}");
    assert!(!error_text.contains("github_pat_abc123"), "{error_text}");
    assert!(has_project(broken_repo, &broken_id));

    let pulls = first["pulls"].as_array().unwrap();
    assert_eq!(pulls.len(), 3, "closed PRs are excluded by default: {first}");
    let order: Vec<(&str, u64)> = pulls
        .iter()
        .map(|row| (row["repo"].as_str().unwrap(), row["number"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        order,
        vec![("acme/beta", 30), ("acme/alpha", 21), ("acme/alpha", 20)],
        "rows are newest-updated first"
    );

    let open = row(&first, "acme/alpha", 21);
    assert_eq!(open["title"], "Add global pulls wire");
    assert_eq!(open["state"], "open");
    assert_eq!(open["draft"], false);
    assert_eq!(open["url"], "https://github.com/acme/alpha/pull/21");
    assert_eq!(open["author"], "ada");
    assert_eq!(open["base"], "main");
    assert_eq!(open["head"], "feat/pulls-wire");
    assert_eq!(open["additions"], 120);
    assert_eq!(open["deletions"], 14);
    assert_eq!(open["created_at"], "2026-12-18T10:00:00Z");
    assert_eq!(open["updated_at"], "2026-12-19T00:30:00Z");
    assert_eq!(open["verdict"], "passing");
    assert_eq!(open["checks_total"], 3);
    assert_eq!(open["readable"], true);
    assert!(open["error"].is_null());
    assert!(has_project(open, &alpha_id));
    assert!(has_project(open, &alpha2_id));

    let draft = row(&first, "acme/alpha", 20);
    assert_eq!(draft["state"], "open");
    assert_eq!(draft["draft"], true);
    assert_eq!(draft["author"], "grace");
    assert_eq!(draft["verdict"], "pending");
    assert_eq!(draft["checks_total"], 1);

    let failing = row(&first, "acme/beta", 30);
    assert_eq!(failing["state"], "open");
    assert_eq!(failing["draft"], false);
    assert_eq!(failing["verdict"], "failing");
    assert_eq!(failing["checks_total"], 1);
    assert!(has_project(failing, &beta_id));

    assert!(
        !first.to_string().contains("ghp_remotesecret"),
        "a credentialed origin never leaks: {first}"
    );

    // The default read asked gh once per repository (alpha is shared by two
    // projects and fetched once; broken fails once).
    let calls_after_first = pr_list_lines(&log);
    assert_eq!(calls_after_first.len(), 3, "{calls_after_first:?}");
    assert_eq!(
        calls_after_first
            .iter()
            .filter(|line| line.contains("--repo acme/alpha"))
            .count(),
        1
    );
    assert!(
        calls_after_first
            .iter()
            .any(|line| line.contains("pr list --repo acme/alpha --state open --limit 100")),
        "{calls_after_first:?}"
    );

    // Immediate serve inside the TTL: no new gh calls, same fetched_at.
    let second = client.get("/pulls").unwrap();
    assert_eq!(second["cached"], true);
    assert_eq!(second["fetched_at"], first["fetched_at"]);
    assert_eq!(pr_list_lines(&log).len(), calls_after_first.len());

    // The cache is per repository, so a project scope inside the TTL is free
    // and shows only that project's repository rows.
    let scoped = client.get(&format!("/pulls?project={beta_id}")).unwrap();
    assert_eq!(scoped["cached"], true);
    assert_eq!(scoped["pulls"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["pulls"][0]["number"], 30);
    assert_eq!(scoped["repos"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["repos"][0]["repo"], "acme/beta");
    assert_eq!(pr_list_lines(&log).len(), calls_after_first.len());

    // A project with no GitHub repository gets an honest empty list.
    let empty = client.get(&format!("/pulls?project={plain_id}")).unwrap();
    assert!(empty["pulls"].as_array().unwrap().is_empty());
    assert!(empty["repos"].as_array().unwrap().is_empty());
    assert_eq!(empty["cached"], false);
    let gitlab_only = client.get(&format!("/pulls?project={gitlab_id}")).unwrap();
    assert!(gitlab_only["pulls"].as_array().unwrap().is_empty());
    assert!(gitlab_only["repos"].as_array().unwrap().is_empty());

    // state=closed adds recently closed and merged PRs, capped at 25 per repo.
    let closed = client.get("/pulls?state=closed").unwrap();
    assert_eq!(closed["cached"], false);
    let closed_pulls = closed["pulls"].as_array().unwrap();
    let alpha_closed: Vec<&Value> = closed_pulls
        .iter()
        .filter(|row| row["repo"] == "acme/alpha" && row["state"] != "open")
        .collect();
    assert_eq!(alpha_closed.len(), 1);
    assert_eq!(alpha_closed[0]["number"], 19);
    assert_eq!(alpha_closed[0]["state"], "closed");
    assert_eq!(alpha_closed[0]["verdict"], "failing");

    let beta_recent: Vec<&Value> = closed_pulls
        .iter()
        .filter(|row| row["repo"] == "acme/beta" && row["state"] != "open")
        .collect();
    assert_eq!(beta_recent.len(), 25, "closed cap is 25 per repo");
    let merged = row(&closed, "acme/beta", 28);
    assert_eq!(merged["state"], "merged");
    assert_eq!(merged["verdict"], "passing");
    assert_eq!(merged["checks_total"], 1);
    assert!(row(&closed, "acme/beta", 127)["state"] == "closed");
    assert_eq!(
        row(&closed, "acme/beta", 127)["verdict"], "none",
        "no checks rolls up to none"
    );
    assert!(
        !beta_recent.iter().any(|row| row["number"] == 101),
        "the twice-oldest closed row is capped away: {beta_recent:?}"
    );
    assert!(closed_pulls.iter().any(|row| row["repo"] == "acme/alpha" && row["number"] == 21));
    assert_eq!(closed_pulls.len(), 3 + 26);

    let calls_after_closed = pr_list_lines(&log);
    assert_eq!(calls_after_closed.len(), calls_after_first.len() + 7);
    let closed_again = client.get("/pulls?state=closed").unwrap();
    assert_eq!(closed_again["cached"], true);
    assert_eq!(pr_list_lines(&log).len(), calls_after_closed.len());

    // Refusals are typed and never touch gh.
    match client.get("/pulls?state=merged").unwrap_err() {
        ClientError::Refused { status, message } => {
            assert_eq!(status, 400, "{message}");
            assert!(message.contains("state must be"), "{message}");
        }
        other => panic!("unexpected error: {other}"),
    }
    match client.get("/pulls?project=no-such-project").unwrap_err() {
        ClientError::Refused { status, .. } => assert_eq!(status, 404),
        other => panic!("unexpected error: {other}"),
    }

    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains("env:GH_TOKEN=unset GITHUB_TOKEN=unset"),
        "{logged}"
    );
    assert!(!logged.contains("should-be-stripped"), "{logged}");
    for line in pr_list_lines(&log) {
        assert!(!line.starts_with("pr merge"), "{line}");
        assert!(!line.contains(" --merge"), "{line}");
        assert!(!line.contains("--ready"), "{line}");
        assert!(!line.contains("approve"), "{line}");
        assert!(!line.contains("ghp_"), "{line}");
    }

    daemon.stop();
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
fn pulls_list_mcp_tool_mirrors_the_route_and_validates_arguments() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let log = tmp.path().join("gh.log");
    let fake = install_fake_gh(tmp.path());
    let alpha = git_repo(&tmp.path().join("alpha"), "https://github.com/acme/alpha.git");
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GH", fake.clone().into_os_string()),
            ("FAKE_GH_LOG", log.clone().into_os_string()),
            ("FAKE_GH_SCENARIO", "ok".into()),
        ],
    );
    let mut mcp = Mcp::start(&daemon.state);
    let opened = mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "pulls-list-test", "version": "1.0" },
        }),
    );
    assert!(opened.get("error").is_none(), "{opened}");
    let message = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let mut bytes = serde_json::to_string(&message).unwrap().into_bytes();
    bytes.push(b'\n');
    mcp.stdin.write_all(&bytes).unwrap();
    mcp.stdin.flush().unwrap();

    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "pulls_list")
        .unwrap_or_else(|| panic!("pulls_list missing from tools/list"));
    let description = tool["description"].as_str().unwrap().to_ascii_lowercase();
    assert!(description.contains("never merges"), "{description}");
    assert!(description.contains("ready"), "{description}");
    assert!(description.contains("cached"), "{description}");
    assert_eq!(tool["inputSchema"]["properties"]["project"]["type"], "string");
    assert_eq!(
        tool["inputSchema"]["properties"]["state"]["enum"],
        json!(["open", "closed"])
    );

    let project = mcp.call(
        "projects_create",
        json!({ "folder": alpha.to_str().unwrap() }),
    );
    let project_id = project["id"].as_str().unwrap().to_string();

    let all = mcp.call("pulls_list", json!({}));
    assert_eq!(all["pulls"].as_array().unwrap().len(), 2);
    assert_eq!(all["repos"].as_array().unwrap().len(), 1);
    assert_eq!(all["repos"][0]["repo"], "acme/alpha");
    assert_eq!(all["cached"], false);

    let scoped = mcp.call("pulls_list", json!({ "project": project_id }));
    assert_eq!(scoped["pulls"].as_array().unwrap().len(), 2);
    assert_eq!(scoped["cached"], true, "the repo list is still inside the TTL");

    let closed = mcp.call("pulls_list", json!({ "state": "closed" }));
    assert!(
        closed["pulls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["number"] == 19 && row["state"] == "closed")
    );

    let error = mcp.protocol_error("pulls_list", json!({ "state": "merged" }));
    assert_eq!(error["code"], -32602, "{error}");
    let error = mcp.protocol_error("pulls_list", json!({ "repo": "acme/alpha" }));
    assert_eq!(error["code"], -32602, "{error}");
    let error = mcp.protocol_error("pulls_list", json!({ "project": "../escape" }));
    assert_eq!(error["code"], -32602, "{error}");

    daemon.stop();
}
