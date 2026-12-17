//! The Claude Code engine through the daemon: Settings selection, typed
//! sign-in state, a real turn mapped into the transcript, and a dispatch that
//! settles a Monkey typed result on its branch. All against a fake CLI script.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Daemon, folder};
use monkey_app::EngineKind;
use monkeyd::config;
use serde_json::{Value, json};
use tempfile::TempDir;

const SCRIPT: &str = include_str!("../../monkey-claude/tests/fixtures/fake_claude.py");

struct FakeClaude {
    _dir: TempDir,
    bin: PathBuf,
    behavior: PathBuf,
    record: PathBuf,
}

impl FakeClaude {
    fn new(mut behavior: Value) -> FakeClaude {
        let dir = TempDir::new().unwrap();
        let bin = dir.path().join("fake-claude");
        let behavior_path = dir.path().join("behavior.json");
        let record = dir.path().join("record.jsonl");
        fs::write(&bin, SCRIPT).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        behavior["record"] = json!(record.to_string_lossy());
        if behavior.get("version").is_none() {
            behavior["version"] = json!("2.1.300 (Claude Code)");
        }
        if behavior.get("auth").is_none() {
            behavior["auth"] = json!("ok");
        }
        fs::write(&behavior_path, behavior.to_string()).unwrap();
        FakeClaude {
            _dir: dir,
            bin,
            behavior: behavior_path,
            record,
        }
    }

    fn set(&self, mut behavior: Value) {
        behavior["record"] = json!(self.record.to_string_lossy());
        if behavior.get("version").is_none() {
            behavior["version"] = json!("2.1.300 (Claude Code)");
        }
        if behavior.get("auth").is_none() {
            behavior["auth"] = json!("ok");
        }
        fs::write(&self.behavior, behavior.to_string()).unwrap();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "Monkey Test"]);
    git(
        dir,
        &["config", "user.email", "monkey-test@example.invalid"],
    );
    fs::write(dir.join("README.md"), "base\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "base"]);
}

fn claude_state(tmp: &TempDir, initial: EngineKind) -> PathBuf {
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    config::save_engine(&state, "synthetic/a-model", None, None, None).unwrap();
    config::set_engine_kind(&state, initial, None).unwrap();
    state
}

#[test]
fn claude_runs_a_turn_and_a_dispatch_through_the_daemon() {
    let tmp = TempDir::new().unwrap();
    let state = claude_state(&tmp, EngineKind::Codex);
    let fake = FakeClaude::new(json!({
        "turns": [{
            "events": [
                {"type":"system","subtype":"init","session_id":"550e8400-e29b-41d4-a716-446655440000"},
                {"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"Hello from Claude."}]}},
                {"type":"result","subtype":"success","is_error":false,"result":"Hello from Claude.",
                 "session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.03,
                 "usage":{"input_tokens":10,"output_tokens":5}}
            ]
        }]
    }));
    let daemon = Daemon::start_with_env(
        &state,
        &[("MONKEY_CLAUDE", fake.bin.clone().into_os_string())],
    );
    let client = daemon.client();
    assert_eq!(client.get("/config").unwrap()["engine"]["kind"], "codex");

    // Settings picks Claude Code and the new engine answers without a restart.
    let selected = client
        .post("/config/engine/kind", &json!({ "kind": "claude-code" }))
        .unwrap();
    assert_eq!(selected["engine"]["kind"], "claude-code");
    assert_eq!(selected["engine"]["status"], "ok");
    assert_eq!(selected["engine"]["version"], "2.1.300 (Claude Code)");
    assert_eq!(selected["engine"]["capabilities"]["thinking_stream"], true);
    assert_eq!(selected["engine"]["capabilities"]["ask_person"], false);
    assert_eq!(selected["bootstrap"]["step"], "image");
    client.post("/bootstrap/image/skip", &json!({})).unwrap();

    let project_folder = tmp.path().join("project");
    repo(&project_folder);
    let project = client
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let project_id = project["id"].as_str().unwrap().to_string();
    let bot_id = project["bots"][0].as_str().unwrap().to_string();
    let thread = project["thread"].as_str().unwrap().to_string();
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");

    let answer = client
        .post(
            &format!("/projects/{project_id}/threads/{thread}/messages"),
            &json!({ "text": "hello" }),
        )
        .unwrap();
    let entries = answer["entries"].as_array().unwrap();
    let captain = entries
        .iter()
        .find(|entry| entry["role"] == "captain")
        .expect("a captain entry");
    assert_eq!(captain["parts"][0]["text"], "Hello from Claude.");
    assert_eq!(answer["cost"]["usd"], 0.03);
    assert_eq!(answer["cost"]["tokens"], 15);

    // A dispatch runs in its own worktree, commits to its branch, and settles
    // Monkey's typed result.
    fake.set(json!({
        "exit_after_turn": true,
        "turns": [{
            "touch": "notes.txt",
            "touch_content": "from claude\n",
            "events": [
                {"type":"system","subtype":"init","session_id":"11111111-1111-4111-8111-111111111111"},
                {"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"Working."}]}},
                {"type":"result","subtype":"success","is_error":false,
                 "result":"{\"summary\":\"Added notes\",\"findings\":[\"f\"],\"questions\":[\"q?\"],\"report\":null}",
                 "structured_output":{"summary":"Added notes","findings":["f"],"questions":["q?"],"report":null},
                 "session_id":"11111111-1111-4111-8111-111111111111","total_cost_usd":0.05,
                 "usage":{"input_tokens":20,"output_tokens":10}}
            ]
        }]
    }));
    let filed = client
        .post(
            "/dispatches",
            &json!({
                "bot": bot_id,
                "project": project_id,
                "instruction": "write notes.txt"
            }),
        )
        .unwrap();
    let dispatch_id = filed["id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut dispatch = filed;
    while Instant::now() < deadline {
        dispatch = client.get(&format!("/dispatches/{dispatch_id}")).unwrap();
        let state = dispatch["state"].as_str().unwrap_or_default();
        if state != "queued" && state != "running" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(dispatch["state"], "settled", "{dispatch}");
    assert_eq!(dispatch["result"]["summary"], "Added notes");
    assert_eq!(dispatch["result"]["changed"], json!(["notes.txt"]));
    assert_eq!(dispatch["result"]["findings"], json!(["f"]));
    assert_eq!(dispatch["result"]["questions"], json!(["q?"]));
    assert_eq!(dispatch["cost"], 0.05);
    assert!(
        !project_folder.join("notes.txt").exists(),
        "the project tree is untouched until apply"
    );
    let files = client
        .get(&format!("/dispatches/{dispatch_id}/files"))
        .unwrap();
    let paths: Vec<&str> = files["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|change| change["path"].as_str())
        .collect();
    assert_eq!(paths, ["notes.txt"], "{files}");
    let diff = client
        .get(&format!("/dispatches/{dispatch_id}/diff"))
        .unwrap();
    assert!(
        diff["diff"].as_str().unwrap().contains("from claude"),
        "{diff}"
    );
}

#[test]
fn a_logged_out_claude_is_a_typed_state_and_never_falls_back_to_omp() {
    let tmp = TempDir::new().unwrap();
    let state = claude_state(&tmp, EngineKind::ClaudeCode);
    let fake = FakeClaude::new(json!({ "auth": "logged_out" }));
    let omp_log = tmp.path().join("omp-called.log");
    let fake_omp = tmp.path().join("omp");
    fs::write(
        &fake_omp,
        format!(
            "#!/bin/sh\necho \"$@\" >> {}\nprintf 'omp/19.6.1\\n'\n",
            omp_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_omp, fs::Permissions::from_mode(0o700)).unwrap();
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_CLAUDE", fake.bin.clone().into_os_string()),
            ("MONKEY_OMP", fake_omp.clone().into_os_string()),
        ],
    );
    let client = daemon.client();
    let config = client.get("/config").unwrap();
    assert_eq!(config["engine"]["kind"], "claude-code");
    assert_eq!(config["engine"]["status"], "logged_out");
    assert!(
        config["engine"]["detail"]
            .as_str()
            .unwrap()
            .contains("claude auth login"),
        "{config}"
    );
    assert_eq!(config["bootstrap"]["step"], "engine");
    let project_folder = folder(tmp.path(), "project");
    let project = client
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let thread = project["thread"].as_str().unwrap();
    let refused = client
        .post(
            &format!("/projects/{project_id}/threads/{thread}/messages"),
            &json!({ "text": "hello" }),
        )
        .expect_err("a logged-out claude must not fall back to omp")
        .to_string();
    assert!(refused.contains("claude-code"), "{refused}");
    assert!(refused.contains("logged_out"), "{refused}");
    let calls = fs::read_to_string(&omp_log).unwrap_or_default();
    assert!(!calls.contains("rpc"), "{calls}");
}
