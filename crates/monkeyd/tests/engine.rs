//! The daemon's engine side without a live model: the `[engine]` section, the
//! boot reconciliation that closes a turn a killed daemon left open, and the ask
//! listing a person answers from the command line.

mod common;

use std::process::Command;

use common::{BIN, Daemon, MockModel, folder};
use monkey_domain::{Entry, Id, Role, Timestamp};
use monkey_fs::FsStore;
use monkeyd::config;
use serde_json::json;
use tempfile::TempDir;

const KEY: &str = "[redacted]";

fn state_ready(tmp: &TempDir, mock: &MockModel) -> std::path::PathBuf {
    let state = tmp.path().join("state");
    config::save_config(&state, &mock.base_url, "mock-model", None).unwrap();
    config::save_key(&state, KEY).unwrap();
    state
}

#[test]
fn a_turn_the_daemon_lost_is_closed_at_the_next_boot() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let state = state_ready(&tmp, &mock);
    let project_folder = folder(tmp.path(), "killed");

    let (project, thread) = {
        let daemon = Daemon::start(&state);
        let project = daemon
            .client()
            .post("/projects", &json!({ "folder": project_folder }))
            .unwrap();
        (
            project["id"].as_str().unwrap().to_string(),
            project["thread"].as_str().unwrap().to_string(),
        )
    };

    // The daemon is gone mid-turn: the person's message is on disk and no answer
    // followed it.
    {
        let store = FsStore::open(&state).unwrap();
        let message = Entry::new(
            Id::parse("m1").unwrap(),
            Timestamp::from_millis(1_700_000_000_000),
            Role::Person,
            "are you still there?",
        )
        .unwrap();
        monkey_app::ProjectStore::append_entry(
            &store,
            &Id::parse(project.clone()).unwrap(),
            &Id::parse(thread.clone()).unwrap(),
            &message,
        )
        .unwrap();
    }

    let daemon = Daemon::start(&state);
    let transcript = daemon
        .client()
        .get(&format!("/projects/{project}/threads/{thread}"))
        .unwrap();
    let entries = transcript["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(entries[0]["parts"][0]["text"], "are you still there?");
    assert_eq!(entries[1]["role"], "system");
    let notice = entries[1]["parts"][0]["text"].as_str().unwrap();
    assert!(notice.contains("this turn was interrupted"), "{notice}");
    assert!(notice.contains("the daemon stopped"), "{notice}");
    assert!(
        transcript["session"].as_str().unwrap().len() == 36,
        "the thread carries its session: {transcript}"
    );

    // A second restart does not close it twice.
    daemon.stop();
    let again = Daemon::start(&state);
    let transcript = again
        .client()
        .get(&format!("/projects/{project}/threads/{thread}"))
        .unwrap();
    assert_eq!(transcript["entries"].as_array().unwrap().len(), 2);
}

#[test]
fn the_engine_section_is_written_next_to_the_model_and_can_be_removed() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();

    let set = Command::new(BIN)
        .args([
            "--state",
            state.to_str().unwrap(),
            "config",
            "engine",
            "set",
            "--model",
            "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
            "--agent-dir",
            "engine/omp",
        ])
        .output()
        .unwrap();
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));

    let written = config::EngineConfig::load(&state)
        .unwrap()
        .expect("the section is there");
    assert_eq!(written.model, "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017");
    assert_eq!(written.agent_dir, state.join("engine/omp"));
    assert_eq!(written.key_file, state.join("model.key"), "the model's key");
    let model = config::ModelConfig::load(&state).unwrap();
    assert_eq!(model.model, "mock-model", "the model section is kept");

    let show = Command::new(BIN)
        .args(["--state", state.to_str().unwrap(), "config", "engine", "show"])
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&show.stdout);
    assert!(shown.contains("synthetic/"), "{shown}");

    let off = Command::new(BIN)
        .args(["--state", state.to_str().unwrap(), "config", "engine", "off"])
        .output()
        .unwrap();
    assert!(off.status.success(), "{}", String::from_utf8_lossy(&off.stderr));
    assert!(config::EngineConfig::load(&state).unwrap().is_none());
    assert_eq!(
        config::ModelConfig::load(&state).unwrap().model,
        "mock-model",
        "removing the engine keeps the model"
    );
}

#[test]
fn an_engine_that_cannot_start_stops_the_daemon_with_a_reason() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let state = state_ready(&tmp, &mock);
    config::save_engine(
        &state,
        "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
        None,
        None,
        None,
    )
    .unwrap();

    let out = Command::new(BIN)
        .args(["--state", state.to_str().unwrap(), "serve"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "the daemon must not pretend to have an engine");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("models.yml"),
        "it says which file is missing: {stderr}"
    );
}

#[test]
fn no_open_asks_is_an_empty_list_not_an_error() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let state = state_ready(&tmp, &mock);
    let daemon = Daemon::start(&state);
    let open = daemon.client().get("/asks").unwrap();
    assert_eq!(open["asks"].as_array().map(Vec::len), Some(0));
}
