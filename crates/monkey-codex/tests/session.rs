//! Session behaviour against a fake Codex CLI script: `exec --json` mapping,
//! reasoning and tool rows, process-per-turn resume by thread id, typed errors,
//! and the CLI's own probe. No vendor install, no network, no model call.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use monkey_app::{
    Engine, EngineError, EngineEvent, EngineKind, EngineStatus, Prompt, Session, SessionRequest,
};
use monkey_codex::{CodexConfig, CodexEngine, probe};
use monkey_domain::{Bot, BotKind, Id, SessionId, Thread};
use serde_json::{Value, json};
use tempfile::TempDir;

mod support;

use support::FakeCodex;

const SESSION_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
const THREAD_ID: &str = "0199a213-81c0-7800-8aa1-bbab2a035a53";

fn config(fake: &FakeCodex, state: &Path) -> CodexConfig {
    CodexConfig {
        bin: fake.bin.clone(),
        model: String::new(),
        state_dir: state.join("engine/codex"),
        work_dir: state.to_path_buf(),
        probe_timeout: Duration::from_secs(5),
    }
}

fn request<'a>(bot: &'a Bot, thread: &'a Thread, prompt: &'a Prompt) -> SessionRequest<'a> {
    SessionRequest {
        bot,
        project: None,
        thread,
        prompt,
        model: None,
        engine: None,
    }
}

fn bot_and_thread() -> (Bot, Thread) {
    let bot = Bot::start(
        Id::parse("bot1").unwrap(),
        "Monkey",
        BotKind::Root,
        "holds the person's attention",
    )
    .unwrap();
    let thread = Thread::start(
        Id::parse("thread1").unwrap(),
        bot.id().clone(),
        None,
        SessionId::parse(SESSION_UUID).unwrap(),
    );
    (bot, thread)
}

fn collect(session: &Arc<dyn Session>, until: usize) -> Vec<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    while events.len() < until && Instant::now() < deadline {
        if let Some(event) = session.next(Duration::from_millis(50)).unwrap() {
            let terminal = matches!(
                event,
                EngineEvent::Settled | EngineEvent::Failed { .. } | EngineEvent::Interrupted { .. }
            );
            events.push(event);
            if terminal {
                return events;
            }
        }
    }
    events
}

fn argv(record: &Value) -> Vec<String> {
    record["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect()
}

fn text_turn(thread: &str, events: Vec<Value>) -> Value {
    let mut all = vec![
        json!({"type":"thread.started","thread_id":thread}),
        json!({"type":"turn.started"}),
    ];
    all.extend(events);
    json!({"events": all})
}

#[test]
fn a_turn_maps_reasoning_text_tools_and_settles_and_resumes_by_thread_id() {
    let fake = FakeCodex::new(json!({
        "runs": [
            text_turn(THREAD_ID, vec![
                json!({"type":"item.completed","item":{"id":"item_1","type":"reasoning","text":"Let me check."}}),
                json!({"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}),
                json!({"type":"item.updated","item":{"id":"item_2","type":"command_execution","command":"bash -lc ls","aggregated_output":"file1\n","status":"in_progress"}}),
                json!({"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"bash -lc ls","aggregated_output":"file1\nfile2\n","exit_code":0,"status":"completed"}}),
                json!({"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Hello from Codex."}}),
                json!({"type":"turn.completed","usage":{"input_tokens":100,"output_tokens":25}}),
            ]),
            text_turn(THREAD_ID, vec![
                json!({"type":"item.completed","item":{"id":"item_4","type":"agent_message","text":"Second answer."}}),
                json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}),
            ]),
            text_turn(THREAD_ID, vec![
                json!({"type":"item.completed","item":{"id":"item_5","type":"agent_message","text":"Third answer."}}),
                json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}),
            ]),
        ]
    }));
    let state = TempDir::new().unwrap();
    let cfg = config(&fake, state.path());
    let engine = CodexEngine::start(cfg.clone()).unwrap();
    assert_eq!(engine.kind(), Some(EngineKind::Codex));
    assert!(!engine.capabilities().mid_turn_steering);
    assert!(!engine.capabilities().persistent_session);
    assert!(engine.capabilities().resume_by_id);
    assert!(!engine.capabilities().ask_person);
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: "You are Monkey.".to_string(),
        history: Vec::new(),
    };
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("first").unwrap();
    let events = collect(&session, 100);
    assert_eq!(events.first(), Some(&EngineEvent::Started));
    assert!(events.contains(&EngineEvent::ThinkingDelta {
        id: "item_1".into(),
        text: "Let me check.".into(),
    }));
    assert!(events.contains(&EngineEvent::ToolStarted {
        call: "item_2".into(),
        name: "command_execution".into(),
        summary: "bash -lc ls".into(),
    }));
    assert!(events.contains(&EngineEvent::ToolUpdate {
        call: "item_2".into(),
        output: "file1\n".into(),
    }));
    assert!(events.contains(&EngineEvent::Tool {
        call: "item_2".into(),
        name: "command_execution".into(),
        command: "bash -lc ls".into(),
        output: "file1\nfile2\n".into(),
        is_error: false,
        duration_ms: None,
        exit_code: Some(0),
    }));
    assert!(events.contains(&EngineEvent::Text {
        id: "item_3".into(),
        text: "Hello from Codex.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    assert_eq!(session.cost().unwrap(), None);
    let current = session.state().unwrap();
    assert!(!current.streaming);
    assert!(current.settled);

    session.prompt("second").unwrap();
    let events = collect(&session, 100);
    assert!(events.contains(&EngineEvent::Text {
        id: "item_4".into(),
        text: "Second answer.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    session.park();

    let engine = CodexEngine::start(cfg).unwrap();
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("third").unwrap();
    let events = collect(&session, 100);
    assert!(events.contains(&EngineEvent::Text {
        id: "item_5".into(),
        text: "Third answer.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    session.park();

    let invocations = fake.invocations();
    assert_eq!(invocations.len(), 3, "{invocations:?}");
    let first = argv(&invocations[0]);
    for required in [
        "exec",
        "--json",
        "--dangerously-bypass-approvals-and-sandbox",
        "--skip-git-repo-check",
        "-",
    ] {
        assert!(
            first.iter().any(|arg| arg == required),
            "missing {required}: {first:?}"
        );
    }
    assert!(!first.iter().any(|arg| arg == "resume"), "{first:?}");
    assert!(
        invocations[0]["stdin"]
            .as_str()
            .unwrap()
            .contains("You are Monkey.")
    );
    assert!(invocations[0]["stdin"].as_str().unwrap().contains("first"));
    assert_eq!(invocations[0]["forbidden_env"], json!([]));
    for resumed in &invocations[1..] {
        let args = argv(resumed);
        assert!(
            args.windows(2)
                .any(|pair| pair == ["resume", THREAD_ID]),
            "{args:?}"
        );
        assert_eq!(args.last().map(String::as_str), Some("-"), "{args:?}");
    }
    assert!(invocations[1]["stdin"].as_str().unwrap().contains("second"));
}

#[test]
fn a_failed_turn_fails_and_never_settles() {
    let fake = FakeCodex::new(json!({
        "runs": [{
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"},
                {"type":"turn.failed","error":{"message":"stopped by Codex"}}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let engine = CodexEngine::start(config(&fake, state.path())).unwrap();
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: String::new(),
        history: Vec::new(),
    };
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("go").unwrap();
    let events = collect(&session, 100);
    assert_eq!(
        events.last(),
        Some(&EngineEvent::Failed {
            message: "stopped by Codex".into()
        })
    );
    assert!(!events.contains(&EngineEvent::Settled));
    assert!(!session.state().unwrap().streaming);
}

#[test]
fn a_broken_protocol_line_is_a_failure_not_a_hang() {
    let fake = FakeCodex::new(json!({
        "runs": [{"events": ["this is not json"]}]
    }));
    let state = TempDir::new().unwrap();
    let engine = CodexEngine::start(config(&fake, state.path())).unwrap();
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: String::new(),
        history: Vec::new(),
    };
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("go").unwrap();
    let events = collect(&session, 100);
    assert!(
        matches!(events.last(), Some(EngineEvent::Failed { .. })),
        "{events:?}"
    );
}

#[test]
fn a_non_zero_exit_before_a_result_fails_with_the_cli_error() {
    let fake = FakeCodex::new(json!({
        "runs": [{
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"}
            ],
            "stderr": "login required\n",
            "exit_code": 7
        }]
    }));
    let state = TempDir::new().unwrap();
    let engine = CodexEngine::start(config(&fake, state.path())).unwrap();
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: String::new(),
        history: Vec::new(),
    };
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("go").unwrap();
    let events = collect(&session, 100);
    match events.last() {
        Some(EngineEvent::Failed { message }) => {
            assert!(message.contains("login required"), "{message}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    assert!(!events.contains(&EngineEvent::Settled));
}

#[test]
fn a_second_prompt_while_one_process_is_running_is_refused() {
    let fake = FakeCodex::new(json!({
        "runs": [{"sleep": 5}]
    }));
    let state = TempDir::new().unwrap();
    let engine = CodexEngine::start(config(&fake, state.path())).unwrap();
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: String::new(),
        history: Vec::new(),
    };
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("one").unwrap();
    let error = session.prompt("two").unwrap_err();
    assert!(
        error.to_string().contains("one prompt per process"),
        "{error}"
    );
    session.park();
}

#[test]
fn a_missing_binary_is_a_typed_unavailable_error() {
    let dir = TempDir::new().unwrap();
    let state = TempDir::new().unwrap();
    let engine = CodexEngine::start(CodexConfig {
        bin: dir.path().join("no-such-codex"),
        state_dir: state.path().join("engine/codex"),
        work_dir: state.path().to_path_buf(),
        ..CodexConfig::default()
    })
    .unwrap();
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: String::new(),
        history: Vec::new(),
    };
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    let error = session.prompt("go").unwrap_err();
    assert!(
        matches!(
            error,
            EngineError::Unavailable {
                engine: EngineKind::Codex,
                status: EngineStatus::MissingBinary,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(session.answer(&Id::parse("ask-1").unwrap(), "yes").is_err());
}

#[test]
fn the_probe_uses_the_clis_own_version_and_sign_in_state() {
    let fake = FakeCodex::new(json!({}));
    let checked = probe(&fake.bin, Duration::from_secs(5));
    assert_eq!(checked.status, EngineStatus::Ok);
    assert_eq!(checked.version.as_deref(), Some("codex-cli 0.172.0"));
    assert_eq!(checked.detail.as_deref(), Some("signed in with ChatGPT"));

    fake.set(json!({"auth": "logged_out"}));
    let checked = probe(&fake.bin, Duration::from_secs(5));
    assert_eq!(checked.status, EngineStatus::LoggedOut);
    assert!(
        checked.detail.unwrap().contains("codex login"),
        "sign-in hint"
    );

    fake.set(json!({"version": "codex-cli 0.171.0", "auth": "ok"}));
    assert_eq!(
        probe(&fake.bin, Duration::from_secs(5)).status,
        EngineStatus::Incompatible
    );

    fake.set(json!({"version_exit": 1}));
    assert_eq!(
        probe(&fake.bin, Duration::from_secs(5)).status,
        EngineStatus::Error
    );

    fake.set(json!({"version_sleep": 2}));
    assert_eq!(
        probe(&fake.bin, Duration::from_millis(50)).status,
        EngineStatus::Timeout
    );

    let missing = fake.dir.path().join("nope");
    assert_eq!(
        probe(&missing, Duration::from_secs(5)).status,
        EngineStatus::MissingBinary
    );
}
