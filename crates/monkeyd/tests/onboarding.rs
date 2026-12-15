mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::{Daemon, folder};
use serde_json::json;
use tempfile::TempDir;

fn fake_omp(tmp: &TempDir) -> std::path::PathBuf {
    let path = tmp.path().join("omp");
    fs::write(&path, "#!/bin/sh\nprintf 'omp/19.6.1\\n'\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

fn write_key(path: &std::path::Path, value: &str) -> std::path::PathBuf {
    fs::write(path, format!("{value}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    path.to_path_buf()
}

fn shown(path: &std::path::Path) -> String {
    path.to_str().unwrap().to_string()
}

#[test]
fn first_run_and_rerun_preserve_existing_state() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let key_file = tmp.path().join("provider.key");
    fs::write(&key_file, "local-test-credential\n").unwrap();
    fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600)).unwrap();
    let project_folder = folder(tmp.path(), "project");
    let omp = fake_omp(&tmp);
    let daemon = Daemon::start_with_omp(&state, Some(&omp));
    let client = daemon.client();
    assert_eq!(client.get("/bootstrap").unwrap()["step"], "engine");
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test-model","key_file":key_file,"context_window":32768,"max_output_tokens":4096});
    let saved = client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(saved["bootstrap"]["step"], "image");
    assert_eq!(saved["engine"]["context_window"], 32768);
    assert_eq!(saved["engine"]["max_output_tokens"], 4096);
    let engine = monkeyd::config::EngineConfig::load(&state)
        .unwrap()
        .unwrap();
    let projection = fs::read_to_string(engine.agent_dir.join("models.yml")).unwrap();
    assert!(projection.contains("contextWindow: 32768"));
    assert!(projection.contains("maxTokens: 4096"));
    assert!(!saved.to_string().contains("local-test-credential"));
    assert_eq!(
        client.post("/bootstrap/image/skip", &json!({})).unwrap()["bootstrap"]["step"],
        "project"
    );
    let project = client
        .post("/bootstrap/project", &json!({"folder":project_folder}))
        .unwrap();
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");
    let bots = client.get("/bots").unwrap();
    let rerun = client.post("/bootstrap/restart", &json!({})).unwrap();
    assert_eq!(rerun["step"], "engine");
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");
    client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(client.get("/bots").unwrap(), bots);
    assert_eq!(
        client
            .post("/bootstrap/project", &json!({"folder":project_folder}))
            .unwrap(),
        project
    );
    daemon.stop();
    let restarted = Daemon::start_with_omp(&state, Some(&omp));
    assert_eq!(
        restarted.client().get("/bootstrap").unwrap()["state"],
        "configured"
    );
    assert_eq!(restarted.client().get("/bots").unwrap(), bots);
}

#[test]
fn the_image_key_is_its_own_file_and_never_the_engine_key() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let omp = fake_omp(&tmp);
    let daemon = Daemon::start_with_omp(&state, Some(&omp));
    let client = daemon.client();
    let image_key = state.join("image.key");

    // The engine key saved at the state default: the image key is a file of its
    // own and stays unset.
    let default_key = write_key(&state.join("model.key"), "local-test-credential");
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test-model","key_file":default_key,
        "context_window":32768,"max_output_tokens":4096});
    let saved = client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(saved["engine"]["key"]["path"], shown(&default_key));
    assert_eq!(saved["engine"]["key"]["usable"], true);
    assert_eq!(
        saved["image"]["key"]["path"],
        shown(&image_key),
        "the image key has its own default, not the engine's"
    );
    assert_eq!(
        saved["image"]["key"]["set"], false,
        "an engine key is not an image key"
    );
    assert_eq!(saved["image"]["key"]["usable"], false);
    assert_eq!(saved["image"]["key"]["reason"], "missing");
    assert_eq!(
        saved["image"]["set"], false,
        "no image endpoint is saved yet"
    );
    let reported = client.get("/config").unwrap();
    assert_eq!(reported["image"]["key"]["path"], shown(&image_key));
    assert_eq!(reported["image"]["key"]["set"], false);
    assert_eq!(reported["image"]["set"], false);

    // The engine key saved to a file of its own: that path never becomes the
    // image key path either.
    let custom_key = write_key(
        &tmp.path().join("custom-engine.key"),
        "local-test-credential",
    );
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test-model","key_file":custom_key,
        "context_window":32768,"max_output_tokens":4096});
    let saved = client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(saved["engine"]["key"]["path"], shown(&custom_key));
    assert_eq!(
        saved["image"]["key"]["path"],
        shown(&image_key),
        "a custom engine key path stays out of the image section"
    );
    assert_eq!(saved["image"]["key"]["set"], false);
    assert_eq!(saved["image"]["set"], false);

    // Only an explicitly saved image key is the image key.
    assert!(!image_key.exists(), "nothing wrote the image key");
    let own_key = write_key(
        &tmp.path().join("pictures.key"),
        "local-test-image-credential",
    );
    let body =
        json!({"base_url":"http://127.0.0.1:2/v1","model":"an-image-model","key_file":own_key});
    let saved = client.post("/bootstrap/image", &body).unwrap();
    assert_eq!(saved["image"]["key"]["path"], shown(&own_key));
    assert_eq!(saved["image"]["key"]["set"], true);
    assert_eq!(saved["image"]["key"]["usable"], true);
    assert_eq!(saved["image"]["set"], true);
    daemon.stop();
}

#[test]
fn existing_engine_and_operator_models_survive_a_managed_rerun() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let agent = state.join("operator-omp");
    fs::create_dir_all(&agent).unwrap();
    let original = "providers:\n  operator:\n    apiKey: OPERATOR_API_KEY\n";
    fs::write(agent.join("models.yml"), original).unwrap();
    monkeyd::config::save_key(&state, "local-test-credential").unwrap();
    monkeyd::config::save_engine(&state, "operator/test", None, None, Some("operator-omp"))
        .unwrap();
    let omp = fake_omp(&tmp);
    let daemon = Daemon::start_with_omp(&state, Some(&omp));
    let client = daemon.client();
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");
    let key = state.join("model.key");
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"replacement","key_file":key,"context_window":32768,"max_output_tokens":4096});
    client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");
    assert_eq!(
        fs::read_to_string(agent.join("models.yml")).unwrap(),
        original
    );
    assert!(state.join("operator-omp/sessions").exists());
    daemon.stop();
    assert_eq!(
        Daemon::start_with_omp(&state, Some(&omp))
            .client()
            .get("/bootstrap")
            .unwrap()["state"],
        "configured"
    );
}

#[test]
fn an_existing_engine_with_a_missing_key_still_opens_setup() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    monkeyd::config::save_engine(&state, "operator/test", None, None, None).unwrap();
    let daemon = Daemon::start(&state);
    assert_eq!(daemon.client().get("/bootstrap").unwrap()["step"], "engine");
}

#[test]
fn changing_engine_does_not_interrupt_an_active_turn() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let mock = common::MockModel::start_held("finished");
    monkeyd::config::save_config(&state, &mock.base_url, "test", None).unwrap();
    monkeyd::config::save_key(&state, "local-test-credential").unwrap();
    let daemon = Daemon::start(&state);
    let folder = folder(tmp.path(), "busy");
    let project = daemon
        .client()
        .post("/projects", &json!({"folder":folder}))
        .unwrap();
    let route = format!(
        "/projects/{}/threads/{}/messages",
        project["id"].as_str().unwrap(),
        project["thread"].as_str().unwrap()
    );
    let client = daemon.client();
    let turn = std::thread::spawn(move || client.post(&route, &json!({"text":"hello"})));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while mock.requests().is_empty() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":state.join("model.key"),"context_window":32768,"max_output_tokens":4096});
    let error = daemon
        .client()
        .post("/bootstrap/engine", &body)
        .unwrap_err();
    assert!(error.to_string().contains("409"), "{error}");
    mock.release();
    assert!(turn.join().unwrap().is_ok());
}

#[test]
fn validation_rejects_secret_fields_userinfo_and_insecure_files() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let key = tmp.path().join("key");
    fs::write(&key, "local-test-credential").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let insecure = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":key});
    assert!(client.post("/bootstrap/engine", &insecure).is_err());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let userinfo = json!({"base_url":"http://secret@127.0.0.1:1/v1","model":"test","key_file":key});
    assert!(client.post("/bootstrap/engine", &userinfo).is_err());
    let secret_field = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":key,"key":"local-test-credential"});
    let error = client.post("/bootstrap/engine", &secret_field).unwrap_err();
    assert!(!error.to_string().contains("local-test-credential"));
    assert!(
        !client
            .get("/config")
            .unwrap()
            .to_string()
            .contains("local-test-credential")
    );
    assert_eq!(client.get("/bootstrap").unwrap()["step"], "engine");
    let missing = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":key});
    assert!(client.post("/bootstrap/engine", &missing).is_err());
    let too_large = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":key,"context_window":1024,"max_output_tokens":4096});
    assert!(client.post("/bootstrap/engine", &too_large).is_err());
    let zero = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":key,"context_window":0,"max_output_tokens":1});
    assert!(client.post("/bootstrap/engine", &zero).is_err());
}

#[test]
fn legacy_prefill_reads_only_an_unambiguous_literal_and_restart_is_read_only() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let agent = state.join("operator-omp");
    fs::create_dir_all(&agent).unwrap();
    let models = agent.join("models.yml");
    let literal = "providers:\n  operator:\n    baseUrl: https://example.test/v1\n    apiKey: OPERATOR_API_KEY\n    models:\n      - id: test\n        contextWindow: 32768\n        maxTokens: 4096\n  other:\n    baseUrl: https://other.test/v1\n    apiKey: OTHER_API_KEY\n";
    fs::write(&models, literal).unwrap();
    monkeyd::config::save_key(&state, "local-test-credential").unwrap();
    monkeyd::config::save_engine(&state, "operator/test", None, None, Some("operator-omp"))
        .unwrap();
    let original_config = fs::read(state.join("config.toml")).unwrap();
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let config = client.get("/config").unwrap();
    assert_eq!(config["engine"]["base_url"], "https://example.test/v1");
    assert_eq!(config["engine"]["base_url_status"], "set");
    assert_eq!(config["engine"]["context_window"], 32768);
    assert_eq!(config["engine"]["max_output_tokens"], 4096);
    assert_eq!(config["engine"]["limits_status"], "set");
    let rerun = client.post("/bootstrap/restart", &json!({})).unwrap();
    assert_eq!(
        rerun["config"]["engine"]["base_url"],
        "https://example.test/v1"
    );
    assert_eq!(
        fs::read(state.join("config.toml")).unwrap(),
        original_config
    );
    assert_eq!(fs::read_to_string(&models).unwrap(), literal);
    assert!(!rerun.to_string().contains("local-test-credential"));

    for uncertain in [
        "providers:\n  operator:\n    apiKey: OPERATOR_API_KEY\n",
        "providers:\n  operator:\n    baseUrl: https://one.test/v1\n    baseUrl: https://two.test/v1\n    apiKey: OPERATOR_API_KEY\n",
        "providers:\n  operator:\n    baseUrl: https://${HOST}/v1\n    apiKey: OPERATOR_API_KEY\n",
        "providers:\n  operator:\n    baseUrl: https://secret@example.test/v1\n    apiKey: OPERATOR_API_KEY\n",
    ] {
        fs::write(&models, uncertain).unwrap();
        let config = client.get("/config").unwrap();
        assert_eq!(config["engine"]["base_url"], serde_json::Value::Null);
        assert_eq!(config["engine"]["base_url_status"], "needs_reentry");
        assert_eq!(config["engine"]["limits_status"], "needs_input");
        assert!(!config.to_string().contains("secret"));
        assert_eq!(
            fs::read(state.join("config.toml")).unwrap(),
            original_config
        );
        assert_eq!(fs::read_to_string(&models).unwrap(), uncertain);
    }
    fs::write(&models, "providers:\n  operator:\n    baseUrl: https://example.test/v1\n    apiKey: OPERATOR_API_KEY\n    models:\n      - id: test\n        contextWindow: 8192\n").unwrap();
    let config = client.get("/config").unwrap();
    assert_eq!(config["engine"]["context_window"], 8192);
    assert_eq!(
        config["engine"]["max_output_tokens"],
        serde_json::Value::Null
    );
    assert_eq!(config["engine"]["limits_status"], "needs_input");
}

#[test]
fn incompatible_engine_saves_offline_but_keeps_the_existing_binding() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let mock = common::MockModel::start("old binding still works");
    monkeyd::config::save_config(&state, &mock.base_url, "test", None).unwrap();
    monkeyd::config::save_key(&state, "local-test-credential").unwrap();
    let omp = fake_omp(&tmp);
    fs::write(&omp, "#!/bin/sh\nprintf 'omp/99.0.0\\n'\n").unwrap();
    let daemon = Daemon::start_with_omp(&state, Some(&omp));
    assert_eq!(
        daemon.client().get("/config").unwrap()["engine"]["omp"]["status"],
        "unchecked"
    );
    let project = daemon
        .client()
        .post(
            "/projects",
            &json!({"folder":folder(tmp.path(), "project")}),
        )
        .unwrap();
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":state.join("model.key"),
        "context_window":32768,"max_output_tokens":4096});
    let saved = daemon.client().post("/bootstrap/engine", &body).unwrap();
    assert_eq!(saved["engine"]["omp"]["status"], "incompatible");
    assert_eq!(saved["bootstrap"]["step"], "engine");
    assert_eq!(saved["engine"]["base_url"], "http://127.0.0.1:1/v1");
    let route = format!(
        "/projects/{}/threads/{}/messages",
        project["id"].as_str().unwrap(),
        project["thread"].as_str().unwrap()
    );
    let answer = daemon
        .client()
        .post(&route, &json!({"text":"hello"}))
        .unwrap();
    assert_eq!(
        answer["entries"][1]["parts"][0]["text"],
        "old binding still works"
    );
    daemon.stop();
    let daemon = Daemon::start_with_omp(&state, Some(&omp));
    assert_eq!(
        daemon.client().get("/config").unwrap()["engine"]["omp"]["status"],
        "incompatible"
    );
    fs::write(&omp, "#!/bin/sh\nprintf 'omp/19.6.1\\n'\n").unwrap();
    let configured = daemon.client().post("/bootstrap/engine", &body).unwrap();
    assert_eq!(configured["engine"]["omp"]["status"], "ok");
}
