//! The Grok Build engine through the daemon: Settings selection, live probe
//! state, a real turn mapped into the transcript, and a dispatch that settles a
//! Monkey typed result on its branch. All against a fake CLI script.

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

const SCRIPT: &str = include_str!("../../monkey-grok/tests/fixtures/fake_grok.py");
const GROK_SESSION: &str = "abc123";

struct FakeGrok {
    _dir: TempDir,
    bin: PathBuf,
}

impl FakeGrok {
    fn new(mut behavior: Value) -> FakeGrok {
        let dir = TempDir::new().unwrap();
        let bin = dir.path().join("fake-grok");
        let behavior_path = dir.path().join("behavior.json");
        let record = dir.path().join("record.jsonl");
        fs::write(&bin, SCRIPT).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        behavior["record"] = json!(record.to_string_lossy());
        if behavior.get("version").is_none() {
            behavior["version"] = json!("grok 1.0.45 (abc1234)");
        }
        fs::write(&behavior_path, behavior.to_string()).unwrap();
        FakeGrok { _dir: dir, bin }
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

fn grok_state(tmp: &TempDir, initial: EngineKind) -> PathBuf {
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    config::save_engine(&state, "synthetic/a-model", None, None, None).unwrap();
    config::set_engine_kind(&state, initial, None).unwrap();
    state
}

#[test]
fn grok_runs_a_turn_and_a_dispatch_through_the_daemon() {
    let tmp = TempDir::new().unwrap();
    let state = grok_state(&tmp, EngineKind::Omp);
    let fake = FakeGrok::new(json!({
        "runs": [
            {
                "events": [
                    {"type":"thought","data":"Answering."},
                    {"type":"text","data":"Hello from Grok."},
                    {"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}},
                    {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"num_turns":1,"total_cost_usd":0.0123}
                ]
            },
            {
                "touch": "notes.txt",
                "touch_content": "from grok\n",
                "events": [
                    {"type":"text","data":"Working."},
                    {"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5}},
                    {"type":"text","data":"{\"summary\":\"Added notes\",\"findings\":[\"f\"],\"questions\":[\"q?\"],\"report\":null}"},
                    {"type":"usage","messageId":"resp_2","stopReason":"end_turn","usage":{"input_tokens":20,"output_tokens":10}},
                    {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_2","usage":{"input_tokens":30,"output_tokens":15,"total_tokens":45},"num_turns":2,"total_cost_usd":0.05}
                ]
            }
        ]
    }));
    let daemon = Daemon::start_with_env(
        &state,
        &[("MONKEY_GROK", fake.bin.clone().into_os_string())],
    );
    let client = daemon.client();
    assert_eq!(client.get("/config").unwrap()["engine"]["kind"], "omp");

    let selected = client
        .post("/config/engine/kind", &json!({ "kind": "grok-build" }))
        .unwrap();
    assert_eq!(selected["engine"]["kind"], "grok-build");
    assert_eq!(selected["engine"]["status"], "ok");
    assert_eq!(selected["engine"]["version"], "grok 1.0.45 (abc1234)");
    assert_eq!(selected["engine"]["capabilities"]["persistent_session"], false);
    assert_eq!(selected["engine"]["capabilities"]["mid_turn_steering"], false);
    assert_eq!(selected["engine"]["capabilities"]["resume_by_id"], true);
    assert_eq!(selected["engine"]["capabilities"]["thinking_stream"], true);
    assert_eq!(selected["engine"]["capabilities"]["tool_events"], true);
    assert_eq!(selected["engine"]["capabilities"]["ask_person"], false);
    assert_eq!(selected["engine"]["capabilities"]["host_tools"], false);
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
    assert_eq!(captain["parts"][0]["text"], "Hello from Grok.");
    assert_eq!(answer["cost"]["usd"], 0.0123);
    assert_eq!(answer["cost"]["tokens"], 15);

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
        diff["diff"].as_str().unwrap().contains("from grok"),
        "{diff}"
    );
}

#[test]
fn a_missing_grok_binary_is_a_typed_state_and_never_falls_back_to_omp() {
    let tmp = TempDir::new().unwrap();
    let state = grok_state(&tmp, EngineKind::GrokBuild);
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
    let missing_grok = tmp.path().join("no-such-grok");
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_GROK", missing_grok.into_os_string()),
            ("MONKEY_OMP", fake_omp.into_os_string()),
        ],
    );
    let client = daemon.client();
    let config = client.get("/config").unwrap();
    assert_eq!(config["engine"]["kind"], "grok-build");
    assert_eq!(config["engine"]["status"], "missing_binary");
    assert_eq!(config["engine"]["label"], "Grok Build");
    let engines = config["engine"]["engines"].as_array().unwrap();
    assert_eq!(engines.len(), 4);
    let grok = engines
        .iter()
        .find(|entry| entry["kind"] == "grok-build")
        .unwrap();
    assert_eq!(grok["status"], "missing_binary");
    assert!(grok["install_hint"].as_str().unwrap().contains("grok"));
    assert!(
        grok["sign_in_hint"]
            .as_str()
            .unwrap()
            .contains("grok login")
    );
    assert_eq!(config["bootstrap"]["step"], "engine");

    let selected = client
        .post("/config/engine/kind", &json!({ "kind": "grok-build" }))
        .unwrap();
    assert_eq!(selected["engine"]["kind"], "grok-build");
    assert_eq!(
        selected["engine"]["status"], "missing_binary",
        "choosing grok no longer reports not_supported: {selected}"
    );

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
        .expect_err("a missing grok must not fall back to omp")
        .to_string();
    assert!(refused.contains("grok-build"), "{refused}");
    assert!(refused.contains("missing_binary"), "{refused}");
    let calls = fs::read_to_string(&omp_log).unwrap_or_default();
    assert!(!calls.contains("rpc"), "{calls}");
}

#[test]
fn a_signed_out_grok_fails_with_the_clis_own_error_and_never_uses_omp() {
    let tmp = TempDir::new().unwrap();
    let state = grok_state(&tmp, EngineKind::GrokBuild);
    let fake = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"error","message":"No cached credentials found. Run `grok login` first."}
            ]
        }]
    }));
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
            ("MONKEY_GROK", fake.bin.clone().into_os_string()),
            ("MONKEY_OMP", fake_omp.into_os_string()),
        ],
    );
    let client = daemon.client();
    let config = client.get("/config").unwrap();
    assert_eq!(config["engine"]["kind"], "grok-build");
    assert_eq!(config["engine"]["status"], "ok");
    assert!(
        config["engine"]["detail"]
            .as_str()
            .unwrap()
            .contains("grok login"),
        "the probe says sign-in is checked by the CLI: {config}"
    );
    let project_folder = folder(tmp.path(), "project");
    let project = client
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let thread = project["thread"].as_str().unwrap();
    let answer = client
        .post(
            &format!("/projects/{project_id}/threads/{thread}/messages"),
            &json!({ "text": "hello" }),
        )
        .unwrap();
    let entries = answer["entries"].as_array().unwrap();
    let interrupted = entries
        .iter()
        .find(|entry| entry["role"] == "system")
        .expect("an interrupted system entry");
    assert!(
        interrupted["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("grok login"),
        "{interrupted}"
    );
    let calls = fs::read_to_string(&omp_log).unwrap_or_default();
    assert!(!calls.contains("rpc"), "{calls}");
}
