mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::{Daemon, folder};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn first_run_and_rerun_preserve_existing_state() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let key_file = tmp.path().join("provider.key");
    fs::write(&key_file, "local-test-credential\n").unwrap();
    fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600)).unwrap();
    let project_folder = folder(tmp.path(), "project");
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    assert_eq!(client.get("/bootstrap").unwrap()["step"], "engine");
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test-model","key_file":key_file});
    let saved = client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(saved["bootstrap"]["step"], "image");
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
    let restarted = Daemon::start(&state);
    assert_eq!(
        restarted.client().get("/bootstrap").unwrap()["state"],
        "configured"
    );
    assert_eq!(restarted.client().get("/bots").unwrap(), bots);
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
    let daemon = Daemon::start(&state);
    let client = daemon.client();
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");
    let key = state.join("model.key");
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"replacement","key_file":key});
    client.post("/bootstrap/engine", &body).unwrap();
    assert_eq!(client.get("/bootstrap").unwrap()["state"], "configured");
    assert_eq!(
        fs::read_to_string(agent.join("models.yml")).unwrap(),
        original
    );
    assert!(state.join("operator-omp/sessions").exists());
    daemon.stop();
    assert_eq!(
        Daemon::start(&state).client().get("/bootstrap").unwrap()["state"],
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
    let body = json!({"base_url":"http://127.0.0.1:1/v1","model":"test","key_file":state.join("model.key")});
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
}
