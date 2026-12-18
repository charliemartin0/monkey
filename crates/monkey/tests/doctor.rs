//! The window's health surface: typed parsing of `GET /doctor`, the contract's band order
//! and check rendering, the summary line, Refresh re-reading, honest read errors, onboarding
//! and Settings placement, and the accessibility names that carry each check.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::client::UnixBackend;
use monkey::doctor::{Check, Kind, Report, Status, Summary};
use monkey::onboarding::Failure;
use monkey::state::{
    Backend, Link, LiveReply, Page, ProjectView, Snapshot, State, ToolOutput,
};
use monkey::theme;
use rune::{Env, ElementInfo, Runtime};
use serde_json::{json, Value};

struct Fake {
    bootstrap: Value,
    doctor_results: Mutex<VecDeque<Result<Value, String>>>,
    doctor_calls: Mutex<usize>,
}

impl Fake {
    fn configured(results: Vec<Result<Value, String>>) -> Self {
        Fake {
            bootstrap: json!({"state":"configured","step":null}),
            doctor_results: Mutex::new(results.into_iter().collect()),
            doctor_calls: Mutex::new(0),
        }
    }

    fn onboarding(results: Vec<Result<Value, String>>) -> Self {
        Fake {
            bootstrap: json!({"state":"unconfigured","step":"engine"}),
            doctor_results: Mutex::new(results.into_iter().collect()),
            doctor_calls: Mutex::new(0),
        }
    }

    fn calls(&self) -> usize {
        *self.doctor_calls.lock().unwrap()
    }
}

fn config() -> Value {
    json!({
        "bootstrap": {"state": "configured", "step": null},
        "engine": {
            "base_url": "http://localhost/v1",
            "model": "monkey/model",
            "limits_status": "set",
            "context_window": 32768,
            "max_output_tokens": 4096,
            "key": {"path": "/state/model.key", "set": true, "usable": true},
            "omp": {"status": "ok"}
        },
        "image": {
            "base_url": "http://localhost/image",
            "model": "image",
            "key": {"path": "/state/image.key", "set": true, "usable": true}
        }
    })
}

fn snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "p1".into(),
            name: "demo".into(),
            roots: vec!["/home/otter/demo".into()],
        }),
        project_names: vec![("p1".into(), "demo".into())],
        ..Default::default()
    }
}

impl Backend for Fake {
    fn setup_bootstrap(&self) -> Result<(Value, Value), Failure> {
        Ok((self.bootstrap.clone(), config()))
    }
    fn doctor(&self) -> Result<Value, String> {
        *self.doctor_calls.lock().unwrap() += 1;
        self.doctor_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("no doctor fixture left".into()))
    }
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(snapshot())
    }
    fn poll_live(&self, _: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }
    fn send(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_issue_status(&self, _project: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn answer_ask(&self, _: &str, _: Option<&str>, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn tool_output(&self, _: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }
}

fn check(name: &str, status: &str, kind: &str, detail: &str) -> Value {
    json!({"name": name, "status": status, "kind": kind, "detail": detail})
}

fn report(checks: Vec<Value>, ok: bool, failed: usize) -> Value {
    json!({"checks": checks, "summary": {"ok": ok, "failed": failed}})
}

fn healthy() -> Value {
    report(
        vec![
            check("config.toml", "ok", "config", "valid; engine `omp` with its managed model endpoint in [engine]"),
            check("engine omp", "ok", "engine", "binary found at /home/otter/.bun/bin/omp; version omp/19.6.1; the selected engine"),
            check("engine claude-code", "warn", "engine", "claude was not found at claude or on PATH; not the selected engine"),
            check("omp key", "ok", "engine", "/home/otter/.local/share/monkey/model.key is present with mode 0600"),
            check("bun", "ok", "tool", "found at /home/otter/.bun/bin/bun on PATH"),
            check("gh", "ok", "tool", "signed in, so PR tools, dispatch landing and repository cloning can act"),
            check("state root", "ok", "state", "/home/otter/.local/share/monkey is a readable, writable folder"),
            check("daemon", "ok", "daemon", "listening; monkeyd 0.1.0"),
        ],
        true,
        0,
    )
}

fn failed() -> Value {
    report(
        vec![
            check("config.toml", "ok", "config", "valid; engine `omp` with its managed model endpoint in [engine]"),
            check("engine omp", "ok", "engine", "binary found at /home/otter/.bun/bin/omp; version omp/19.6.1; the selected engine"),
            check("omp key", "fail", "engine", "/home/otter/.local/share/monkey/model.key is present with mode 0644, expected 0600; chmod 600 it"),
            check("bun", "skip", "tool", "bun was not found on PATH; engine is `claude-code`"),
            check("gh", "warn", "tool", "not usable yet, so PR tools, dispatch landing and repository cloning stay unavailable: gh is not signed in; run `gh auth login`"),
            check("state root", "ok", "state", "/home/otter/.local/share/monkey is a readable, writable folder"),
            check("daemon", "ok", "daemon", "listening; monkeyd 0.1.0"),
        ],
        false,
        1,
    )
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the expected window state never arrived");
}

fn runtime_settings(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait_for(&mut state, |s| !s.setup_loading && s.snapshot.project.is_some());
    state.open_settings();
    wait_for(&mut state, |s| {
        !s.doctor.loading
            && (s.doctor.report.is_some() || s.doctor.error.is_some())
            && !s.route.loading
    });
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 1200.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

fn runtime_onboarding(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait_for(&mut state, |s| !s.setup_loading && s.setup.is_some());
    wait_for(&mut state, |s| {
        !s.doctor.loading && (s.doctor.report.is_some() || s.doctor.error.is_some())
    });
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 1200.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

fn elements(runtime: &Runtime<State>) -> Vec<ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .collect()
}

fn shown(runtime: &Runtime<State>) -> String {
    elements(runtime)
        .into_iter()
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn has_key(runtime: &Runtime<State>, key: &str) -> bool {
    elements(runtime)
        .iter()
        .any(|element| element.key.as_deref() == Some(key))
}

fn element(runtime: &Runtime<State>, key: &str) -> ElementInfo {
    elements(runtime)
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn:\n{}", shown(runtime)))
}

fn text_of(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key).text.unwrap_or_default()
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..10 {
        runtime.frame(0.05);
    }
}

fn redraw(runtime: &mut Runtime<State>) {
    runtime.update(|_, _| {});
    runtime.frame(0.0);
    runtime.frame(0.0);
}

#[test]
fn wire_parsing_is_typed_and_rejects_malformed_reports() {
    let report = Report::from_json(&json!({
        "checks": [
            {"name": "config.toml", "status": "ok", "kind": "config", "detail": "valid"},
            {"name": "gh", "status": "warn", "kind": "tool", "detail": "not signed in"},
            {"name": "omp key", "status": "fail", "kind": "engine", "detail": "chmod 600 it"},
            {"name": "bun", "status": "skip", "kind": "tool", "detail": "not applicable"}
        ],
        "summary": {"ok": false, "failed": 1}
    }))
    .unwrap();
    assert_eq!(
        report.checks[0],
        Check {
            name: "config.toml".into(),
            status: Status::Ok,
            kind: Kind::Config,
            detail: "valid".into(),
        }
    );
    assert_eq!(report.checks[1].status, Status::Warn);
    assert_eq!(report.checks[2].status, Status::Fail);
    assert_eq!(report.checks[3].status, Status::Skip);
    assert_eq!(report.checks[1].kind, Kind::Tool);
    assert_eq!(report.summary, Summary { ok: false, failed: 1 });
    assert_eq!(report.skipped_count(), 1);

    let malformed = [
        (json!(null), "object"),
        (json!({"summary": {"ok": true, "failed": 0}}), "checks list"),
        (json!({"checks": "nope", "summary": {"ok": true, "failed": 0}}), "checks list"),
        (json!({"checks": [1], "summary": {"ok": true, "failed": 0}}), "object"),
        (json!({"checks": [{"status": "ok", "kind": "config", "detail": "x"}], "summary": {"ok": true, "failed": 0}}), "no name"),
        (json!({"checks": [{"name": "a", "kind": "config", "detail": "x"}], "summary": {"ok": true, "failed": 0}}), "no status"),
        (json!({"checks": [{"name": "a", "status": "pass", "kind": "config", "detail": "x"}], "summary": {"ok": true, "failed": 0}}), "unknown status"),
        (json!({"checks": [{"name": "a", "status": "ok", "detail": "x"}], "summary": {"ok": true, "failed": 0}}), "no kind"),
        (json!({"checks": [{"name": "a", "status": "ok", "kind": "network", "detail": "x"}], "summary": {"ok": true, "failed": 0}}), "unknown kind"),
        (json!({"checks": [{"name": "a", "status": "ok", "kind": "tool"}], "summary": {"ok": true, "failed": 0}}), "no detail"),
        (json!({"checks": [], "summary": null}), "no summary"),
        (json!({"checks": [], "summary": {"failed": 0}}), "ok flag"),
        (json!({"checks": [], "summary": {"ok": true}}), "failed count"),
        (json!({"checks": [], "summary": {"ok": true, "failed": "zero"}}), "failed count"),
    ];
    for (bad, expected) in malformed {
        let error = Report::from_json(&bad).expect_err("malformed report must be rejected");
        assert!(error.contains(expected), "{error:?} names {expected:?}");
    }
}

#[test]
fn bands_render_in_contract_order_with_cli_headings() {
    let fake = Arc::new(Fake::configured(vec![Ok(report(
        vec![
            check("daemon", "ok", "daemon", "listening; monkeyd 0.1.0"),
            check("gh", "ok", "tool", "signed in"),
            check("engine omp", "ok", "engine", "the selected engine"),
            check("omp key", "ok", "engine", "present with mode 0600"),
            check("state root", "ok", "state", "readable, writable"),
            check("config.toml", "ok", "config", "valid"),
            check("bun", "ok", "tool", "found on PATH"),
            check("bots dir", "ok", "state", "exists"),
        ],
        true,
        0,
    ))]));
    let rt = runtime_settings(fake);
    let headings = [
        ("doctor-band-config-heading", "config.toml"),
        ("doctor-band-engine-heading", "engines"),
        ("doctor-band-tool-heading", "tools"),
        ("doctor-band-state-heading", "state root"),
        ("doctor-band-daemon-heading", "daemon"),
    ];
    let mut tops = Vec::new();
    for (key, words) in headings {
        assert_eq!(text_of(&rt, key), words, "{key} carries the CLI heading");
        tops.push(element(&rt, key).rect[1]);
    }
    for pair in tops.windows(2) {
        assert!(pair[0] < pair[1], "bands render in contract order: {tops:?}");
    }
    // Order within a band follows the daemon's list.
    let engine = element(&rt, "doctor-band-engine-heading").rect[1];
    let omp = element(&rt, "doctor-check-engine-omp").rect[1];
    let key = element(&rt, "doctor-check-omp-key").rect[1];
    let tool = element(&rt, "doctor-band-tool-heading").rect[1];
    assert!(engine < omp && omp < key && key < tool, "engine band keeps its order");
    assert!(has_key(&rt, "doctor-band-state-checks"));
    assert_eq!(text_of(&rt, "doctor-band-state-heading"), "state root");
    assert!(!has_key(&rt, "doctor-skip-toggle"), "no skips, no disclosure");
}

#[test]
fn each_status_renders_and_skips_wait_behind_a_quiet_disclosure() {
    let fake = Arc::new(Fake::configured(vec![Ok(failed())]));
    let mut rt = runtime_settings(fake);

    let ok_mark = element(&rt, "doctor-mark-config-toml");
    assert_eq!(ok_mark.text.as_deref(), Some("ok"));
    assert_eq!(ok_mark.text_color, Some(theme::muted()), "ok stays quiet");
    assert_eq!(element(&rt, "doctor-detail-config-toml").text_color, Some(theme::muted()));

    let warn_mark = element(&rt, "doctor-mark-gh");
    assert_eq!(warn_mark.text.as_deref(), Some("warn"));
    assert_eq!(warn_mark.text_color, Some(theme::muted()), "warn is muted but legible");
    assert_eq!(element(&rt, "doctor-name-gh").text_color, Some(theme::text()));
    assert_eq!(element(&rt, "doctor-detail-gh").text_color, Some(theme::muted()));
    assert!(shown(&rt).contains("gh is not signed in; run `gh auth login`"));

    let fail_mark = element(&rt, "doctor-mark-omp-key");
    assert_eq!(fail_mark.text.as_deref(), Some("fail"));
    assert_eq!(fail_mark.text_color, Some(theme::danger()));
    assert_eq!(element(&rt, "doctor-name-omp-key").text_color, Some(theme::danger()));
    let fail_detail = element(&rt, "doctor-detail-omp-key");
    assert_eq!(fail_detail.text_color, Some(theme::danger()));
    assert!(
        fail_detail.text.as_deref().unwrap().ends_with("chmod 600 it"),
        "the fail detail keeps the daemon's fix hint: {:?}",
        fail_detail.text
    );

    assert!(!has_key(&rt, "doctor-check-bun"), "skips start collapsed");
    assert!(!has_key(&rt, "doctor-mark-bun"));
    assert!(!has_key(&rt, "doctor-detail-bun"));
    let toggle = element(&rt, "doctor-skip-toggle");
    assert_eq!(toggle.role, "button");
    assert_eq!(toggle.label.as_deref(), Some("Show 1 skipped check"));
    assert_eq!(toggle.expanded, Some(false));
    assert!(toggle.focusable);

    click(&mut rt, "doctor-skip-toggle");
    let skip_mark = element(&rt, "doctor-mark-bun");
    assert_eq!(skip_mark.text.as_deref(), Some("skip"));
    assert_eq!(skip_mark.text_color, Some(theme::muted()));
    assert_eq!(
        text_of(&rt, "doctor-detail-bun"),
        "bun was not found on PATH; engine is `claude-code`"
    );
    let toggle = element(&rt, "doctor-skip-toggle");
    assert_eq!(toggle.label.as_deref(), Some("Hide 1 skipped check"));
    assert_eq!(toggle.expanded, Some(true));

    click(&mut rt, "doctor-skip-toggle");
    assert!(!has_key(&rt, "doctor-check-bun"), "the disclosure hides them again");
}

#[test]
fn detail_is_rendered_whole_and_wraps_without_truncation() {
    let long = "/home/otter/.local/share/monkey/engine/managed/provider-x1y2/model.key is present with mode 0644, expected 0600; the daemon needs the key readable by its owner only, so chmod 600 it";
    let fake = Arc::new(Fake::configured(vec![Ok(report(
        vec![check("omp key", "fail", "engine", long)],
        false,
        1,
    ))]));
    let rt = runtime_settings(fake);
    let detail = element(&rt, "doctor-detail-omp-key");
    assert_eq!(detail.text.as_deref(), Some(long), "the whole detail is kept");
    assert!(detail.wrap, "long details wrap");
    assert!(!detail.truncate, "never truncated");
    assert!(!detail.text_cut, "nothing is cut or ellipsized");
    assert!(detail.rect[3] > 30.0, "the wrapped detail takes more than one line: {:?}", detail.rect);
    assert!(detail.rect[2] <= 600.0, "it stays inside the reading measure");
    assert!(detail.text.as_deref().unwrap().ends_with("chmod 600 it"));
    assert!(!shown(&rt).contains('…'), "no ellipsis is appended");
}

#[test]
fn summary_line_reads_healthy_or_failed_count() {
    let rt = runtime_settings(Arc::new(Fake::configured(vec![Ok(healthy())])));
    let summary = element(&rt, "doctor-summary");
    assert_eq!(summary.text.as_deref(), Some("healthy"));
    assert_eq!(summary.text_color, Some(theme::muted()));
    assert_eq!(summary.role, "status");
    assert_eq!(summary.label.as_deref(), Some("Health check: healthy"));

    let rt = runtime_settings(Arc::new(Fake::configured(vec![Ok(failed())])));
    let summary = element(&rt, "doctor-summary");
    assert_eq!(summary.text.as_deref(), Some("1 failed"));
    assert_eq!(summary.text_color, Some(theme::danger()));
    assert_eq!(summary.label.as_deref(), Some("Health check: 1 failed"));

    // The line comes from summary.ok / summary.failed, not a recount of checks.
    let rt = runtime_settings(Arc::new(Fake::configured(vec![Ok(report(
        vec![check("omp key", "fail", "engine", "chmod 600 it")],
        false,
        3,
    ))])));
    assert_eq!(text_of(&rt, "doctor-summary"), "3 failed");
}

#[test]
fn refresh_rereads_doctor_and_nothing_polls_on_a_timer() {
    let fake = Arc::new(Fake::configured(vec![Ok(healthy()), Ok(failed())]));
    let mut rt = runtime_settings(fake.clone());
    assert_eq!(fake.calls(), 1, "opening Settings reads /doctor once");
    assert_eq!(text_of(&rt, "doctor-summary"), "healthy");

    std::thread::sleep(Duration::from_millis(150));
    for _ in 0..6 {
        rt.state.apply();
        rt.frame(0.05);
    }
    assert_eq!(fake.calls(), 1, "no timer or auto-poll re-reads the doctor");

    let refresh = element(&rt, "doctor-refresh");
    assert_eq!(refresh.role, "button");
    assert_eq!(refresh.label.as_deref(), Some("Refresh health checks"));
    assert!(refresh.focusable);
    assert_eq!(text_of(&rt, "doctor-refresh-label"), "Refresh");

    click(&mut rt, "doctor-refresh");
    wait_for(&mut rt.state, |s| {
        !s.doctor.loading && s.doctor.report.as_ref().is_some_and(|report| !report.summary.ok)
    });
    redraw(&mut rt);
    assert_eq!(fake.calls(), 2, "Refresh re-read GET /doctor");
    assert_eq!(text_of(&rt, "doctor-summary"), "1 failed");
    assert_eq!(
        text_of(&rt, "doctor-detail-omp-key"),
        "/home/otter/.local/share/monkey/model.key is present with mode 0644, expected 0600; chmod 600 it"
    );
}

#[test]
fn read_errors_show_plainly_and_refresh_recovers() {
    let socket_error = "monkeyd is not running at /home/otter/.local/share/monkey/monkey.sock: start it with `monkeyd serve`";
    let fake = Arc::new(Fake::configured(vec![
        Err(socket_error.to_string()),
        Ok(healthy()),
    ]));
    let mut rt = runtime_settings(fake.clone());
    let error = element(&rt, "doctor-error");
    assert_eq!(error.text.as_deref(), Some(socket_error), "the transport text is shown whole");
    assert_eq!(error.role, "alert");
    assert_eq!(error.text_color, Some(theme::danger()));
    assert!(error.wrap);
    assert!(has_key(&rt, "doctor-refresh"), "the person can retry");
    assert!(!has_key(&rt, "doctor-bands"));

    click(&mut rt, "doctor-refresh");
    wait_for(&mut rt.state, |s| {
        !s.doctor.loading && s.doctor.report.is_some()
    });
    redraw(&mut rt);
    assert_eq!(fake.calls(), 2);
    assert!(!has_key(&rt, "doctor-error"), "a good read clears the error");
    assert_eq!(text_of(&rt, "doctor-summary"), "healthy");

    let malformed = report(vec![], true, 0);
    let mut malformed = malformed;
    malformed["checks"] = json!("not a list");
    let rt = runtime_settings(Arc::new(Fake::configured(vec![Ok(malformed)])));
    let error = element(&rt, "doctor-error");
    assert!(
        error.text.as_deref().unwrap_or_default().contains("health report"),
        "a malformed answer is named plainly: {:?}",
        error.text
    );
    assert!(!has_key(&rt, "doctor-bands"));
    assert!(has_key(&rt, "doctor-refresh"));
}

#[test]
fn unix_backend_reads_get_doctor_and_surfaces_a_dead_socket() {
    let missing = std::env::temp_dir().join(format!(
        "monkey-doctor-missing-{}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&missing);
    let backend = UnixBackend::new(&missing, None);
    let error = Backend::doctor(&backend).expect_err("no daemon answers on a missing socket");
    assert!(error.contains("monkeyd is not running at"), "{error}");
    assert!(error.contains(&missing.display().to_string()), "{error}");

    let path = std::env::temp_dir().join(format!(
        "monkey-doctor-live-{}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let payload = healthy();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = String::new();
        socket.read_to_string(&mut request).unwrap();
        let text = payload.to_string();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}",
            text.len()
        )
        .unwrap();
        request
    });
    let backend = UnixBackend::new(&path, None);
    let value = Backend::doctor(&backend).expect("GET /doctor answers");
    let request = server.join().unwrap();
    assert!(request.starts_with("GET /doctor HTTP/1.1"), "{request}");
    let parsed = Report::from_json(&value).unwrap();
    assert_eq!(parsed.summary, Summary { ok: true, failed: 0 });
    assert_eq!(parsed.checks.len(), 8);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn accessibility_labels_name_the_controls_summary_and_each_check() {
    let rt = runtime_settings(Arc::new(Fake::configured(vec![Ok(failed())])));
    let refresh = element(&rt, "doctor-refresh");
    assert_eq!(refresh.role, "button");
    assert_eq!(refresh.label.as_deref(), Some("Refresh health checks"));
    let toggle = element(&rt, "doctor-skip-toggle");
    assert_eq!(toggle.role, "button");
    assert_eq!(toggle.label.as_deref(), Some("Show 1 skipped check"));
    assert_eq!(toggle.expanded, Some(false));
    let omp_key = element(&rt, "doctor-check-omp-key");
    assert_eq!(omp_key.role, "group");
    assert_eq!(
        omp_key.label.as_deref(),
        Some("omp key: fail. /home/otter/.local/share/monkey/model.key is present with mode 0644, expected 0600; chmod 600 it")
    );
    let summary = element(&rt, "doctor-summary");
    assert_eq!(summary.role, "status");
    assert_eq!(summary.label.as_deref(), Some("Health check: 1 failed"));

    let mut onboarding = runtime_onboarding(Arc::new(Fake::onboarding(vec![Ok(healthy())])));
    let toggle = element(&onboarding, "doctor-toggle");
    assert_eq!(toggle.role, "button");
    assert_eq!(toggle.label.as_deref(), Some("Show health checks"));
    assert_eq!(toggle.expanded, Some(false));
    assert!(toggle.focusable);
    let refresh = element(&onboarding, "doctor-refresh");
    assert_eq!(refresh.label.as_deref(), Some("Refresh health checks"));
    click(&mut onboarding, "doctor-toggle");
    let toggle = element(&onboarding, "doctor-toggle");
    assert_eq!(toggle.label.as_deref(), Some("Hide health checks"));
    assert_eq!(toggle.expanded, Some(true));
    let config = element(&onboarding, "doctor-check-config-toml");
    assert_eq!(config.role, "group");
    assert!(
        config.label.as_deref().unwrap_or_default().starts_with("config.toml: ok. valid;"),
        "{:?}",
        config.label
    );
}

#[test]
fn first_run_onboarding_offers_health_without_blocking_and_opens_failures() {
    let fake = Arc::new(Fake::onboarding(vec![Ok(healthy())]));
    let mut rt = runtime_onboarding(fake.clone());
    assert_eq!(fake.calls(), 1, "first-run onboarding reads /doctor once on open");
    assert_eq!(rt.state.setup.as_ref().unwrap().step, monkey::onboarding::Step::Engine);
    assert_eq!(text_of(&rt, "doctor-summary"), "healthy");
    assert_eq!(element(&rt, "doctor-toggle").expanded, Some(false));
    assert!(!has_key(&rt, "doctor-check-config-toml"), "healthy checks stay collapsed");
    assert!(has_key(&rt, "setup-save"), "the engine step is never blocked");
    assert!(has_key(&rt, "setup-url"));
    assert!(element(&rt, "setup-health").rect[1] < element(&rt, "setup-url").rect[1]);

    click(&mut rt, "doctor-toggle");
    assert!(has_key(&rt, "doctor-check-config-toml"));
    assert!(has_key(&rt, "doctor-check-daemon"));
    click(&mut rt, "doctor-toggle");
    assert!(!has_key(&rt, "doctor-check-config-toml"));

    let rt = runtime_onboarding(Arc::new(Fake::onboarding(vec![Ok(failed())])));
    assert_eq!(rt.state.setup.as_ref().unwrap().step, monkey::onboarding::Step::Engine);
    assert_eq!(text_of(&rt, "doctor-summary"), "1 failed");
    let toggle = element(&rt, "doctor-toggle");
    assert_eq!(toggle.label.as_deref(), Some("Hide health checks"), "a failure opens the checks");
    assert_eq!(toggle.expanded, Some(true));
    let health = element(&rt, "setup-health");
    let description = element(&rt, "setup-description");
    assert!(
        health.rect[1] < description.rect[1],
        "the health surface appears before the engine step content"
    );
    let key = element(&rt, "doctor-detail-omp-key");
    assert!(key.text.as_deref().unwrap().ends_with("chmod 600 it"));
    assert_eq!(key.text_color, Some(theme::danger()));
    let gh = element(&rt, "doctor-mark-gh");
    assert_eq!(gh.text.as_deref(), Some("warn"));
    assert!(has_key(&rt, "setup-save"), "the failing check adds no blocking step");
    assert_eq!(rt.state.setup.as_ref().unwrap().step, monkey::onboarding::Step::Engine);

    let error_text = "Could not reach the local daemon. Check that it is running and try again.";
    let rt = runtime_onboarding(Arc::new(Fake::onboarding(vec![Err(error_text.to_string())])));
    assert_eq!(text_of(&rt, "doctor-error"), error_text);
    assert!(has_key(&rt, "doctor-refresh"));
    assert!(has_key(&rt, "setup-save"));
    assert_eq!(rt.state.setup.as_ref().unwrap().step, monkey::onboarding::Step::Engine);
}

#[test]
fn health_stays_read_only_and_offers_no_fixes_or_lifecycle_controls() {
    let rt = runtime_settings(Arc::new(Fake::configured(vec![Ok(failed())])));
    let page = shown(&rt);
    for invented in ["Fix now", "Apply fix", "Install omp", "Start daemon", "Restart daemon"] {
        assert!(!page.contains(invented), "the window invents no fix or lifecycle control: {invented}");
    }
    let focusable_doctor: Vec<String> = elements(&rt)
        .into_iter()
        .filter(|element| {
            element.focusable
                && element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("doctor-"))
        })
        .filter_map(|element| element.key)
        .collect();
    assert_eq!(
        focusable_doctor,
        vec!["doctor-refresh".to_string(), "doctor-skip-toggle".to_string()],
        "the health section carries only Refresh and the quiet skip disclosure"
    );
    assert!(page.contains("chmod 600 it"), "the daemon's own hint is shown as written");
    assert_eq!(rt.state.page, Page::Settings);
}

#[test]
fn a_settings_rerun_does_not_repeat_the_onboarding_health_offer() {
    let fake = Arc::new(Fake::configured(vec![Ok(healthy()), Ok(healthy())]));
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait_for(&mut state, |s| !s.setup_loading && s.snapshot.project.is_some());
    state.open_settings();
    wait_for(&mut state, |s| {
        !s.doctor.loading && (s.doctor.report.is_some() || s.doctor.error.is_some())
    });
    state.setup = Some(
        monkey::onboarding::Flow::new(
            &json!({"state": "rerun", "step": "engine"}),
            &config(),
            true,
        )
        .expect("rerun fixture"),
    );
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 1200.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    assert!(runtime.state.setup.is_some());
    assert!(!has_key(&runtime, "setup-health"), "Settings carries the health section on a rerun");
    assert!(has_key(&runtime, "setup-cancel"));
}
