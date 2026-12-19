//! Route shown to the reader, headless: typed parsing of the daemon's route record on a
//! dispatch and a thread entry, the muted route line with a whole reason, the degraded mark,
//! absent routes drawing nothing, no reflow when a settled dispatch's route joins its metadata
//! line, and Settings' read-only Route section from `GET /config/route` with honest errors.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::client::UnixBackend;
use monkey::demo;
use monkey::onboarding::Failure;
use monkey::route::{RouteReading, WorkRoute};
use monkey::state::{
    Backend, CaptainView, EntryView, Link, LiveReply, LiveView, Page, PartView, Snapshot, State,
    ThreadView, ToolOutput, TurnState,
};
use monkey::theme;
use rune::{Env, Runtime};
use serde_json::{Value, json};

fn scene(setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(
        state,
        monkey::view::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

fn redraw(runtime: &mut Runtime<State>) {
    runtime.update(|_, _| {});
    runtime.frame(0.0);
    runtime.frame(0.0);
}

fn element(runtime: &Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn rect(runtime: &Runtime<State>, key: &str) -> [f32; 4] {
    element(runtime, key)
        .unwrap_or_else(|| panic!("{key} is drawn"))
        .rect
}

fn shown(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .and_then(|element| element.text)
        .unwrap_or_default()
}

fn all_text(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn route() -> WorkRoute {
    demo::route_fixture()
}

#[test]
fn settled_dispatch_shows_model_and_whole_reason_in_muted_ink() {
    let runtime = scene(demo::route_dispatch_fixture_scene);
    let meta = element(&runtime, "part-turn-1-meta").expect("the settled metadata line is drawn");
    let text = meta.text.unwrap_or_default();
    assert!(
        text.contains("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"),
        "{text}"
    );
    assert!(
        text.contains(
            "prefer_subscription: usage 12.3% leaves 47.7% above the 40.0% reserve; chose the strongest subscription-eligible model (burn 0.80)"
        ),
        "the daemon's reason is whole: {text}"
    );
    assert!(
        !text.contains("degraded"),
        "a normal route is not marked degraded: {text}"
    );
    assert_eq!(
        meta.text_color,
        Some(theme::muted()),
        "the route line is quiet muted text"
    );
    assert_eq!(
        element(&runtime, "part-turn-1-state")
            .unwrap()
            .text
            .as_deref(),
        Some("settled")
    );
}

#[test]
fn degraded_route_is_marked_degraded_in_muted_ink_not_danger() {
    let runtime = scene(demo::route_degraded_fixture_scene);
    let meta = element(&runtime, "part-turn-1-meta").expect("the settled metadata line is drawn");
    let text = meta.text.unwrap_or_default();
    assert!(
        text.contains("quota_unknown: no budget snapshot; left to the engine default"),
        "the daemon's reason is whole: {text}"
    );
    assert!(
        text.contains("degraded"),
        "a degraded route is marked honestly: {text}"
    );
    assert_eq!(
        meta.text_color,
        Some(theme::muted()),
        "degraded is muted, not an error colour"
    );
    assert_ne!(meta.text_color, Some(theme::danger()));
    assert!(
        !text.contains("model"),
        "no model name is invented when the daemon chose none: {text}"
    );
}

#[test]
fn absent_route_draws_nothing_on_a_settled_dispatch() {
    let runtime = scene(demo::dispatch_settled_scene);
    let text = all_text(&runtime);
    assert!(!text.contains("prefer_subscription"), "{text}");
    assert!(!text.contains("degraded"), "{text}");
    assert!(!text.contains("deepseek"), "{text}");
    assert_eq!(shown(&runtime, "part-turn-1-meta"), "14:26 · $0.41");
}

fn entry_scene(route: Option<WorkRoute>) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = "route-entry-thread".into();
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "route-bot".into(),
        name: "Route bot".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: "route-entry-thread".into(),
            title: String::new(),
            entries: vec![EntryView {
                id: "e1".into(),
                role: "captain".into(),
                parts: vec![PartView::Text("The answer is ready.".into())],
                route,
                reply_to: None,
                duration_ms: None,
            }],
            live: LiveView::default(),
        }],
    });
    let mut runtime = Runtime::new(
        state,
        monkey::view::view,
        (1440.0, 900.0),
        Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

#[test]
fn entry_route_line_renders_muted_and_absent_route_draws_nothing() {
    let with_route = entry_scene(Some(route()));
    let line = element(&with_route, "entry-e1-route").expect("the entry route line is drawn");
    let text = line.text.clone().unwrap_or_default();
    assert!(
        text.contains("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"),
        "{text}"
    );
    assert!(text.contains("prefer_subscription: usage 12.3%"), "{text}");
    assert_eq!(line.text_color, Some(theme::muted()));
    let body = rect(&with_route, "part-e1-0");
    assert!(
        line.rect[1] > body[1],
        "the quiet route line sits under the reply, not above it: {line:?} vs {body:?}"
    );

    let without = entry_scene(None);
    assert!(
        element(&without, "entry-e1-route").is_none(),
        "no route draws no line"
    );
    assert!(!all_text(&without).contains("prefer_subscription"));
    assert_eq!(
        rect(&without, "part-e1-0"),
        body,
        "the reply keeps its place"
    );
}

#[test]
fn entry_route_appearing_leaves_the_reply_above_it_in_place() {
    let mut runtime = entry_scene(None);
    let before = rect(&runtime, "part-e1-0");
    runtime.update(|state, _| {
        let entry = &mut state.snapshot.captains.last_mut().unwrap().threads[0].entries[0];
        entry.route = Some(route());
    });
    redraw(&mut runtime);
    let after = rect(&runtime, "part-e1-0");
    assert_eq!(
        after[1], before[1],
        "the reply does not move when its route line appears"
    );
    assert!(element(&runtime, "entry-e1-route").is_some());
}

#[test]
fn settled_dispatch_route_appearing_leaves_the_summary_in_place() {
    let mut runtime = scene(demo::dispatch_settled_scene);
    let before = rect(&runtime, "part-turn-1-summary");
    runtime.update(|state, _| {
        let dispatch = state
            .snapshot
            .captains
            .last_mut()
            .unwrap()
            .threads
            .last_mut()
            .unwrap()
            .live
            .dispatches
            .get_mut("dispatch-1")
            .unwrap();
        dispatch.route = Some(route());
    });
    redraw(&mut runtime);
    let after = rect(&runtime, "part-turn-1-summary");
    assert_eq!(
        after[1], before[1],
        "the reserved metadata line absorbs the route line"
    );
    let text = shown(&runtime, "part-turn-1-meta");
    assert!(
        text.contains("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"),
        "{text}"
    );
    assert!(text.contains("prefer_subscription"), "{text}");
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

struct Fake {
    route_results: Mutex<VecDeque<Result<Value, String>>>,
    route_calls: Mutex<usize>,
}

impl Fake {
    fn with(results: Vec<Result<Value, String>>) -> Arc<Fake> {
        Arc::new(Fake {
            route_results: Mutex::new(results.into_iter().collect()),
            route_calls: Mutex::new(0),
        })
    }

    fn calls(&self) -> usize {
        *self.route_calls.lock().unwrap()
    }
}

impl Backend for Fake {
    fn setup_bootstrap(&self) -> Result<(Value, Value), Failure> {
        let bootstrap = json!({"state": "configured", "step": null});
        let config = json!({
            "bootstrap": {"state": "configured", "step": null},
            "engine": {"engines": []},
            "image": {},
            "route": {"enabled": true}
        });
        Ok((bootstrap, config))
    }
    fn route_view(&self) -> Result<Value, String> {
        *self.route_calls.lock().unwrap() += 1;
        self.route_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("no route fixture left".into()))
    }
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(Snapshot::default())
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

fn settings_runtime(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait_for(&mut state, |s| !s.setup_loading && s.page == Page::Home);
    state.open_settings();
    wait_for(&mut state, |s| {
        !s.route.loading && (s.route.reading.is_some() || s.route.error.is_some())
    });
    let mut runtime = Runtime::new(
        state,
        monkey::view::view,
        (1080.0, 1200.0),
        Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

#[test]
fn settings_route_section_renders_the_config_route_shape_read_only() {
    let fake = Fake::with(vec![Ok(demo::route_view_fixture())]);
    let mut runtime = settings_runtime(Arc::clone(&fake));
    assert_eq!(runtime.state.page, Page::Settings);
    assert_eq!(shown(&runtime, "route-title"), "Route");
    assert_eq!(
        shown(&runtime, "route-status"),
        "Enabled · subscription · rules"
    );
    assert_eq!(
        shown(&runtime, "route-subscription"),
        "Subscription · synthetic · key present"
    );
    assert_eq!(shown(&runtime, "route-quota"), "Quota · ok · 12.3% used");
    assert!(element(&runtime, "route-error").is_none());
    let status = element(&runtime, "route-status").unwrap();
    assert_eq!(
        status.text_color,
        Some(theme::muted()),
        "the route section is muted prose"
    );
    let status_top = status.rect[1];
    let quota_top = element(&runtime, "route-quota").unwrap().rect[1];
    assert!(quota_top > status_top, "status and quota stack quietly");
    for element in runtime.elements() {
        if element.exiting {
            continue;
        }
        if element
            .key
            .as_deref()
            .is_some_and(|key| key.starts_with("route-"))
        {
            assert!(
                !element.focusable,
                "no route control is editable or focusable: {:?}",
                element.key
            );
            assert!(
                !matches!(element.role, "button" | "textbox"),
                "Settings' Route section is read-only: {:?}",
                element.key
            );
        }
    }
    assert_eq!(fake.calls(), 1, "opening Settings reads /config/route once");
    for _ in 0..30 {
        runtime.frame(0.05);
        runtime.state.apply();
    }
    assert_eq!(fake.calls(), 1, "no timer or poll repeats the route read");
}

#[test]
fn settings_route_section_shows_quota_state_and_reason_whole() {
    let mut shape = demo::route_view_fixture();
    shape["route"]["enabled"] = json!(false);
    shape["quota"] = json!({
        "state": "unreachable",
        "budget": null,
        "reason": "quota endpoint unreachable: the subscription key file is missing"
    });
    let fake = Fake::with(vec![Ok(shape)]);
    let runtime = settings_runtime(fake);
    assert_eq!(
        shown(&runtime, "route-status"),
        "Disabled · subscription · rules"
    );
    assert_eq!(shown(&runtime, "route-quota"), "Quota · unreachable");
    assert_eq!(
        shown(&runtime, "route-quota-reason"),
        "quota endpoint unreachable: the subscription key file is missing"
    );
    assert_eq!(
        element(&runtime, "route-quota-reason").unwrap().text_color,
        Some(theme::muted())
    );
}

#[test]
fn settings_route_section_reports_a_failed_or_malformed_read_honestly() {
    let failed = Fake::with(vec![Err(
        "quota read refused: the key file is missing".into()
    )]);
    let runtime = settings_runtime(failed);
    let error = element(&runtime, "route-error").expect("the failure is shown");
    assert_eq!(
        error.text.as_deref(),
        Some("quota read refused: the key file is missing")
    );
    assert_eq!(error.role, "alert");
    assert_eq!(error.text_color, Some(theme::danger()));
    assert!(element(&runtime, "route-status").is_none());

    let malformed = Fake::with(vec![Ok(json!({"route": "not an object", "quota": {}}))]);
    let runtime = settings_runtime(malformed);
    let error = element(&runtime, "route-error").expect("the malformed shape is named");
    assert_eq!(
        error.text.as_deref(),
        Some("The route read has no route object.")
    );
    assert!(element(&runtime, "route-status").is_none());
}

#[test]
fn route_reading_parses_what_is_certain() {
    let reading = RouteReading::from_json(&demo::route_view_fixture()).unwrap();
    assert!(reading.enabled);
    assert_eq!(reading.mode, "subscription");
    assert_eq!(reading.backend, "rules");
    assert_eq!(reading.models, 1);
    assert_eq!(reading.provider.as_deref(), Some("synthetic"));
    assert_eq!(reading.key.as_deref(), Some("present"));
    assert_eq!(reading.quota.state, "ok");
    assert_eq!(reading.quota.usage_pct, Some(12.3));
    assert_eq!(reading.quota.reason, None);
    for (bad, expected) in [
        (json!(null), "not an object"),
        (json!({"quota": {}}), "no route object"),
        (json!({"route": {}, "quota": {}}), "no enabled flag"),
        (json!({"route": {"enabled": true}, "quota": {}}), "no mode"),
        (
            json!({"route": {"enabled": true, "mode": "subscription"}, "quota": {}}),
            "no backend",
        ),
        (
            json!({"route": {"enabled": true, "mode": "subscription", "backend": "rules"}}),
            "no quota",
        ),
        (
            json!({"route": {"enabled": true, "mode": "subscription", "backend": "rules"}, "quota": {}}),
            "no state",
        ),
    ] {
        let error = RouteReading::from_json(&bad).expect_err("malformed route reads are rejected");
        assert!(error.contains(expected), "{error:?} names {expected:?}");
    }
}

#[test]
fn unix_backend_reads_config_route_and_keeps_the_daemons_error() {
    let path = std::env::temp_dir().join(format!("monkey-route-view-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let shape = demo::route_view_fixture();
    let body = shape.to_string();
    let server = std::thread::spawn(move || {
        for (reply_status, reply_body) in [
            ("200 OK", body),
            (
                "503 Service Unavailable",
                r#"{"error":"quota read is unavailable"}"#.to_string(),
            ),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with("GET /config/route "), "{request}");
            write!(
                socket,
                "HTTP/1.1 {reply_status}\r\nContent-Length: {}\r\n\r\n{reply_body}",
                reply_body.len()
            )
            .unwrap();
        }
    });
    let backend = UnixBackend::new(&path, None);
    let value = backend.route_view().unwrap();
    assert_eq!(value["route"]["enabled"], json!(true));
    let error = backend.route_view().expect_err("a refusal is an error");
    assert_eq!(error, "quota read is unavailable");
    server.join().unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn dispatch_route_parse_ignores_absent_and_malformed_records() {
    assert_eq!(WorkRoute::from_json(&json!(null)), None);
    assert_eq!(WorkRoute::from_json(&json!({})), None);
    assert_eq!(
        WorkRoute::from_json(&json!({"model": "m", "reason": "why"})),
        None
    );
    let parsed = WorkRoute::from_json(&json!({
        "model": "m",
        "reason": "why",
        "backend": "jev",
        "degraded": "quota_unknown"
    }))
    .unwrap();
    assert_eq!(parsed.backend, "jev");
    assert_eq!(parsed.line(), "m · why · degraded (quota_unknown)");
}
