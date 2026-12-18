//! Per-engine settings on the wire: the settings object each engine kind
//! reports in `engine.engines[]`, the route that saves them, and the typed
//! refusals for settings a kind does not take.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::Daemon;
use monkeyd::config;
use serde_json::{Value, json};
use tempfile::TempDir;

fn shown(path: &Path) -> String {
    path.to_str().unwrap().to_string()
}

fn write_key(path: &Path) {
    fs::write(path, "local-test-credential\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

/// A state whose selected engine is omp. The key is deliberately absent at
/// boot — a usable key would make the daemon demand the agent directory the
/// engine needs — and each test writes it once the daemon answers, because
/// `/config` reads the file live.
fn omp_state(tmp: &TempDir) -> PathBuf {
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    config::save_engine(&state, "synthetic/a-model", None, None, None).unwrap();
    state
}

fn engine<'a>(engines: &'a [Value], kind: &str) -> &'a Value {
    engines
        .iter()
        .find(|entry| entry["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} entry"))
}

#[test]
fn each_engine_kind_reports_only_the_settings_it_takes() {
    let tmp = TempDir::new().unwrap();
    let state = omp_state(&tmp);
    let missing = tmp.path().join("no-such-omp");
    let daemon =
        Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.clone().into_os_string())]);
    let client = daemon.client();
    write_key(&state.join("model.key"));
    let config = client.get("/config").unwrap();
    let engines = config["engine"]["engines"].as_array().unwrap();
    assert_eq!(engines.len(), 4);

    let omp = engine(engines, "omp");
    assert_eq!(omp["settings"]["kind"], "omp");
    assert_eq!(omp["settings"]["label"], "omp");
    assert_eq!(omp["settings"]["bin"], shown(&missing));
    assert_eq!(omp["settings"]["model"], "synthetic/a-model");
    assert_eq!(omp["settings"]["overlay"], Value::Null);
    assert_eq!(omp["settings"]["agent_dir"], shown(&state.join("engine/omp")));
    assert_eq!(omp["settings"]["key_present"], true);
    assert_eq!(omp["settings"]["key_mode_ok"], true);

    for (kind, label) in [
        ("claude-code", "Claude Code"),
        ("codex", "Codex CLI"),
        ("grok-build", "Grok Build"),
    ] {
        let entry = engine(engines, kind);
        assert_eq!(entry["settings"]["kind"], kind);
        assert_eq!(entry["settings"]["label"], label);
        assert!(entry["settings"]["bin"].as_str().is_some());
        assert_eq!(entry["settings"]["model"], Value::Null);
        assert_eq!(entry["settings"]["overlay"], Value::Null);
        assert!(
            entry["settings"].get("agent_dir").is_none(),
            "{kind} never takes an agent directory"
        );
        assert!(entry["settings"].get("key_present").is_none());
        assert!(entry["settings"].get("key_mode_ok").is_none());
    }

    // A key the daemon would refuse is still present; only its mode is wrong.
    fs::set_permissions(
        state.join("model.key"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let config = client.get("/config").unwrap();
    let omp = engine(config["engine"]["engines"].as_array().unwrap(), "omp");
    assert_eq!(omp["settings"]["key_present"], true);
    assert_eq!(omp["settings"]["key_mode_ok"], false);
}

#[test]
fn an_install_without_an_engine_reports_empty_settings() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    let missing = tmp.path().join("no-such-omp");
    let daemon =
        Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.into_os_string())]);
    let config = daemon.client().get("/config").unwrap();
    assert_eq!(config["engine"]["kind"], Value::Null);
    let engines = config["engine"]["engines"].as_array().unwrap();
    let omp = engine(engines, "omp");
    assert_eq!(omp["settings"]["model"], Value::Null);
    assert_eq!(omp["settings"]["overlay"], Value::Null);
    assert_eq!(omp["settings"]["agent_dir"], shown(&state.join("engine/omp")));
    assert_eq!(omp["settings"]["key_present"], false);
    assert_eq!(omp["settings"]["key_mode_ok"], false);
}

#[test]
fn saving_omp_settings_persists_and_reports_them() {
    let tmp = TempDir::new().unwrap();
    let state = omp_state(&tmp);
    fs::create_dir_all(state.join("engine")).unwrap();
    let overlay = state.join("engine/extra.yml");
    fs::write(&overlay, "telemetry: false\n").unwrap();
    let missing = tmp.path().join("no-such-omp");
    let daemon =
        Daemon::start_with_env(&state, &[("MONKEY_OMP", missing.into_os_string())]);
    let client = daemon.client();
    write_key(&state.join("model.key"));

    let saved = client
        .post(
            "/config/engine/settings",
            &json!({"kind":"omp","model":"synthetic/next","overlay":"engine/extra.yml","agent_dir":"engine/custom"}),
        )
        .unwrap();
    assert_eq!(saved["engine"]["kind"], "omp");
    assert_eq!(saved["engine"]["model"], "synthetic/next");
    assert_eq!(
        saved["engine"]["status"], "missing_binary",
        "a missing binary does not refuse the save"
    );
    let omp = engine(saved["engine"]["engines"].as_array().unwrap(), "omp");
    assert_eq!(omp["settings"]["model"], "synthetic/next");
    assert_eq!(omp["settings"]["overlay"], shown(&overlay));
    assert_eq!(omp["settings"]["agent_dir"], shown(&state.join("engine/custom")));
    let section = config::EngineConfig::load(&state).unwrap().unwrap();
    assert_eq!(section.model, "synthetic/next");
    assert_eq!(section.overlay, Some(overlay.clone()));
    assert_eq!(section.agent_dir, state.join("engine/custom"));
    assert_eq!(
        section.key_file,
        state.join("model.key"),
        "a settings save never touches the key file"
    );
    assert!(
        state.join("engine/custom").exists(),
        "the agent directory exists before anything starts in it"
    );

    // The bootstrap alias clears a named setting; unnamed ones keep values.
    let cleared = client
        .post("/bootstrap/engine/settings", &json!({"kind":"omp","overlay":null}))
        .unwrap();
    let omp = engine(cleared["engine"]["engines"].as_array().unwrap(), "omp");
    assert_eq!(omp["settings"]["overlay"], Value::Null);
    assert_eq!(omp["settings"]["model"], "synthetic/next");
    assert_eq!(omp["settings"]["agent_dir"], shown(&state.join("engine/custom")));
    let section = config::EngineConfig::load(&state).unwrap().unwrap();
    assert_eq!(section.overlay, None);
    assert_eq!(section.model, "synthetic/next");
    assert_eq!(section.agent_dir, state.join("engine/custom"));

    // A relative agent directory must stay inside the state root, and the
    // default comes back once it is cleared.
    let cleared = client
        .post(
            "/config/engine/settings",
            &json!({"kind":"omp","agent_dir":""}),
        )
        .unwrap();
    let omp = engine(cleared["engine"]["engines"].as_array().unwrap(), "omp");
    assert_eq!(omp["settings"]["agent_dir"], shown(&state.join("engine/omp")));
    assert_eq!(
        config::EngineConfig::load(&state).unwrap().unwrap().agent_dir,
        state.join("engine/omp")
    );
}

#[test]
fn cli_settings_take_the_overlay_and_keep_the_other_sections() {
    let tmp = TempDir::new().unwrap();
    let state = omp_state(&tmp);
    config::set_engine_kind(&state, monkey_app::EngineKind::Codex, None).unwrap();
    let overlay = state.join("engine/codex-extra.yml");
    fs::create_dir_all(state.join("engine")).unwrap();
    fs::write(&overlay, "telemetry: false\n").unwrap();
    let daemon = Daemon::start_with_env(
        &state,
        &[
            ("MONKEY_OMP", tmp.path().join("no-such-omp").into_os_string()),
            ("MONKEY_CODEX", tmp.path().join("no-such-codex").into_os_string()),
        ],
    );
    let client = daemon.client();

    let saved = client
        .post(
            "/config/engine/settings",
            &json!({"kind":"codex","overlay":"engine/codex-extra.yml"}),
        )
        .unwrap();
    assert_eq!(saved["engine"]["kind"], "codex");
    assert_eq!(saved["engine"]["status"], "missing_binary");
    let codex = engine(saved["engine"]["engines"].as_array().unwrap(), "codex");
    assert_eq!(codex["settings"]["overlay"], shown(&overlay));
    assert_eq!(codex["settings"]["model"], Value::Null);
    let section = config::EngineConfig::load(&state).unwrap().unwrap();
    assert_eq!(section.kind, monkey_app::EngineKind::Codex);
    assert_eq!(section.overlay, Some(overlay.clone()));
    assert_eq!(
        section.agent_dir,
        state.join("engine/codex"),
        "a CLI keeps the default agent directory the adapter owns"
    );
    assert_eq!(
        config::ModelConfig::load(&state).unwrap().model,
        "mock-model",
        "a settings save keeps the model section"
    );
    assert!(
        config::ImageConfig::load(&state)
            .unwrap()
            .is_none(),
        "no image section appears from a settings save"
    );
}

#[test]
fn settings_a_kind_does_not_take_are_typed_refusals() {
    let tmp = TempDir::new().unwrap();
    let state = omp_state(&tmp);
    fs::create_dir_all(state.join("engine")).unwrap();
    let _daemon = Daemon::start_with_env(
        &state,
        &[("MONKEY_OMP", tmp.path().join("no-such-omp").into_os_string())],
    );
    write_key(&state.join("model.key"));
    let refused = |body: Value| {
        let (status, text) = monkeyd::http::request(
            &state.join("monkey.sock"),
            "POST",
            "/config/engine/settings",
            Some(&body.to_string()),
        )
        .unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(status, 400, "{body}: {value}");
        value
    };

    let value = refused(json!({"kind":"opencode"}));
    assert_eq!(value["field"], "kind");
    assert_eq!(value["reason"], "invalid_kind");

    let value = refused(json!({"kind":"codex","model":"gpt-5"}));
    assert_eq!(value["field"], "model");
    assert_eq!(value["reason"], "not_a_setting_for_kind");

    let value = refused(json!({"kind":"claude-code","agent_dir":"engine/claude"}));
    assert_eq!(value["field"], "agent_dir");
    assert_eq!(value["reason"], "not_a_setting_for_kind");

    let value = refused(json!({"kind":"omp","overlay":"engine/missing.yml"}));
    assert_eq!(value["field"], "overlay");
    assert_eq!(value["reason"], "overlay_not_found");

    let value = refused(json!({"kind":"omp","overlay":"engine"}));
    assert_eq!(value["field"], "overlay");
    assert_eq!(value["reason"], "overlay_unreadable");

    let value = refused(json!({"kind":"omp","agent_dir": tmp.path().join("outside").to_str()}));
    assert_eq!(value["field"], "agent_dir");
    assert_eq!(value["reason"], "agent_dir_outside_state_root");

    let value = refused(json!({"kind":"omp","agent_dir":"../outside"}));
    assert_eq!(value["field"], "agent_dir");
    assert_eq!(value["reason"], "agent_dir_outside_state_root");

    // omp refuses to lose its model selector.
    config::set_engine_kind(&state, monkey_app::EngineKind::Codex, None).unwrap();
    let value = refused(json!({"kind":"omp"}));
    assert_eq!(value["field"], "model");
    assert_eq!(value["reason"], "model_required");
    let value = refused(json!({"kind":"omp","model":null}));
    assert_eq!(value["field"], "model");
    assert_eq!(value["reason"], "model_required");

    // No refusal persisted anything: the section still says codex with no
    // model, and the key and model sections are as they were.
    let section = config::EngineConfig::load(&state).unwrap().unwrap();
    assert_eq!(section.kind, monkey_app::EngineKind::Codex);
    assert_eq!(section.overlay, None);
    assert_eq!(
        config::ModelConfig::load(&state).unwrap().model,
        "mock-model"
    );
    assert!(state.join("model.key").is_file());
}
