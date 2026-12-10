//! Routines over the running daemon: a wake-up lands in the transcript with no
//! model call behind it, and the interval is remembered across a restart.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::{BIN, Daemon, MockModel, folder};
use monkeyd::config;
use serde_json::{Value, json};
use tempfile::TempDir;

fn routine_entries(daemon: &Daemon, project: &Value) -> Vec<Value> {
    let id = project["id"].as_str().unwrap();
    let thread = project["thread"].as_str().unwrap();
    let transcript = daemon
        .client()
        .get(&format!("/projects/{id}/threads/{thread}"))
        .unwrap();
    transcript["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry["role"] == "routine")
        .collect()
}

fn wait_for_routine_entry(daemon: &Daemon, project: &Value) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let entries = routine_entries(daemon, project);
        if !entries.is_empty() {
            return entries;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("no routine entry landed within ten seconds");
}

#[test]
fn a_routine_wakes_the_captain_with_no_model_call() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let state = tmp.path().join("state");
    config::save_config(&state, &mock.base_url, "mock-model", None).unwrap();
    config::save_key(&state, "sk-test-not-a-real-key").unwrap();
    let project_folder = folder(tmp.path(), "routines");

    let daemon = Daemon::start(&state);
    let project = daemon
        .client()
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let id = project["id"].as_str().unwrap();

    let routine: Value = daemon
        .client()
        .post(
            &format!("/projects/{id}/routines"),
            &json!({
                "name": "morning",
                "every_secs": 1,
                "prompt": "read the notes",
            }),
        )
        .unwrap();
    assert_eq!(routine["name"], "morning");
    assert_eq!(routine["every_secs"], 1);

    let entries = wait_for_routine_entry(&daemon, &project);
    assert_eq!(entries[0]["parts"][0]["kind"], "text");
    assert_eq!(entries[0]["parts"][0]["text"], "read the notes");
    assert!(mock.requests().is_empty(), "a routine calls no model");

    let routines: Value = daemon
        .client()
        .get(&format!("/projects/{id}/routines"))
        .unwrap();
    assert!(
        !routines["routines"][0]["last_run_ms"].is_null(),
        "the routine remembers when it ran: {routines}"
    );
}

#[test]
fn the_interval_survives_a_restart_and_the_entry_stays() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "kept");

    let (project, seen) = {
        let daemon = Daemon::start(&state);
        let project = daemon
            .client()
            .post("/projects", &json!({ "folder": project_folder }))
            .unwrap();
        let id = project["id"].as_str().unwrap();
        daemon
            .client()
            .post(
                &format!("/projects/{id}/routines"),
                &json!({ "name": "tick", "every_secs": 3600, "prompt": "wake up" }),
            )
            .unwrap();
        let seen = wait_for_routine_entry(&daemon, &project);
        daemon.stop();
        (project, seen)
    };

    let daemon = Daemon::start(&state);
    let entries = routine_entries(&daemon, &project);
    assert_eq!(entries.len(), seen.len(), "the entry survived the restart");
    let id = project["id"].as_str().unwrap();
    let routines: Value = daemon
        .client()
        .get(&format!("/projects/{id}/routines"))
        .unwrap();
    assert_eq!(routines["routines"][0]["every_secs"], 3600);
    assert!(!routines["routines"][0]["last_run_ms"].is_null());
}

#[test]
fn the_cli_adds_a_routine() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let project_folder = folder(tmp.path(), "cli-routine");
    let daemon = Daemon::start(&state);
    let project = daemon
        .client()
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();

    let out = Command::new(BIN)
        .args([
            "--state",
            state.to_str().unwrap(),
            "routine",
            "new",
            "--name",
            "hourly",
            "--every",
            "3600",
            "--prompt",
            "check the plan",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("hourly every 3600s"), "{stdout}");

    let id = project["id"].as_str().unwrap();
    let routines: Value = daemon
        .client()
        .get(&format!("/projects/{id}/routines"))
        .unwrap();
    assert_eq!(routines["routines"][0]["name"], "hourly");
    assert_eq!(routines["routines"][0]["prompt"], "check the plan");
}
