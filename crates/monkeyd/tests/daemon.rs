//! The daemon as a process: it creates a project and its bot, keeps them
//! across a restart, and refuses to run twice on one state root.

mod common;

use std::fs;
use std::process::Command;

use common::{BIN, Daemon, folder};
use tempfile::TempDir;

#[test]
fn the_daemon_creates_a_project_with_its_bot_and_the_state_survives_a_restart() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "otter-notes");

    let project = {
        let daemon = Daemon::start(&state);
        let project = daemon
            .client()
            .post(
                "/projects",
                &serde_json::json!({ "folder": project_folder }),
            )
            .unwrap();
        assert_eq!(project["name"], "otter-notes");

        let id = project["id"].as_str().unwrap();
        let dir = state.join("projects").join(id);
        assert!(dir.join("project.toml").is_file());
        assert!(dir.join("crew.md").is_file());
        let bot = project["captains"][0]["id"].as_str().unwrap();
        let bot_dir = state.join("bots").join(bot);
        assert!(bot_dir.join("bot.toml").is_file());
        assert!(bot_dir.join("rules.md").is_file());
        assert!(bot_dir.join("notes.md").is_file());
        assert!(bot_dir.join("catch-up.md").is_file());
        assert_eq!(fs::read_to_string(bot_dir.join("AGENTS.md")).unwrap(), "");
        daemon.stop();
        project
    };

    let daemon = Daemon::start(&state);
    let listed = daemon.client().get("/projects").unwrap();
    let listed = listed["projects"].as_array().unwrap();
    assert_eq!(
        listed.len(),
        1,
        "the project survived the restart: {listed:?}"
    );
    assert_eq!(listed[0]["id"], project["id"]);
    assert_eq!(listed[0]["thread"], project["thread"]);
}

#[test]
fn a_second_daemon_on_the_same_state_refuses_and_leaves_the_first_alone() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "one");
    let daemon = Daemon::start(&state);
    let project = daemon
        .client()
        .post(
            "/projects",
            &serde_json::json!({ "folder": project_folder }),
        )
        .unwrap();

    let second = Command::new(BIN)
        .arg("--state")
        .arg(&state)
        .arg("serve")
        .output()
        .expect("second monkeyd runs");
    assert!(!second.status.success(), "a second daemon must fail");
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(stderr.contains("already"), "{stderr}");
    assert!(stderr.contains("monkey.sock"), "{stderr}");

    assert_eq!(daemon.client().get("/health").unwrap()["ok"], true);
    let listed = daemon.client().get("/projects").unwrap();
    assert_eq!(listed["projects"][0]["id"], project["id"]);
}

#[test]
fn a_stale_socket_from_a_dead_daemon_is_replaced() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(state.join("projects")).unwrap();
    fs::write(state.join("monkey.sock"), b"not a socket").unwrap();

    let daemon = Daemon::start(&state);
    assert_eq!(daemon.client().get("/health").unwrap()["ok"], true);
}

#[test]
fn creating_a_project_over_the_cli_prints_it() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "cli-made");
    let daemon = Daemon::start(&state);

    let out = Command::new(BIN)
        .args(["--state", state.to_str().unwrap(), "project", "new"])
        .arg(&project_folder)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("created cli-made"), "{stdout}");
    assert!(
        stdout.contains(project_folder.to_str().unwrap()),
        "{stdout}"
    );

    let listed = daemon.client().get("/projects").unwrap();
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);
}

#[test]
fn issues_are_created_listed_and_moved_over_the_socket() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "otter-notes");
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let project = client
        .post(
            "/projects",
            &serde_json::json!({ "folder": project_folder }),
        )
        .unwrap();
    let id = project["id"].as_str().unwrap();

    let created = client
        .post(
            &format!("/projects/{id}/issues"),
            &serde_json::json!({ "title": "Draw the parts" }),
        )
        .unwrap();
    assert_eq!(created["title"], "Draw the parts");
    assert_eq!(created["status"], "todo", "an issue starts in todo");
    assert_eq!(created["body"], "");
    let issue = created["id"].as_str().unwrap();

    client
        .post(
            &format!("/projects/{id}/issues"),
            &serde_json::json!({ "title": "A rail", "body": "Two views." }),
        )
        .unwrap();

    let listed = client.get(&format!("/projects/{id}/issues")).unwrap();
    let listed = listed["issues"].as_array().unwrap();
    assert_eq!(listed.len(), 2, "{listed:?}");

    let moved = client
        .post(
            &format!("/projects/{id}/issues/{issue}/status"),
            &serde_json::json!({ "status": "in_progress" }),
        )
        .unwrap();
    assert_eq!(moved["status"], "in_progress");

    let reviewed = client
        .post(
            &format!("/projects/{id}/issues/{issue}/status"),
            &serde_json::json!({ "status": "in_review" }),
        )
        .unwrap();
    assert_eq!(reviewed["status"], "in_review");
    let canceled = client
        .post(
            &format!("/projects/{id}/issues/{issue}/status"),
            &serde_json::json!({ "status": "canceled" }),
        )
        .unwrap();
    assert_eq!(canceled["status"], "canceled");

    let refused = client.post(
        &format!("/projects/{id}/issues/{issue}/status"),
        &serde_json::json!({ "status": "blocked" }),
    );
    assert!(refused.is_err(), "unknown statuses are still refused");
}

#[test]
fn an_issue_lists_its_comment_linked_pull_and_poll_asks() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "otter-notes");
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let project = client
        .post(
            "/projects",
            &serde_json::json!({ "folder": project_folder }),
        )
        .unwrap();
    let id = project["id"].as_str().unwrap();
    let read = client.get(&format!("/projects/{id}")).unwrap();
    let bot = read["bots"][0].as_str().unwrap();

    let created = client
        .post(
            &format!("/projects/{id}/issues"),
            &serde_json::json!({
                "title": "Draw the parts",
                "description": "A table.",
                "state": "todo",
                "external_ticket": "JIRA-1"
            }),
        )
        .unwrap();
    assert_eq!(created["description"], "A table.");
    assert_eq!(created["status"], "todo");
    assert_eq!(created["external_ticket"], "JIRA-1");
    assert!(created["assignee"].is_null());
    assert!(created["pull_request"].is_null());
    assert!(created["comments"].as_array().unwrap().is_empty());
    assert!(created["asks"].as_array().unwrap().is_empty());
    let issue = created["id"].as_str().unwrap();

    let commented = client
        .post(
            &format!("/projects/{id}/issues/{issue}/comments"),
            &serde_json::json!({ "bot": bot, "body": "drew the table" }),
        )
        .unwrap();
    assert_eq!(commented["comments"][0]["bot"], bot);
    assert_eq!(commented["comments"][0]["body"], "drew the table");

    let linked = client
        .post(
            &format!("/projects/{id}/issues/{issue}/pull"),
            &serde_json::json!({ "url": "https://github.com/acme/demo/pull/12?token=ghp_secret" }),
        )
        .unwrap();
    assert_eq!(
        linked["pull_request"],
        "https://github.com/acme/demo/pull/12"
    );
    assert!(!linked["pull_request"].as_str().unwrap().contains("ghp_"));

    let listed = client.get(&format!("/projects/{id}/issues")).unwrap();
    let row = &listed["issues"][0];
    assert_eq!(row["comments"][0]["body"], "drew the table");
    assert_eq!(row["pull_request"], "https://github.com/acme/demo/pull/12");
    assert!(row["asks"].as_array().unwrap().is_empty());
}

#[test]
fn an_issue_is_assigned_to_a_bot_that_may_act_in_the_project() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "otter-notes");
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let project = client
        .post(
            "/projects",
            &serde_json::json!({ "folder": project_folder }),
        )
        .unwrap();
    let id = project["id"].as_str().unwrap();
    let read = client.get(&format!("/projects/{id}")).unwrap();
    let bot = read["bots"][0].as_str().unwrap();
    let issue = client
        .post(
            &format!("/projects/{id}/issues"),
            &serde_json::json!({ "title": "Assign me", "description": "A body." }),
        )
        .unwrap();
    let issue_id = issue["id"].as_str().unwrap();
    assert!(issue["assignee"].is_null());

    let assigned = client
        .post(
            &format!("/projects/{id}/issues/{issue_id}/assign"),
            &serde_json::json!({ "bot": bot }),
        )
        .unwrap();
    assert_eq!(assigned["assignee"], bot);
    assert_eq!(assigned["status"], "todo", "assigning moves nothing else");
    let reread = client
        .get(&format!("/projects/{id}/issues/{issue_id}"))
        .unwrap();
    assert_eq!(reread["assignee"], bot);

    let unknown = client.post(
        &format!("/projects/{id}/issues/{issue_id}/assign"),
        &serde_json::json!({ "bot": "nobody" }),
    );
    assert!(unknown.is_err(), "an unknown bot cannot be assigned: {unknown:?}");
    let missing = client.post(
        &format!("/projects/{id}/issues/{issue_id}/assign"),
        &serde_json::json!({}),
    );
    assert!(missing.is_err(), "a missing bot is refused: {missing:?}");
}

#[test]
fn a_project_lists_its_bots_with_their_threads() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "crew");
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let project = client
        .post(
            "/projects",
            &serde_json::json!({ "folder": project_folder }),
        )
        .unwrap();
    let id = project["id"].as_str().unwrap();

    let read = client.get(&format!("/projects/{id}")).unwrap();
    let captains = read["captains"].as_array().expect("the bots are listed");
    assert_eq!(captains.len(), 1, "{captains:?}");
    assert_eq!(captains[0]["name"], "crew", "the project's own bot");
    assert_eq!(captains[0]["kind"], "project");
    let threads = captains[0]["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1, "with the thread it answers on");
    assert_eq!(
        threads[0]["id"], project["thread"],
        "the project's first thread"
    );
    assert!(threads[0]["entries"].as_array().unwrap().is_empty());
}

#[test]
fn posting_agents_sets_the_bots_file_and_reports_it() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "rules");
    let daemon = Daemon::start(&state);
    let project = daemon
        .client()
        .post("/projects", &serde_json::json!({ "folder": project_folder }))
        .unwrap();
    let bot = project["captains"][0]["id"].as_str().unwrap();
    let path = state.join("bots").join(bot).join("AGENTS.md");
    assert_eq!(fs::read_to_string(&path).unwrap(), "");

    let set = daemon
        .client()
        .post(
            &format!("/bots/{bot}/agents"),
            &serde_json::json!({ "text": "Prefer small diffs.\n" }),
        )
        .unwrap();
    assert_eq!(set["agents_md"], "Prefer small diffs.\n");
    assert_eq!(set["kind"], "project");
    assert!(
        set["scene"]
            .as_str()
            .unwrap()
            .contains("You work the issue you were assigned"),
        "{set}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "Prefer small diffs.\n");
}
