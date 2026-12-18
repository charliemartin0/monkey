//! Doctor tests: per-check pass/fail typed shapes, the `GET /doctor` route,
//! and the two invariants that make the doctor safe to run anywhere — it
//! writes nothing, and no credential byte ever reaches a report.

mod common;

use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{BIN, Daemon, MockModel};
use monkeyd::config;
use serde_json::Value;
use tempfile::TempDir;

const FAKE_GH: &str = include_str!("fixtures/fake_gh.py");
const SECRET: &str = "sk-doctor-never-print-this";

/// A fake binary: a shell script that does exactly what a probe asks of it.
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    path
}

/// The fixture fake gh, installed where this test pins its lookups. The
/// scenario it answers with travels in the child's environment, because the
/// test process is shared.
fn install_fake_gh(dir: &Path) {
    let path = dir.join("fake-gh.py");
    fs::write(&path, FAKE_GH).unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    let _ = path;
}

/// Every binary the doctor looks for, pinned to paths the test controls: the
/// host machine cannot flip an expectation. Scripts that were never written
/// are missing binaries; that is the point.
fn engine_env(fakes: &Path, extra: &[(&'static str, OsString)]) -> Vec<(&'static str, OsString)> {
    let mut vars = vec![
        ("MONKEY_OMP", fakes.join("omp").into_os_string()),
        ("MONKEY_CLAUDE", fakes.join("claude").into_os_string()),
        ("MONKEY_CODEX", fakes.join("codex").into_os_string()),
        ("MONKEY_GROK", fakes.join("grok").into_os_string()),
        ("MONKEY_GH", fakes.join("fake-gh.py").into_os_string()),
    ];
    vars.extend_from_slice(extra);
    vars
}

/// `PATH` with nothing on it but an empty folder: the only `bun` the doctor
/// can find is one this test wrote.
fn stripped_path(dir: &Path) -> OsString {
    std::env::join_paths([dir.as_os_str().to_os_string()]).unwrap()
}

fn run_doctor(state: &Path, vars: &[(&'static str, OsString)]) -> Output {
    let mut command = Command::new(BIN);
    command.arg("--state").arg(state).arg("doctor");
    for (name, value) in vars {
        command.env(name, value);
    }
    command.output().expect("monkeyd doctor runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Every file and folder under a root, with sizes: what a doctor run must not
/// change.
fn snapshot(root: &Path) -> Vec<(PathBuf, u64)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .map(|read| read.flatten().collect())
            .unwrap_or_default();
        entries.sort_by_key(|entry| entry.path());
        for entry in entries {
            let path = entry.path();
            out.push((path.clone(), entry.metadata().map(|meta| meta.len()).unwrap_or(0)));
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                walk(&path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn find<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("no check named {name} in {report}"))
}

/// A state root configured the way a working install is: a model endpoint, a
/// 0600 key, the omp engine selected, and its models.yml stub.
fn working_state(tmp: &TempDir, mock: &MockModel) -> PathBuf {
    let state = tmp.path().join("state");
    config::save_config(&state, &mock.base_url, "mock-model", None).unwrap();
    config::save_key(&state, SECRET).unwrap();
    config::save_engine(&state, "synthetic/mock-model", None, None, None).unwrap();
    let engine_dir = state.join("engine").join("omp");
    fs::create_dir_all(&engine_dir).unwrap();
    fs::write(engine_dir.join("models.yml"), "apiKey: TEST_KEY\n").unwrap();
    state
}

fn fakes(tmp: &TempDir) -> PathBuf {
    let dir = tmp.path().join("fakes");
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_route_serves_the_doctors_checks_as_typed_json_and_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let fakes = fakes(&tmp);
    script(
        &fakes,
        "omp",
        r#"if [ "$1" = "--version" ]; then echo omp/19.6.1; fi"#,
    );
    script(&fakes, "bun", "");
    install_fake_gh(&fakes);
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = working_state(&tmp, &mock);

    let vars = engine_env(
        &fakes,
        &[
            ("PATH", stripped_path(&fakes)),
            ("FAKE_GH_SCENARIO", OsString::from("ok")),
        ],
    );
    let daemon = Daemon::start_with_env(&state, &vars);
    let before = snapshot(&state);

    let report: Value = daemon.client().get("/doctor").unwrap();

    // The typed shape the first-run wizard renders: four named fields per
    // check, one summary, nothing else.
    for check in report["checks"].as_array().unwrap() {
        let mut keys: Vec<&str> = check
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["detail", "kind", "name", "status"], "{check}");
        assert!(
            matches!(check["status"].as_str(), Some("ok" | "warn" | "fail" | "skip")),
            "{check}"
        );
        check["name"].as_str().unwrap();
        check["detail"].as_str().unwrap();
    }
    let failed = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["status"] == "fail")
        .count();
    assert_eq!(report["summary"]["failed"].as_u64(), Some(failed as u64));
    assert_eq!(report["summary"]["ok"], (failed == 0));

    // The pass a fully configured install produces.
    let config_detail = find(&report, "config.toml")["detail"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(config_detail.contains("model `mock-model`"), "{config_detail}");
    let omp = find(&report, "engine omp");
    assert_eq!(omp["status"], "ok");
    let detail = omp["detail"].as_str().unwrap();
    assert!(detail.contains("omp/19.6.1"), "{detail}");
    assert!(detail.contains("binary found at"), "{detail}");
    let gh_check = find(&report, "gh");
    assert_eq!(gh_check["status"], "ok");
    assert!(
        gh_check["detail"].as_str().unwrap().contains("signed in"),
        "{gh_check}"
    );
    assert_eq!(find(&report, "bun")["status"], "ok");
    let key = find(&report, "omp key");
    assert_eq!(key["status"], "ok");
    assert!(
        key["detail"].as_str().unwrap().contains("mode 0600"),
        "{key}"
    );
    assert_eq!(find(&report, "state root")["status"], "ok");
    assert_eq!(find(&report, "bots dir")["status"], "ok");
    assert_eq!(find(&report, "projects dir")["status"], "ok");
    let daemon_check = find(&report, "daemon");
    assert_eq!(daemon_check["status"], "ok");
    assert!(
        daemon_check["detail"]
            .as_str()
            .unwrap()
            .contains(env!("CARGO_PKG_VERSION")),
        "{daemon_check}"
    );

    // Engines not installed and not selected are information, not failures.
    for kind in ["claude-code", "codex", "grok-build"] {
        let check = find(&report, &format!("engine {kind}"));
        assert_eq!(check["status"], "warn", "{check}");
        assert!(
            check["detail"]
                .as_str()
                .unwrap()
                .contains("not the selected engine"),
            "{check}"
        );
    }
    assert_eq!(report["summary"]["ok"], true, "{report}");
    assert_eq!(report["summary"]["failed"], 0, "{report}");

    // No key bytes ever reach a report, and the pass wrote nothing.
    assert!(!report.to_string().contains(SECRET), "the report tells no key");
    assert_eq!(snapshot(&state), before, "a doctor run writes nothing");
}

#[test]
fn a_logged_out_gh_is_a_typed_warning_with_the_fix_in_its_detail() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let fakes = fakes(&tmp);
    script(
        &fakes,
        "omp",
        r#"if [ "$1" = "--version" ]; then echo omp/19.6.1; fi"#,
    );
    script(&fakes, "bun", "");
    install_fake_gh(&fakes);
    let state = working_state(&tmp, &mock);

    let vars = engine_env(
        &fakes,
        &[
            ("PATH", stripped_path(&fakes)),
            ("FAKE_GH_SCENARIO", OsString::from("logged_out")),
        ],
    );
    let daemon = Daemon::start_with_env(&state, &vars);
    let report: Value = daemon.client().get("/doctor").unwrap();
    let check = find(&report, "gh");
    assert_eq!(check["status"], "warn", "{check}");
    assert!(
        check["detail"]
            .as_str()
            .unwrap()
            .contains("gh is not logged in; run `gh auth login`"),
        "{check}"
    );
    assert_eq!(report["summary"]["ok"], true, "{check}");
}

#[test]
fn the_selected_engine_that_cannot_answer_fails_with_its_install_hint() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = working_state(&tmp, &mock);

    // No omp written, nothing on PATH: both lookups are pinned to the test's
    // own folders, so the missing binary and the missing Bun both fail.
    let vars = engine_env(&tmp.path().join("nowhere"), &[("PATH", stripped_path(&nowhere))]);
    let output = run_doctor(&state, &vars);

    assert!(!output.status.success(), "a failed check fails the run");
    let text = stdout(&output);
    assert!(text.contains("engine omp"), "{text}");
    assert!(
        text.contains("Install omp 19.6.1 and make `omp` available"),
        "{text}"
    );
    assert!(
        text.contains("bun was not found on PATH"),
        "the bun check fails when omp is selected: {text}"
    );
    assert!(!text.contains(SECRET), "{text}");
    assert!(text.contains("failed,"), "{text}");
}

#[test]
fn an_insecure_engine_key_names_its_mode_and_the_fix() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("never called");
    let fakes = fakes(&tmp);
    script(
        &fakes,
        "omp",
        r#"if [ "$1" = "--version" ]; then echo omp/19.6.1; fi"#,
    );
    let state = working_state(&tmp, &mock);

    // The key is present but world-readable: the doctor refuses it without
    // ever reading its bytes.
    let key = state.join("model.key");
    fs::set_permissions(&key, Permissions::from_mode(0o644)).unwrap();
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let vars = engine_env(&fakes, &[("PATH", stripped_path(&nowhere))]);
    let output = run_doctor(&state, &vars);
    let text = stdout(&output);
    assert!(
        text.contains("expected 0600; chmod 600 it"),
        "the mode and the fix are the detail: {text}"
    );
    assert!(!text.contains(SECRET), "{text}");
}

#[test]
fn an_unparsable_config_toml_shows_the_parsers_own_error() {
    let tmp = TempDir::new().unwrap();
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("config.toml"), "this is not [ toml\n").unwrap();

    let vars = engine_env(&nowhere, &[]);
    let output = run_doctor(&state, &vars);
    let text = stdout(&output);
    assert!(text.contains("TOML parse error"), "{text}");
    assert!(text.contains("[FAIL] config.toml"), "{text}");
}

#[test]
fn a_missing_state_root_is_reported_and_never_created() {
    let tmp = TempDir::new().unwrap();
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = tmp.path().join("no-such-state");

    let vars = engine_env(&nowhere, &[]);
    let output = run_doctor(&state, &vars);
    assert!(!output.status.success());
    assert!(
        stdout(&output).contains("does not exist; the daemon creates it"),
        "the doctor says what is wrong and who makes it right"
    );
    assert!(!state.exists(), "the doctor never creates a state root");
}

#[test]
fn an_empty_state_root_comes_back_unchanged() {
    let tmp = TempDir::new().unwrap();
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = tmp.path().join("empty");
    fs::create_dir_all(&state).unwrap();
    let before = snapshot(&state);

    let vars = engine_env(&nowhere, &[]);
    let output = run_doctor(&state, &vars);
    let text = stdout(&output);
    assert!(
        text.contains("[FAIL] config.toml"),
        "no config is the first fail: {text}"
    );
    assert!(
        text.contains("[warn] bots dir"),
        "the daemon's folders are information, not failures: {text}"
    );
    assert!(
        text.contains("[warn] daemon"),
        "no daemon is a warning, not a failure: {text}"
    );
    assert_eq!(
        snapshot(&state),
        before,
        "the doctor leaves the root as it was"
    );
}

#[test]
fn a_managed_engine_install_needs_no_model_section() {
    let tmp = TempDir::new().unwrap();
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    // The shape the window's onboarding writes: the model endpoint lives in
    // [engine] and [model] carries all-empty fields.
    fs::write(
        state.join("config.toml"),
        "[model]\nbase_url = \"\"\nmodel = \"\"\n\
         [engine]\nmodel = \"monkey/hf:x\"\nbase_url = \"http://127.0.0.1:9/v1\"\n",
    )
    .unwrap();

    let vars = engine_env(&nowhere, &[]);
    let output = run_doctor(&state, &vars);
    let text = stdout(&output);
    assert!(
        text.contains("[ok  ] config.toml"),
        "a managed install is valid: {text}"
    );
    assert!(
        text.contains("with its managed model endpoint"),
        "{text}"
    );
    // The omp key check still runs: [engine] selects omp.
    assert!(
        text.contains("[FAIL] omp key") || text.contains("[ok  ] omp key"),
        "{text}"
    );
}

#[test]
fn a_socket_no_daemon_answers_is_a_failure_that_says_so() {
    let tmp = TempDir::new().unwrap();
    let nowhere = tmp.path().join("nowhere");
    fs::create_dir_all(&nowhere).unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    config::save_config(&state, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
    // A socket file its listener has closed: nothing answers on it.
    std::os::unix::net::UnixListener::bind(state.join("monkey.sock")).unwrap();

    let vars = engine_env(&nowhere, &[]);
    let output = run_doctor(&state, &vars);
    assert!(
        stdout(&output).contains("exists but no daemon answers"),
        "a stale socket is a failure"
    );
}
