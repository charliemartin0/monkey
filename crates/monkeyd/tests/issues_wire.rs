//! The enriched issue wire: compose/edit fields, linked PR/dispatch/thread
//! chips, reverse links on PR and dispatch payloads, and cross-project issue
//! addressing over both the daemon socket and `monkeyd mcp`.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::{BIN, Daemon};
use monkey_app::ports::ProjectStore;
use monkey_domain::{Dispatch, DispatchResult, DispatchState, Id, Timestamp};
use monkey_fs::FsStore;
use serde_json::{Value, json};
use tempfile::TempDir;

const FAKE_GH: &str = include_str!("fixtures/fake_gh.py");

fn install_fake_gh(dir: &Path) -> PathBuf {
    let path = dir.join("fake-gh.py");
    fs::write(&path, FAKE_GH).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn referenced(error: &impl std::fmt::Display) -> String {
    error.to_string()
}

#[test]
fn issues_compose_edit_links_and_address_across_projects() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let fake = install_fake_gh(tmp.path());
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GH", fake.into_os_string()),
            ("FAKE_GH_SCENARIO", "ok".into()),
        ],
    );
    let client = daemon.client();

    let folder_a = common::folder(tmp.path(), "alpha");
    let folder_b = common::folder(tmp.path(), "beta");
    let project_a = client
        .post("/projects", &json!({ "folder": folder_a }))
        .unwrap();
    let project_b = client
        .post("/projects", &json!({ "folder": folder_b }))
        .unwrap();
    let a = project_a["id"].as_str().unwrap().to_string();
    let b = project_b["id"].as_str().unwrap().to_string();
    let bot_a = project_a["bots"][0].as_str().unwrap().to_string();
    let bot_b = project_b["bots"][0].as_str().unwrap().to_string();
    let thread_a = project_a["thread"].as_str().unwrap().to_string();
    let thread_b = project_b["thread"].as_str().unwrap().to_string();

    // The existing compose shape still works and new fields default empty.
    let plain = client
        .post(
            &format!("/projects/{a}/issues"),
            &json!({ "title": "Plain compose", "description": "Still valid." }),
        )
        .unwrap();
    let plain_id = plain["id"].as_str().unwrap().to_string();
    assert_eq!(plain["project"], json!(a));
    assert_eq!(plain["qualified_id"], json!(format!("{a}/{plain_id}")));
    assert_eq!(plain["description"], json!("Still valid."));
    assert!(plain["priority"].is_null());
    assert_eq!(plain["labels"], json!([]));
    assert!(plain["dispatch"].is_null());
    assert!(plain["thread"].is_null());
    assert!(plain["pull_request"].is_null());
    assert!(plain["assignee"].is_null());
    assert!(plain["completed_at"].is_null());
    assert_eq!(plain["pulls"], json!([]));
    assert_eq!(plain["dispatches"], json!([]));
    assert_eq!(plain["threads"], json!([]));

    let enriched = client
        .post(
            &format!("/projects/{a}/issues"),
            &json!({
                "title": "Enriched compose",
                "description": "With every field.",
                "priority": "high",
                "labels": [" bug ", "ui", "bug", ""],
                "assignee": bot_a,
                "pull_request": "https://github.com/acme/demo/pull/12?token=ghp_secret",
                "thread": thread_a,
                "external_ticket": "JIRA-7",
            }),
        )
        .unwrap();
    let issue_a = enriched["id"].as_str().unwrap().to_string();
    assert_eq!(enriched["priority"], json!("high"));
    assert_eq!(enriched["labels"], json!(["bug", "ui"]));
    assert_eq!(enriched["assignee"], json!(bot_a));
    assert_eq!(enriched["thread"], json!(thread_a));
    assert_eq!(enriched["external_ticket"], json!("JIRA-7"));
    assert_eq!(
        enriched["pull_request"],
        json!("https://github.com/acme/demo/pull/12")
    );
    assert!(!enriched.to_string().contains("ghp_"));
    let pulls = enriched["pulls"].as_array().unwrap();
    assert_eq!(pulls.len(), 1, "{enriched}");
    assert_eq!(pulls[0]["repo"], json!("acme/demo"));
    assert_eq!(pulls[0]["number"], json!(12));
    assert_eq!(pulls[0]["title"], json!("Add PR tools"));
    assert_eq!(pulls[0]["state"], json!("open"));
    assert_eq!(pulls[0]["draft"], json!(true));
    assert_eq!(pulls[0]["verdict"], json!("failing"));
    assert_eq!(pulls[0]["readable"], json!(true));
    assert!(pulls[0]["error"].is_null());
    let threads = enriched["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1, "{enriched}");
    assert_eq!(threads[0]["id"], json!(thread_a));
    assert_eq!(threads[0]["bot"], json!(bot_a));
    assert_eq!(threads[0]["project"], json!(a));
    assert!(!threads[0]["session"].as_str().unwrap().is_empty());

    // A dispatch tied to the issue is exposed as a chip and points back.
    let dispatch_id = Id::parse("dispatch-chip-1").unwrap();
    let result = DispatchResult::new(
        "Did the thing\nsecond line",
        vec!["src/a.rs".into()],
        Vec::new(),
        Vec::new(),
        None,
    )
    .unwrap();
    let dispatch = Dispatch::restore(
        dispatch_id.clone(),
        Id::parse(&bot_a).unwrap(),
        Some(Id::parse(&thread_a).unwrap()),
        Some(Id::parse(&a).unwrap()),
        "Do the thing",
        DispatchState::Settled,
        Timestamp::from_millis(1_700_000_000_500),
        None,
        Some("omp/task/x".into()),
        None,
        None,
        Some(result),
        None,
    )
    .unwrap()
    .with_issue(Some(Id::parse(&issue_a).unwrap()));
    let store = FsStore::open(&state).unwrap();
    store.save_dispatch(&dispatch).unwrap();

    let detail_a = client
        .get(&format!("/issues/{a}/{issue_a}"))
        .unwrap();
    assert_eq!(detail_a["qualified_id"], json!(format!("{a}/{issue_a}")));
    let chips = detail_a["dispatches"].as_array().unwrap();
    assert_eq!(chips.len(), 1, "{detail_a}");
    assert_eq!(chips[0]["id"], json!("dispatch-chip-1"));
    assert_eq!(chips[0]["issue"], json!(issue_a));
    assert_eq!(chips[0]["state"], json!("settled"));
    assert_eq!(chips[0]["summary"], json!("Did the thing"));
    assert_eq!(chips[0]["thread"], json!(thread_a));

    let dispatch_get = client.get("/dispatches/dispatch-chip-1").unwrap();
    assert_eq!(dispatch_get["issue"], json!(issue_a));
    assert_eq!(
        dispatch_get["issue_qualified_id"],
        json!(format!("{a}/{issue_a}"))
    );

    // The PR surface carries the issue ids in the other direction.
    let pr = client
        .post("/pulls/get", &json!({ "repo": "acme/demo", "number": 12 }))
        .unwrap();
    assert_eq!(pr["issues"].as_array().unwrap().len(), 1, "{pr}");
    assert_eq!(pr["issues"][0]["id"], json!(issue_a));
    assert_eq!(pr["issues"][0]["project"], json!(a));
    assert_eq!(pr["issues"][0]["qualified_id"], json!(format!("{a}/{issue_a}")));
    assert_eq!(pr["issues"][0]["status"], json!("todo"));
    let checks = client
        .post("/pulls/checks", &json!({ "repo": "acme/demo", "number": 12 }))
        .unwrap();
    assert_eq!(checks["verdict"], json!("failing"));
    assert_eq!(checks["issues"][0]["id"], json!(issue_a));

    // A second project's issue is enumerable with the first, with qualified ids.
    let other = client
        .post(
            &format!("/projects/{b}/issues"),
            &json!({ "title": "Other project", "priority": "low", "labels": ["beta"] }),
        )
        .unwrap();
    let issue_b = other["id"].as_str().unwrap().to_string();
    assert_eq!(other["project"], json!(b));

    // A legacy row without the new fields still loads with empty defaults.
    let legacy_dir = state.join("projects").join(&a).join("issues");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(
        legacy_dir.join("legacy-one.toml"),
        "id = \"legacy-one\"\ntitle = \"Legacy\"\nstatus = \"todo\"\nbody = \"\"\n",
    )
    .unwrap();
    let legacy = client.get(&format!("/issues/{a}/legacy-one")).unwrap();
    assert_eq!(legacy["title"], json!("Legacy"));
    assert!(legacy["priority"].is_null());
    assert_eq!(legacy["labels"], json!([]));
    assert!(legacy["dispatch"].is_null());
    assert!(legacy["thread"].is_null());
    assert_eq!(legacy["pulls"], json!([]));
    assert_eq!(legacy["dispatches"], json!([]));
    assert_eq!(legacy["threads"], json!([]));

    let all = client.get("/issues").unwrap();
    let rows = all["issues"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{all}");
    assert!(
        rows.iter()
            .any(|row| row["id"] == json!(issue_a) && row["project"] == json!(a))
    );
    assert!(
        rows.iter()
            .any(|row| row["id"] == json!(issue_b) && row["qualified_id"] == json!(format!("{b}/{issue_b}")))
    );
    assert!(
        rows.iter()
            .any(|row| row["id"] == json!("legacy-one") && row["project"] == json!(a))
    );

    let by_bot = client.get(&format!("/bots/{bot_b}/issues")).unwrap();
    assert_eq!(by_bot["issues"].as_array().unwrap().len(), 1);
    assert_eq!(by_bot["issues"][0]["id"], json!(issue_b));

    // The existing per-project routes keep working as aliases.
    let via_alias = client
        .get(&format!("/projects/{a}/issues/{issue_a}"))
        .unwrap();
    assert_eq!(via_alias["qualified_id"], detail_a["qualified_id"]);
    let edited = client
        .post(
            &format!("/projects/{a}/issues/{issue_a}/edit"),
            &json!({
                "title": "Renamed",
                "description": "New body.",
                "status": "in_progress",
                "priority": "medium",
                "labels": ["ui", "api", "ui"],
                "dispatch": "dispatch-chip-1",
            }),
        )
        .unwrap();
    assert_eq!(edited["title"], json!("Renamed"));
    assert_eq!(edited["description"], json!("New body."));
    assert_eq!(edited["status"], json!("in_progress"));
    assert_eq!(edited["priority"], json!("medium"));
    assert_eq!(edited["labels"], json!(["ui", "api"]));
    assert_eq!(edited["dispatch"], json!("dispatch-chip-1"));
    assert_eq!(edited["assignee"], json!(bot_a), "unnamed fields are kept");

    // Every nullable field clears explicitly through the cross-project route.
    let cleared = client
        .post(
            &format!("/issues/{a}/{issue_a}/edit"),
            &json!({
                "priority": null,
                "labels": [],
                "assignee": "",
                "pull_request": null,
                "dispatch": null,
                "thread": null,
                "external_ticket": null,
            }),
        )
        .unwrap();
    assert!(cleared["priority"].is_null());
    assert_eq!(cleared["labels"], json!([]));
    assert!(cleared["assignee"].is_null());
    assert!(cleared["pull_request"].is_null());
    assert!(cleared["dispatch"].is_null());
    assert!(cleared["thread"].is_null());
    assert!(cleared["external_ticket"].is_null());
    assert_eq!(cleared["pulls"], json!([]));
    let cleared_threads = cleared["threads"].as_array().unwrap();
    assert_eq!(cleared_threads.len(), 1);
    assert_eq!(cleared_threads[0]["id"], json!(thread_a));
    assert_eq!(cleared_threads[0]["bot"], json!(bot_a));
    assert!(!cleared_threads[0]["session"].as_str().unwrap().is_empty());

    // Refusals leave the issue as it was.
    let bad_priority = client
        .post(
            &format!("/issues/{a}/{issue_a}/edit"),
            &json!({ "priority": "blocker" }),
        )
        .unwrap_err();
    assert!(referenced(&bad_priority).contains("priority"));
    let foreign_dispatch = client
        .post(
            &format!("/issues/{b}/{issue_b}/edit"),
            &json!({ "dispatch": "dispatch-chip-1" }),
        )
        .unwrap_err();
    assert!(referenced(&foreign_dispatch).contains("not in project"));
    let unknown_thread = client
        .post(
            &format!("/issues/{a}/{issue_a}/edit"),
            &json!({ "thread": "no-such-thread" }),
        )
        .unwrap_err();
    assert!(referenced(&unknown_thread).contains("not found"));
    let foreign_assignee = client
        .post(
            &format!("/issues/{a}/{issue_a}/edit"),
            &json!({ "assignee": bot_b }),
        )
        .unwrap_err();
    assert!(referenced(&foreign_assignee).contains("not found"));
    let still = client.get(&format!("/issues/{a}/{issue_a}")).unwrap();
    assert_eq!(still["title"], json!("Renamed"));
    assert!(still["priority"].is_null());

    // Home rows name the project and qualified identity too.
    let home = client.get("/home").unwrap();
    let projects = home["projects"].as_array().unwrap();
    let row_a = projects
        .iter()
        .find(|project| project["id"] == json!(a))
        .unwrap()["issues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(plain_id))
        .unwrap();
    assert_eq!(row_a["project"], json!(a));
    assert_eq!(row_a["qualified_id"], json!(format!("{a}/{plain_id}")));
    assert_eq!(row_a["labels"], json!([]));
    assert!(row_a["priority"].is_null());

    // Keep the unused thread id read so the fixture stays explicit.
    assert!(!thread_b.is_empty());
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
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_issue_tools_carry_the_enriched_fields_and_cross_project_listing() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let fake = install_fake_gh(tmp.path());
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GH", fake.into_os_string()),
            ("FAKE_GH_SCENARIO", "ok".into()),
        ],
    );
    let mut mcp = Mcp::start(&daemon.state);
    let _ = mcp.request(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test" } }),
    );
    let message = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let mut bytes = serde_json::to_string(&message).unwrap().into_bytes();
    bytes.push(b'\n');
    mcp.stdin.write_all(&bytes).unwrap();
    mcp.stdin.flush().unwrap();

    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "issues_update"));
    for name in ["issues_file", "issues_list", "issues_get"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        let description = tool["description"].as_str().unwrap().to_ascii_lowercase();
        assert!(description.contains("project"), "{name}: {description}");
    }

    let folder_a = tmp.path().join("mcp-alpha");
    fs::create_dir_all(&folder_a).unwrap();
    fs::write(folder_a.join("main.rs"), "fn main() {}\n").unwrap();
    let folder_b = tmp.path().join("mcp-beta");
    fs::create_dir_all(&folder_b).unwrap();
    fs::write(folder_b.join("main.rs"), "fn main() {}\n").unwrap();
    let project_a = mcp.call(
        "projects_create",
        json!({ "folder": folder_a.to_str().unwrap() }),
    );
    let project_b = mcp.call(
        "projects_create",
        json!({ "folder": folder_b.to_str().unwrap() }),
    );
    let a = project_a["id"].as_str().unwrap().to_string();
    let b = project_b["id"].as_str().unwrap().to_string();
    let bot_a = project_a["bots"][0].as_str().unwrap().to_string();
    let thread_a = project_a["thread"].as_str().unwrap().to_string();

    let created = mcp.call(
        "issues_file",
        json!({
            "project": a,
            "title": "Enriched over MCP",
            "description": "With fields.",
            "priority": "urgent",
            "labels": ["mcp", "wire"],
            "assignee": bot_a,
            "pull_request": "https://github.com/acme/demo/pull/12",
            "thread": thread_a,
        }),
    );
    let issue_a = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["project"], json!(a));
    assert_eq!(created["qualified_id"], json!(format!("{a}/{issue_a}")));
    assert_eq!(created["priority"], json!("urgent"));
    assert_eq!(created["labels"], json!(["mcp", "wire"]));
    assert_eq!(created["assignee"], json!(bot_a));
    assert_eq!(created["thread"], json!(thread_a));
    assert_eq!(created["pulls"][0]["number"], json!(12));
    assert_eq!(created["pulls"][0]["state"], json!("open"));
    assert_eq!(created["pulls"][0]["verdict"], json!("failing"));

    let got = mcp.call("issues_get", json!({ "project": a, "issue": issue_a }));
    assert_eq!(got["priority"], json!("urgent"));
    assert_eq!(got["pulls"][0]["title"], json!("Add PR tools"));
    assert_eq!(got["threads"][0]["id"], json!(thread_a));

    let other = mcp.call(
        "issues_file",
        json!({ "project": b, "title": "Second project" }),
    );
    let issue_b = other["id"].as_str().unwrap().to_string();
    let all = mcp.call("issues_list", json!({}));
    let rows = all["issues"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{all}");
    assert!(
        rows.iter()
            .any(|row| row["id"] == json!(issue_a) && row["project"] == json!(a))
    );
    assert!(
        rows.iter()
            .any(|row| row["id"] == json!(issue_b) && row["qualified_id"] == json!(format!("{b}/{issue_b}")))
    );
    let only_b = mcp.call("issues_list", json!({ "project": b }));
    assert_eq!(only_b["issues"].as_array().unwrap().len(), 1);
    assert_eq!(only_b["issues"][0]["id"], json!(issue_b));

    let updated = mcp.call(
        "issues_update",
        json!({
            "project": a,
            "issue": issue_a,
            "priority": null,
            "labels": [],
            "assignee": "",
            "thread": "",
            "status": "in_review",
        }),
    );
    assert!(updated["priority"].is_null());
    assert_eq!(updated["labels"], json!([]));
    assert!(updated["assignee"].is_null());
    assert!(updated["thread"].is_null());
    assert_eq!(updated["status"], json!("in_review"));

    let pr = mcp.call("pr_get", json!({ "repo": "acme/demo", "number": 12 }));
    assert_eq!(pr["issues"][0]["id"], json!(issue_a));
    assert_eq!(pr["issues"][0]["qualified_id"], json!(format!("{a}/{issue_a}")));

    let daemon = daemon;
    let _ = daemon.state;
}
