//! Engine choice in the window: the onboarding and Settings picker, typed availability
//! states and refusals, capability-gated controls, and the wire seams the window reads.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::engine::{EngineConfig, EngineStatus};
use monkey::onboarding::{Action, Failure, Step};
use monkey::state::{
    AskResolution, AskView, Backend, BotKind, BotView, CaptainView, ConversationDispatch,
    ConversationResult, EntryView, Link, LiveReply, Page, PartView, ProjectView,
    Snapshot, State, ThreadLive, ThreadView, ToolOutput, TurnState,
};
use rune::{Env, Runtime};
use serde_json::{Value, json};

struct Fake {
    bootstrap: Value,
    config: Value,
    snapshot: Mutex<Snapshot>,
    actions: Mutex<Vec<Action>>,
    selection: Mutex<Result<Value, Failure>>,
    sent: Mutex<Vec<String>>,
    send_error: Mutex<Option<String>>,
    answers: Mutex<Vec<(String, Option<String>, bool)>>,
}

impl Fake {
    fn configured(config: Value, snapshot: Snapshot) -> Fake {
        Fake {
            bootstrap: json!({"state":"configured","step":null}),
            config,
            snapshot: Mutex::new(snapshot),
            actions: Mutex::new(Vec::new()),
            selection: Mutex::new(Ok(json!({}))),
            sent: Mutex::new(Vec::new()),
            send_error: Mutex::new(None),
            answers: Mutex::new(Vec::new()),
        }
    }

    fn onboarding(config: Value, selection: Value) -> Fake {
        Fake {
            bootstrap: json!({"state":"unconfigured","step":"engine"}),
            config,
            snapshot: Mutex::new(Snapshot::default()),
            actions: Mutex::new(Vec::new()),
            selection: Mutex::new(Ok(selection)),
            sent: Mutex::new(Vec::new()),
            send_error: Mutex::new(None),
            answers: Mutex::new(Vec::new()),
        }
    }
}

impl Backend for Fake {
    fn setup_bootstrap(&self) -> Result<(Value, Value), Failure> {
        Ok((self.bootstrap.clone(), self.config.clone()))
    }
    fn setup_action(&self, action: &Action) -> Result<Value, Failure> {
        self.actions.lock().unwrap().push(action.clone());
        if matches!(action, Action::SelectEngine { .. } | Action::SelectBootstrapEngine { .. }) {
            return self.selection.lock().unwrap().clone();
        }
        Ok(self.config.clone())
    }
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().unwrap().clone())
    }
    fn poll_live(&self, fetch_asks: bool) -> Result<LiveReply, String> {
        let snapshot = self.snapshot.lock().unwrap().clone();
        let threads = snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .map(|thread| ThreadLive {
                thread: thread.id.clone(),
                status: thread.live.state,
                open_asks: snapshot.asks.iter().filter(|ask| {
                    ask.thread == thread.id && ask.resolution == AskResolution::Open
                }).count(),
                entry: thread.live.entry.clone(),
                streaming: thread.live.streaming,
                settled: thread.live.settled,
                text: thread.live.text.clone(),
                thinking: thread.live.thinking.clone(),
                tools: thread.live.tools.clone(),
                context_percent: thread.live.context_percent,
                queued: thread.live.queued,
                works: thread.live.works.clone(),
                dispatches: Some(thread.live.dispatches.values().cloned().collect()),
                started_at: thread.live.started_at,
                unread: None,
                thinking_blocks: Vec::new(),
            })
            .collect();
        let captains = snapshot
            .captains
            .iter()
            .map(|captain| (captain.id.clone(), captain.turn))
            .collect();
        Ok(LiveReply {
            threads,
            captains,
            asks: fetch_asks.then_some(snapshot.asks),
        })
    }
    fn send(&self, text: &str) -> Result<(), String> {
        if let Some(error) = self.send_error.lock().unwrap().clone() {
            return Err(error);
        }
        self.sent.lock().unwrap().push(text.to_string());
        Ok(())
    }
    fn set_issue_status(&self, _project: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        self.answers.lock().unwrap().push((
            ask.to_string(),
            answer.map(str::to_string),
            decline,
        ));
        if let Ok(mut snapshot) = self.snapshot.lock()
            && let Some(found) = snapshot.asks.iter_mut().find(|known| known.id == ask)
        {
            found.resolution = AskResolution::Answered {
                answer: answer
                    .unwrap_or(if decline { "Decline" } else { "" })
                    .to_string(),
                at: "10:14".into(),
            };
        }
        Ok(())
    }
    fn tool_output(&self, _: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }
}

fn capabilities(
    mid_turn_steering: bool,
    ask_person: bool,
    subagents: bool,
    host_tools: bool,
) -> Value {
    json!({
        "persistent_session": true,
        "resume_by_id": true,
        "mid_turn_steering": mid_turn_steering,
        "thinking_stream": true,
        "tool_events": true,
        "ask_person": ask_person,
        "subagents": subagents,
        "worktree_fan_out": subagents,
        "host_tools": host_tools
    })
}

fn engine_entry(
    kind: &str,
    label: &str,
    status: &str,
    model_required: bool,
    detail: Option<&str>,
    version: Option<&str>,
    caps: Value,
) -> Value {
    let (install_hint, sign_in_hint) = match kind {
        "omp" => (
            "Install omp 19.6.1 and make `omp` available (`$MONKEY_OMP` or PATH).",
            "Configure a model key with `monkeyd config key` and models.yml in the agent directory.",
        ),
        "claude-code" => (
            "Install Claude Code so `claude` is on PATH (`$MONKEY_CLAUDE` overrides it).",
            "Run `claude auth login`; Monkey uses the CLI's own sign-in and never stores a key.",
        ),
        "codex" => (
            "Install the Codex CLI so `codex` is on PATH (`$MONKEY_CODEX` overrides it).",
            "Run `codex login`; Monkey uses the CLI's own sign-in and never stores a key.",
        ),
        _ => (
            "Install Grok Build so `grok` is on PATH (`$MONKEY_GROK` overrides it).",
            "Run `grok login`; Monkey uses the CLI's own sign-in and never stores a key.",
        ),
    };
    json!({
        "kind": kind,
        "label": label,
        "bin": format!("/usr/bin/{kind}"),
        "status": status,
        "detail": detail,
        "version": version,
        "install_hint": install_hint,
        "sign_in_hint": sign_in_hint,
        "model_required": model_required,
        "capabilities": caps
    })
}

fn engines(omp_status: &str, claude_status: &str, claude_detail: Option<&str>) -> Vec<Value> {
    vec![
        engine_entry(
            "omp", "omp", omp_status, true, None,
            (omp_status == "ok").then_some("omp/19.6.1"),
            capabilities(true, true, true, true),
        ),
        engine_entry(
            "claude-code", "Claude Code", claude_status, false, claude_detail,
            None,
            capabilities(true, false, false, false),
        ),
        engine_entry(
            "codex", "Codex CLI", "logged_out", false, Some("run `codex login`"),
            None,
            capabilities(false, false, false, false),
        ),
        engine_entry(
            "grok-build", "Grok Build", "not_supported", false,
            Some("Monkey's Grok Build adapter has not shipped yet."),
            None,
            capabilities(false, false, false, false),
        ),
    ]
}

fn config(
    step: &str,
    kind: &str,
    status: &str,
    detail: Option<&str>,
    claude_status: &str,
    claude_detail: Option<&str>,
    caps: Value,
) -> Value {
    let (state, step_value) = if step.is_empty() {
        ("configured", Value::Null)
    } else {
        ("unconfigured", json!(step))
    };
    json!({
        "bootstrap": {"state": state, "step": step_value},
        "engine": {
            "kind": kind,
            "label": match kind { "omp" => "omp", "claude-code" => "Claude Code", "codex" => "Codex CLI", _ => "Grok Build" },
            "status": status,
            "detail": detail,
            "version": null,
            "capabilities": caps,
            "engines": engines("ok", claude_status, claude_detail),
            "model": "monkey/text",
            "base_url": "http://localhost/v1",
            "base_url_status": "set",
            "context_window": 32768,
            "max_output_tokens": 4096,
            "limits_status": "set",
            "omp": {"bin": "/opt/omp", "expected_version": "19.6.1", "status": "ok"},
            "key": {"path": "/state/text.key", "set": true, "usable": true}
        },
        "image": {
            "base_url": "http://localhost/image", "model": "image",
            "key": {"path": "/state/image.key", "set": true, "usable": true}
        }
    })
}

fn cli_config(step: &str, kind: &str, status: &str, detail: Option<&str>) -> Value {
    let caps = if kind == "claude-code" {
        capabilities(true, false, false, false)
    } else {
        capabilities(false, false, false, false)
    };
    config(step, kind, status, detail, status, detail, caps)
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

fn runtime(mut state: State, ready: impl Fn(&State) -> bool) -> Runtime<State> {
    state.start_bootstrap();
    wait_for(&mut state, ready);
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    runtime.frame(0.0);
}

fn texts(runtime: &Runtime<State>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect()
}

fn shown(runtime: &Runtime<State>) -> String {
    texts(runtime).join("\n")
}

fn has_key(runtime: &Runtime<State>, key: &str) -> bool {
    runtime
        .elements()
        .iter()
        .filter(|element| !element.exiting)
        .any(|element| element.key.as_deref() == Some(key))
}

#[test]
fn onboarding_picker_lists_every_engine_with_typed_states_and_never_writes_on_choose() {
    let initial = config(
        "engine", "omp", "ok", None,
        "missing_binary", Some("claude was not found on PATH"),
        capabilities(true, true, true, true),
    );
    let unavailable = cli_config("engine", "claude-code", "missing_binary", Some("claude was not found on PATH"));
    let fake = Arc::new(Fake::onboarding(initial, unavailable));
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.setup.is_some()
    });
    let page = shown(&rt);
    assert!(page.contains("Choose your engine"), "{page}");
    for label in ["omp", "Claude Code", "Codex CLI", "Grok Build"] {
        assert!(page.contains(label), "missing {label}: {page}");
    }
    assert!(page.contains("Ready"), "{page}");
    assert!(page.contains("Not installed"), "{page}");
    assert!(page.contains("Signed out"), "{page}");
    assert!(page.contains("Not supported yet"), "{page}");
    assert!(page.contains("Install Claude Code so `claude` is on PATH"), "{page}");
    assert!(page.contains("Run `claude auth login`; Monkey uses the CLI's own sign-in"), "{page}");
    assert!(page.contains("Install Grok Build so `grok` is on PATH"), "{page}");
    assert!(page.contains("Run `grok login`; Monkey uses the CLI's own sign-in"), "{page}");
    assert!(has_key(&rt, "setup-engine-omp-mark"), "omp is the selected default");
    assert!(has_key(&rt, "setup-url"), "the omp endpoint form is visible for omp");
    assert!(fake.actions.lock().unwrap().is_empty(), "opening writes nothing");

    click(&mut rt, "setup-engine-claude-code");
    assert_eq!(rt.state.setup.as_ref().unwrap().selected_kind.as_deref(), Some("claude-code"));
    assert!(!has_key(&rt, "setup-url"), "a CLI engine has no omp endpoint form");
    assert!(!has_key(&rt, "setup-test"), "Test connection is endpoint-only");
    assert!(has_key(&rt, "setup-engine-note"), "the CLI's own sign-in is explained");
    assert!(shown(&rt).contains("Check again"), "an unavailable CLI rechecks on save");
    assert!(fake.actions.lock().unwrap().is_empty(), "choosing a row still writes nothing");

    click(&mut rt, "setup-save");
    wait_for(&mut rt.state, |s| {
        s.setup.as_ref().is_some_and(|flow| !flow.busy && flow.engine_config.kind.as_deref() == Some("claude-code"))
    });
    click(&mut rt, "setup-engine-claude-code");
    assert_eq!(
        fake.actions.lock().unwrap().as_slice(),
        [Action::SelectBootstrapEngine { kind: "claude-code".into(), model: None }]
    );
    let flow = rt.state.setup.as_ref().unwrap();
    assert_eq!(flow.step, Step::Engine, "unavailable never advances or falls back to omp");
    assert_eq!(flow.engine_config.status, EngineStatus::MissingBinary);
    assert_eq!(flow.selected_kind.as_deref(), Some("claude-code"));
    assert!(!has_key(&rt, "setup-url"));
    let page = shown(&rt);
    assert!(page.contains("Not installed"), "{page}");
    assert!(page.contains("Install Claude Code so `claude` is on PATH"), "{page}");
}

#[test]
fn onboarding_ready_cli_advances_to_the_next_step() {
    let initial = config(
        "engine", "omp", "ok", None,
        "missing_binary", Some("claude was not found on PATH"),
        capabilities(true, true, true, true),
    );
    let ready = cli_config("image", "claude-code", "ok", Some("signed in with claude.ai"));
    let fake = Arc::new(Fake::onboarding(initial, ready));
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.setup.is_some()
    });
    click(&mut rt, "setup-engine-claude-code");
    click(&mut rt, "setup-save");
    wait_for(&mut rt.state, |s| {
        s.setup.as_ref().is_some_and(|flow| flow.step == Step::Image && !flow.busy)
    });
    click(&mut rt, "setup-url");
    assert!(shown(&rt).contains("Set up images"), "{}", shown(&rt));
    assert_eq!(
        fake.actions.lock().unwrap().as_slice(),
        [Action::SelectBootstrapEngine { kind: "claude-code".into(), model: None }]
    );
}

#[test]
fn onboarding_legacy_null_kind_highlights_no_invented_engine() {
    let mut legacy = config(
        "engine", "omp", "ok", None,
        "missing_binary", Some("claude was not found on PATH"),
        capabilities(true, true, true, true),
    );
    legacy["engine"]["kind"] = Value::Null;
    legacy["engine"]["label"] = Value::Null;
    legacy["engine"]["status"] = json!("unconfigured");
    legacy["engine"]["base_url_status"] = json!("set");
    let fake = Arc::new(Fake::onboarding(legacy, cli_config("engine", "claude-code", "missing_binary", None)));
    let rt = runtime(State::new(Link::new(fake)), |s| {
        !s.setup_loading && s.setup.is_some()
    });
    assert!(has_key(&rt, "setup-engine-options"));
    assert!(!has_key(&rt, "setup-engine-omp-mark"), "no engine is selected for a legacy endpoint");
    assert!(has_key(&rt, "setup-url"), "the legacy endpoint form is visible");
}

fn settings_snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "p1".into(),
            name: "demo".into(),
            roots: vec!["/home/person/demo".into()],
        }),
        bots: Vec::new(),
        home: Default::default(),
        home_works: Vec::new(),
        project_names: vec![("p1".into(), "demo".into())],
        captains: Vec::new(),
        plan: None,
        issues: Vec::new(),
        asks: Vec::new(),
        unread: Default::default(),
    }
}

#[test]
fn settings_picker_saves_typed_state_and_keeps_a_refusal_typed() {
    let initial = cli_config("", "omp", "ok", None);
    let fake = Arc::new(Fake::configured(initial, settings_snapshot()));
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.engine.engines.len() == 4 && s.snapshot.project.is_some()
    });
    rt.state.open_settings();
    rt.frame(0.0);
    click(&mut rt, "titlebar-bots");
    rt.frame(0.0);
    assert_eq!(rt.state.page, Page::Settings);
    assert!(has_key(&rt, "settings-engine-omp-mark"), "the current engine is marked");
    let page = shown(&rt);
    assert!(page.contains("Claude Code"), "{page}");
    assert!(page.contains("Not supported yet"), "{page}");

    *fake.selection.lock().unwrap() = Err(Failure {
        field: None,
        reason: "active_turn".into(),
    });
    click(&mut rt, "settings-engine-claude-code");
    wait_for(&mut rt.state, |s| s.engine_busy.is_none() && s.engine_error.is_some());
    click(&mut rt, "titlebar-bots");
    assert_eq!(rt.state.engine.kind.as_deref(), Some("omp"), "a refused selection changes nothing");
    assert!(shown(&rt).contains("Wait for the active turn to finish before changing the engine."));

    let logged_out = cli_config(
        "",
        "codex",
        "logged_out",
        Some("Codex is not signed in; run `codex login`"),
    );
    *fake.selection.lock().unwrap() = Ok(logged_out);
    click(&mut rt, "settings-engine-codex");
    wait_for(&mut rt.state, |s| s.engine_busy.is_none() && s.engine.kind.as_deref() == Some("codex"));
    click(&mut rt, "titlebar-bots");
    assert!(rt.state.engine_error.is_none());
    assert_eq!(rt.state.engine.status, EngineStatus::LoggedOut);
    assert!(has_key(&rt, "settings-engine-codex-mark"));
    let page = shown(&rt);
    assert!(page.contains("Signed out"), "{page}");
    assert!(page.contains("Run `codex login`"), "{page}");
    assert!(page.contains("Codex is not signed in; run `codex login`"), "{page}");
    *fake.selection.lock().unwrap() = Err(Failure {
        field: Some("model".into()),
        reason: "required".into(),
    });
    click(&mut rt, "settings-engine-omp");
    wait_for(&mut rt.state, |s| s.engine_busy.is_none() && s.engine_error.is_some());
    click(&mut rt, "titlebar-bots");
    assert_eq!(rt.state.engine.kind.as_deref(), Some("codex"), "the refusal keeps the saved kind");
    assert!(shown(&rt).contains("omp needs a model endpoint. Run setup again to enter it."));
    let actions = fake.actions.lock().unwrap();
    assert!(matches!(
        actions.as_slice(),
        [
            Action::SelectEngine { kind: first, model: None },
            Action::SelectEngine { kind: second, model: None },
            Action::SelectEngine { kind: third, model: None }
        ] if first == "claude-code" && second == "codex" && third == "omp"
    ), "a CLI model override is never carried into omp: {actions:?}");
}

fn gating_snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "p1".into(),
            name: "demo".into(),
            roots: vec!["/home/person/demo".into()],
        }),
        bots: vec![BotView {
            id: "c1".into(),
            name: "Monkey".into(),
            kind: BotKind::Root,
            thread: Some("t1".into()),
            ..Default::default()
        }],
        home: Default::default(),
        home_works: Vec::new(),
        project_names: vec![("p1".into(), "demo".into())],
        captains: vec![CaptainView {
            id: "c1".into(),
            name: "Monkey".into(),
            turn: TurnState::Working,
            threads: vec![ThreadView {
                id: "t1".into(),
                title: "work".into(),
                entries: vec![EntryView {
                    id: "e1".into(),
                    role: "captain".into(),
                    parts: vec![
                        PartView::Text("The answer is coming.".into()),
                        PartView::Crew {
                            name: "PyLines".into(),
                            line: "parked at 04:12".into(),
                        },
                        PartView::Tool {
                            call: "call-1".into(),
                            name: "monkey.dispatch".into(),
                            command: "monkey.dispatch {\"bot\":\"c2\"}".into(),
                            output: vec![r#"{"id":"d1","state":"queued"}"#.into()],
                            done: true,
                            exit_code: None, duration_ms: None,
                            status: None,
                        },
                    ],

                    route: None,
                    reply_to: None,
                    duration_ms: None,
                }],
                live: Default::default(),
            }],
        }],
        plan: None,
        issues: Vec::new(),
        asks: vec![AskView {
            id: "a1".into(),
            captain: "c1".into(),
            thread: "t1".into(),
            question: "Allow tool: bash".into(),
            detail: None,
            options: vec!["Approve".into(), "Deny".into()],
            approval: true,
            opened_at: "10:14".into(),
            resolution: AskResolution::Open,
            proposal: None,
        }],
        unread: Default::default(),
    }
}

fn set_gating_snapshot(snapshot: &mut Snapshot) {
    let thread = &mut snapshot.captains[0].threads[0];
    thread.live.state = TurnState::Working;
    thread.live.dispatches = BTreeMap::new();
    for (id, summary) in [("d1", "Dispatch one summary"), ("d2", "Daemon dispatch still shows")] {
        thread.live.dispatches.insert(
            id.to_string(),
            ConversationDispatch {
                id: id.into(),
                bot: "c1".into(),
                project: "p1".into(),
                state: "settled".into(),
                result: Some(ConversationResult {
                    summary: summary.into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
    }
}

#[test]
fn capability_flags_gate_steering_and_current_roster_but_not_transcript_history() {
    let mut snapshot = gating_snapshot();
    set_gating_snapshot(&mut snapshot);
    let restricted = cli_config("", "codex", "ok", None);
    let fake = Arc::new(Fake::configured(restricted, snapshot));
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.engine.engines.len() == 4 && s.snapshot.captains.len() == 1
    });
    rt.state.page = Page::Thread;
    rt.state.thread = "t1".into();
    click(&mut rt, "titlebar-bots");

    let page = shown(&rt);
    assert!(page.contains("PyLines · parked at 04:12"), "historical crew stays visible: {page}");
    assert!(!rt.state.running().iter().any(|row| row.contains("PyLines")), "current running roster is gated");
    assert!(!page.contains("monkey.dispatch {\"bot\":\"c2\"}"), "historical dispatch links to its record: {page}");
    assert_eq!(page.matches("Dispatch one summary").count(), 1, "attached dispatch is not duplicated: {page}");
    assert!(page.contains("Daemon dispatch still shows"), "daemon dispatches still draw: {page}");
    assert!(has_key(&rt, "ask-a1-options"), "a recorded ask stays answerable: {page}");
    assert!(page.contains("Approve"), "recorded ask options stay visible: {page}");
    assert!(!page.contains("This engine can't answer asks."), "{page}");
    assert!(
        rt.state.waiting().iter().any(|(kind, _)| *kind == "ask"),
        "a recorded ask still needs the person"
    );

    rt.state.draft = rune::TextEdit::new("hold on");
    click(&mut rt, "titlebar-bots");
    let page = shown(&rt);
    assert!(page.contains("This engine can't take messages mid-turn"), "{page}");
    click(&mut rt, "send");
    assert!(fake.sent.lock().unwrap().is_empty(), "mid-turn steering is gated off");
    assert_eq!(rt.state.draft.text, "hold on", "the draft is kept for when the turn ends");

    let permissive = json!({
        "kind": "claude-code", "label": "Claude Code", "status": "ok",
        "detail": null, "version": null,
        "capabilities": capabilities(true, true, true, true),
        "engines": engines("ok", "ok", Some("signed in with claude.ai")),
        "model": "monkey/text"
    });
    rt.state.engine = EngineConfig::from_config(&permissive);
    click(&mut rt, "titlebar-bots");
    let page = shown(&rt);
    assert!(page.contains("PyLines · parked at 04:12"), "the roster stays: {page}");
    assert!(page.contains("Dispatch one summary"), "the dispatch record stays: {page}");
    assert!(!page.contains("monkey.dispatch {\"bot\":\"c2\"}"), "the raw tool row stays replaced by the dispatch: {page}");
    assert!(has_key(&rt, "ask-a1-options"), "ask verbs exist when the engine can ask: {page}");
    assert!(page.contains("Approve"), "{page}");

    click(&mut rt, "send");
    wait_for(&mut rt.state, |_| !fake.sent.lock().unwrap().is_empty());
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["hold on"]);
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn switching_engines_keeps_historical_crew_and_dispatch_parts() {
    let mut snapshot = gating_snapshot();
    set_gating_snapshot(&mut snapshot);
    snapshot.captains[0].threads[0].entries.push(EntryView {
        id: "e2".into(),
        role: "captain".into(),
        parts: vec![PartView::Crew {
            name: "Atlas".into(),
            line: "reading diff".into(),
        }],

        route: None,
        reply_to: None,
        duration_ms: None,
    });
    let capable = config(
        "",
        "omp",
        "ok",
        None,
        "ok",
        Some("signed in with claude.ai"),
        capabilities(true, true, true, true),
    );
    let restricted = cli_config("", "codex", "ok", None);
    let fake = Arc::new(Fake::configured(capable.clone(), snapshot));
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.engine.engines.len() == 4 && s.snapshot.captains.len() == 1
    });
    rt.state.page = Page::Thread;
    rt.state.thread = "t1".into();
    click(&mut rt, "titlebar-bots");

    let before = shown(&rt);
    assert!(before.contains("PyLines · parked at 04:12"), "{before}");
    assert!(before.contains("Atlas · reading diff"), "a crew-only entry stays visible: {before}");
    assert!(before.contains("Dispatch one summary"), "{before}");
    assert_eq!(before.matches("Dispatch one summary").count(), 1, "{before}");
    assert!(!before.contains("monkey.dispatch {\"bot\":\"c2\"}"), "{before}");
    assert!(before.contains("Daemon dispatch still shows"), "{before}");

    rt.state.engine = EngineConfig::from_config(&restricted["engine"]);
    rt.frame(0.0);
    rt.frame(0.0);
    let restricted_page = shown(&rt);
    assert!(restricted_page.contains("PyLines · parked at 04:12"), "switching engines cannot hide crew history: {restricted_page}");
    assert!(restricted_page.contains("Atlas · reading diff"), "a crew-only historical entry survives: {restricted_page}");
    assert_eq!(
        restricted_page.matches("Dispatch one summary").count(),
        1,
        "the attached dispatch is not hidden, duplicated, or reverted to its raw tool row: {restricted_page}"
    );
    assert!(restricted_page.contains("Daemon dispatch still shows"), "{restricted_page}");
    assert!(!restricted_page.contains("monkey.dispatch {\"bot\":\"c2\"}"), "{restricted_page}");
    assert!(!restricted_page.contains(r#"{"id":"d1","state":"queued"}"#), "{restricted_page}");
    assert!(!rt.state.running().iter().any(|row| row.contains("PyLines")), "the current running roster stays gated");

    rt.state.engine = EngineConfig::from_config(&capable["engine"]);
    rt.frame(0.0);
    rt.frame(0.0);
    let switched_back = shown(&rt);
    assert!(switched_back.contains("PyLines · parked at 04:12"), "{switched_back}");
    assert!(switched_back.contains("Atlas · reading diff"), "{switched_back}");
    assert_eq!(switched_back.matches("Dispatch one summary").count(), 1, "{switched_back}");
    assert!(!switched_back.contains("monkey.dispatch {\"bot\":\"c2\"}"), "{switched_back}");
    assert!(rt.state.running().iter().any(|row| row.contains("PyLines")), "the current running roster returns with subagents");
}

#[test]
fn recorded_ask_remains_answerable_when_engine_lacks_ask_person() {
    let mut snapshot = gating_snapshot();
    snapshot.captains[0].turn = TurnState::Waiting;
    snapshot.captains[0].threads[0].live.state = TurnState::Waiting;
    let restricted = cli_config("", "codex", "ok", None);
    let fake = Arc::new(Fake::configured(restricted, snapshot));
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.engine.engines.len() == 4 && s.snapshot.asks.len() == 1
    });
    assert!(!rt.state.can_ask_person(), "this engine cannot raise new asks");
    rt.state.page = Page::Thread;
    rt.state.thread = "t1".into();
    click(&mut rt, "titlebar-bots");
    assert!(has_key(&rt, "ask-a1-options"));
    assert!(shown(&rt).contains("Approve"));
    assert!(rt.state.waiting().iter().any(|(kind, id)| *kind == "ask" && id == "a1"));

    rt.state.draft = rune::TextEdit::new("Approve");
    click(&mut rt, "titlebar-bots");
    click(&mut rt, "send");
    wait_for(&mut rt.state, |_| !fake.sent.lock().unwrap().is_empty());
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["Approve"]);

    click(&mut rt, "ask-a1-opt-0");
    wait_for(&mut rt.state, |state| {
        !fake.answers.lock().unwrap().is_empty()
            && state.snapshot.asks[0].resolution != AskResolution::Open
    });
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        [("a1".to_string(), Some("Approve".to_string()), false)]
    );
    assert_ne!(rt.state.snapshot.asks[0].resolution, AskResolution::Open);
}

#[test]
fn state_shows_the_daemons_unavailable_503_text_unchanged() {
    let config = cli_config("", "claude-code", "missing_binary", Some("claude was not found on PATH"));
    let mut snapshot = gating_snapshot();
    snapshot.asks.clear();
    snapshot.captains[0].threads[0].live.state = TurnState::Idle;
    snapshot.captains[0].turn = TurnState::Idle;
    let fake = Arc::new(Fake::configured(config, snapshot));
    let message = "claude-code is unavailable (missing_binary): claude was not found; install Claude Code";
    *fake.send_error.lock().unwrap() = Some(message.to_string());
    let mut rt = runtime(State::new(Link::new(fake.clone())), |s| {
        !s.setup_loading && s.engine.engines.len() == 4 && s.snapshot.captains.len() == 1
    });
    rt.state.page = Page::Thread;
    rt.state.thread = "t1".into();
    rt.state.draft = rune::TextEdit::new("hello");
    click(&mut rt, "titlebar-bots");
    click(&mut rt, "send");
    wait_for(&mut rt.state, |s| s.error.as_deref() == Some(message));
    click(&mut rt, "titlebar-bots");
    let page = shown(&rt);
    assert!(page.contains(message), "the daemon's typed 503 text is shown whole: {page}");
    assert!(!page.contains("Check that monkeyd is running, then try again."), "the message names its own next step: {page}");
}

#[test]
fn bootstrap_split_select_body_and_503_text_survive_the_client() {
    let path = std::env::temp_dir().join(format!("monkey-engine-wire-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let config_body = cli_config("engine", "claude-code", "missing_binary", Some("claude was not found on PATH")).to_string();
    let config_for_server = config_body.clone();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        // setup_bootstrap reads /bootstrap and /config as two separate routes.
        for (expected, body) in [
            ("GET /bootstrap ", r#"{"state":"unconfigured","step":"engine"}"#.to_string()),
            ("GET /config ", config_for_server.clone()),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with(expected), "{request}");
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            requests.push(request);
        }
        // Settings posts to /config/engine/kind; onboarding posts to /bootstrap/engine/kind.
        for (path, expected_body) in [
            ("POST /config/engine/kind ", r#"{"kind":"claude-code"}"#),
            ("POST /bootstrap/engine/kind ", r#"{"kind":"omp","model":"monkey/text"}"#),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with(path), "{request}");
            assert!(request.contains(expected_body), "{request}");
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                config_for_server.len(),
                config_for_server
            ).unwrap();
            requests.push(request);
        }
        // A turn on an unavailable engine answers 503 with the typed text, and the client
        // hands it back verbatim.
        let error = "claude-code is unavailable (missing_binary): claude was not found; install Claude Code";
        let body = json!({"error": error}).to_string();
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = String::new();
        socket.read_to_string(&mut request).unwrap();
        assert!(request.starts_with("POST /bots/root/threads/t1/messages "), "{request}");
        write!(socket, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        requests
    });

    let backend = monkey::client::UnixBackend::new(&path, None);
    let (bootstrap, config) = backend.setup_bootstrap().unwrap();
    assert_eq!(bootstrap["state"], "unconfigured");
    assert_eq!(bootstrap["step"], "engine");
    assert!(bootstrap.get("engine").is_none(), "bootstrap keeps its own two-field shape");
    assert_eq!(config["engine"]["kind"], "claude-code");

    let client = monkey::onboarding::Client::new(&path);
    assert_eq!(client.select_engine("claude-code", None).unwrap()["engine"]["kind"], "claude-code");
    assert_eq!(
        client.select_bootstrap_engine("omp", Some("monkey/text")).unwrap()["engine"]["kind"],
        "claude-code"
    );

    let error = backend.send_to_bot("root", Some("t1"), "hello").unwrap_err();
    assert_eq!(
        error,
        "claude-code is unavailable (missing_binary): claude was not found; install Claude Code"
    );
    server.join().unwrap();
    std::fs::remove_file(path).unwrap();
}
