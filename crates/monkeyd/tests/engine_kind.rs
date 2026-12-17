//! Engine kinds on the daemon: config selection, typed availability states, and
//! no silent fallback to omp when the selected CLI is missing or logged out.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::{Daemon, folder};
use monkey_app::EngineKind;
use monkeyd::config;
use serde_json::json;
use tempfile::TempDir;

fn executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn cli_state(tmp: &TempDir, kind: EngineKind) -> std::path::PathBuf {
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    config::save_engine(&state, "synthetic/a-model", None, None, None).unwrap();
    config::set_engine_kind(&state, kind, None).unwrap();
    state
}

#[test]
fn a_missing_cli_boots_with_typed_state_and_never_falls_back_to_omp() {
    let tmp = TempDir::new().unwrap();
    let state = cli_state(&tmp, EngineKind::ClaudeCode);
    let omp_log = tmp.path().join("omp-called.log");
    let fake_omp = tmp.path().join("omp");
    executable(
        &fake_omp,
        &format!(
            "#!/bin/sh\necho \"$@\" >> {}\nprintf 'omp/19.6.1\\n'\n",
            omp_log.display()
        ),
    );
    let missing_claude = tmp.path().join("no-such-claude");
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_CLAUDE", missing_claude.into_os_string()),
            ("MONKEY_OMP", fake_omp.into_os_string()),
        ],
    );
    let client = daemon.client();
    let config = client.get("/config").unwrap();
    assert_eq!(config["engine"]["kind"], "claude-code");
    assert_eq!(config["engine"]["status"], "missing_binary");
    assert_eq!(config["engine"]["label"], "Claude Code");
    assert_eq!(config["engine"]["capabilities"]["ask_person"], false);
    assert_eq!(config["engine"]["capabilities"]["tool_events"], true);
    assert_eq!(config["engine"]["capabilities"]["host_tools"], false);
    let engines = config["engine"]["engines"].as_array().unwrap();
    assert_eq!(engines.len(), 4);
    let claude = engines
        .iter()
        .find(|entry| entry["kind"] == "claude-code")
        .unwrap();
    assert_eq!(claude["status"], "missing_binary");
    assert!(claude["install_hint"].as_str().unwrap().contains("claude"));
    assert!(
        claude["sign_in_hint"]
            .as_str()
            .unwrap()
            .contains("claude auth login")
    );
    let omp = engines.iter().find(|entry| entry["kind"] == "omp").unwrap();
    assert_eq!(
        omp["status"], "ok",
        "the other engines are still probed: {omp}"
    );
    assert_eq!(config["bootstrap"]["state"], "unconfigured");
    assert_eq!(config["bootstrap"]["step"], "engine");

    let project_folder = folder(tmp.path(), "project");
    let project = client
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap_or_else(|error| panic!("creating a project needs no engine: {error}"));
    assert_eq!(project["name"], "project");
    let project_id = project["id"].as_str().unwrap();
    let thread = project["thread"].as_str().unwrap();
    let refused = client.post(
        &format!("/projects/{project_id}/threads/{thread}/messages"),
        &json!({ "text": "hello" }),
    );
    let message = refused
        .expect_err("a turn on a missing CLI must not fall back to omp")
        .to_string();
    assert!(message.contains("claude-code"), "{message}");
    assert!(message.contains("missing_binary"), "{message}");
    let omp_calls = fs::read_to_string(&omp_log).unwrap_or_default();
    assert!(
        !omp_calls.contains("rpc"),
        "omp must never serve a turn behind a missing claude choice: {omp_calls}"
    );
}

#[test]
fn selecting_an_engine_kind_is_saved_and_reports_typed_states() {
    let tmp = TempDir::new().unwrap();
    let state = cli_state(&tmp, EngineKind::Omp);
    let fake_codex = tmp.path().join("codex");
    executable(
        &fake_codex,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf 'codex-cli 0.172.0\\n'; else printf 'Logged in using ChatGPT\\n'; fi\n",
    );
    let missing_claude = tmp.path().join("no-such-claude");
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_CODEX", fake_codex.into_os_string()),
            ("MONKEY_CLAUDE", missing_claude.into_os_string()),
        ],
    );
    let client = daemon.client();
    let saved = client
        .post("/config/engine/kind", &json!({ "kind": "codex" }))
        .unwrap();
    assert_eq!(saved["engine"]["kind"], "codex");
    assert_eq!(saved["engine"]["status"], "ok");
    assert_eq!(saved["engine"]["version"], "codex-cli 0.172.0");
    assert_eq!(saved["bootstrap"]["step"], "image");
    assert_eq!(
        config::EngineConfig::load(&state).unwrap().unwrap().kind,
        EngineKind::Codex
    );
    assert_eq!(
        config::ModelConfig::load(&state).unwrap().model,
        "mock-model",
        "selecting an engine keeps the model section"
    );

    let (status, body) = monkeyd::http::request(
        &state.join("monkey.sock"),
        "POST",
        "/config/engine/kind",
        Some(&json!({ "kind": "opencode" }).to_string()),
    )
    .unwrap();
    assert_eq!(status, 400);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["field"], "kind");
    assert_eq!(value["reason"], "invalid_kind");
    let error = client
        .post("/config/engine/kind", &json!({ "kind": "opencode" }))
        .unwrap_err()
        .to_string();
    assert!(error.contains("refused"), "{error}");

    let claude = client
        .post("/bootstrap/engine/kind", &json!({ "kind": "claude-code" }))
        .unwrap();
    assert_eq!(claude["engine"]["kind"], "claude-code");
    assert_eq!(claude["engine"]["status"], "missing_binary");
    assert_eq!(
        config::EngineConfig::load(&state).unwrap().unwrap().kind,
        EngineKind::ClaudeCode
    );
}
