//! Session behaviour against a fake Claude Code script: stream-json mapping,
//! thinking and tool rows, persistent turns, resume by id, typed errors, and
//! the CLI's own probe. No vendor install, no network, no model call.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use monkey_app::{
    Engine, EngineError, EngineEvent, EngineKind, EngineStatus, Prompt, Session, SessionRequest,
};
use monkey_claude::{ClaudeConfig, ClaudeEngine, probe};
use monkey_domain::{Bot, BotKind, Id, SessionId, Thread};
use serde_json::{Value, json};
use tempfile::TempDir;

mod support;

use support::FakeClaude;

const SESSION_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";

fn config(fake: &FakeClaude, state: &Path) -> ClaudeConfig {
    ClaudeConfig {
        bin: fake.bin.clone(),
        model: String::new(),
        state_dir: state.join("engine/claude"),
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

fn init_event(session: &str) -> Value {
    json!({"type":"system","subtype":"init","session_id":session,"model":"claude-sonnet-5"})
}

fn result_event(session: &str, text: &str, cost: f64) -> Value {
    json!({
        "type":"result","subtype":"success","is_error":false,"result":text,
        "session_id":session,"total_cost_usd":cost,
        "usage":{"input_tokens":10,"output_tokens":5}
    })
}

#[test]
fn a_session_maps_thinking_text_tools_and_cost_and_keeps_one_process() {
    let fake = FakeClaude::new(json!({
        "turns": [
            {
                "events": [
                    init_event(SESSION_UUID),
                    {"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[]}}},
                    {"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me "}}},
                    {"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"check."}}},
                    {"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Look"}}},
                    {"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ing."}}},
                    {"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[
                        {"type":"thinking","thinking":"Let me check."},
                        {"type":"text","text":"Looking."},
                        {"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls -la"}}
                    ]}},
                    {"type":"user","message":{"role":"user","content":[
                        {"type":"tool_result","tool_use_id":"toolu_1","content":"file1\nfile2","is_error":false}
                    ]}},
                    {"type":"assistant","message":{"id":"msg_2","role":"assistant","content":[{"type":"text","text":"All done."}]}},
                    result_event(SESSION_UUID, "All done.", 0.012)
                ]
            },
            {
                "events": [
                    init_event(SESSION_UUID),
                    {"type":"assistant","message":{"id":"msg_3","role":"assistant","content":[{"type":"text","text":"Second answer."}]}},
                    result_event(SESSION_UUID, "Second answer.", 0.02)
                ]
            }
        ]
    }));
    let state = TempDir::new().unwrap();
    let engine = ClaudeEngine::start(config(&fake, state.path())).unwrap();
    assert_eq!(engine.kind(), Some(EngineKind::ClaudeCode));
    assert!(!engine.capabilities().ask_person);
    assert!(engine.capabilities().thinking_stream);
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
        id: "msg_1".into(),
        text: "Let me ".into(),
    }));
    assert!(events.contains(&EngineEvent::TextDelta {
        id: "msg_1".into(),
        text: "Look".into(),
    }));
    assert!(events.contains(&EngineEvent::Text {
        id: "msg_1".into(),
        text: "Looking.".into(),
    }));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::ToolStarted { call, name, summary }
            if call == "toolu_1" && name == "Bash" && summary == "ls -la"
    )));
    assert!(events.contains(&EngineEvent::Tool {
        call: "toolu_1".into(),
        name: "Bash".into(),
        command: "ls -la".into(),
        output: "file1\nfile2".into(),
        is_error: false,
        duration_ms: None,
        exit_code: None,
    }));
    assert!(events.contains(&EngineEvent::Text {
        id: "msg_2".into(),
        text: "All done.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    assert!(!events.iter().any(|event| matches!(
        event,
        EngineEvent::ThinkingDelta { text, .. } if text == "Let me check."
    )));

    let cost = session.cost().unwrap().expect("cost from result");
    assert_eq!(cost.usd, 0.012);
    assert_eq!(cost.tokens, 15);
    let state = session.state().unwrap();
    assert!(!state.streaming);
    assert!(state.settled);

    session.prompt("second").unwrap();
    let events = collect(&session, 100);
    assert!(events.contains(&EngineEvent::Text {
        id: "msg_3".into(),
        text: "Second answer.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    assert_eq!(session.cost().unwrap().unwrap().usd, 0.02);

    let invocations: Vec<Value> = fake
        .records()
        .into_iter()
        .filter(|record| record.get("cwd").is_some())
        .collect();
    assert_eq!(
        invocations.len(),
        1,
        "one persistent process: {invocations:?}"
    );
    let argv: Vec<String> = invocations[0]["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    for required in [
        "-p",
        "--input-format",
        "--output-format",
        "--verbose",
        "--include-partial-messages",
        "--permission-mode",
        "bypassPermissions",
        "--permission-prompts",
        "none",
        "--session-id",
        SESSION_UUID,
        "--append-system-prompt",
        "You are Monkey.",
    ] {
        assert!(
            argv.iter().any(|arg| arg == required),
            "missing {required}: {argv:?}"
        );
    }
    assert!(!argv.iter().any(|arg| arg == "--bare"), "{argv:?}");
    assert!(
        !argv.iter().any(|arg| arg.starts_with("ANTHROPIC_API_KEY")),
        "{argv:?}"
    );
    let first_stdin = fake
        .records()
        .into_iter()
        .find(|record| record.get("stdin").is_some())
        .unwrap();
    assert_eq!(first_stdin["stdin"]["type"], "user");
    assert_eq!(first_stdin["stdin"]["message"]["role"], "user");
    assert_eq!(
        first_stdin["stdin"]["message"]["content"][0]["text"],
        "first"
    );
    session.park();
}

#[test]
fn a_resumed_thread_uses_resume_after_park_and_after_a_new_engine() {
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "events": [
                init_event(SESSION_UUID),
                {"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"ok"}]}},
                result_event(SESSION_UUID, "ok", 0.001)
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let cfg = config(&fake, state.path());
    let (bot, thread) = bot_and_thread();
    let prompt = Prompt {
        system: String::new(),
        history: Vec::new(),
    };
    {
        let engine = ClaudeEngine::start(cfg.clone()).unwrap();
        let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
        session.prompt("one").unwrap();
        assert_eq!(collect(&session, 100).last(), Some(&EngineEvent::Settled));
        session.park();
        session.prompt("two").unwrap();
        assert_eq!(collect(&session, 100).last(), Some(&EngineEvent::Settled));
        session.park();
    }
    let engine = ClaudeEngine::start(cfg).unwrap();
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("three").unwrap();
    assert_eq!(collect(&session, 100).last(), Some(&EngineEvent::Settled));
    session.park();

    let args: Vec<Vec<String>> = fake
        .records()
        .into_iter()
        .filter(|record| record.get("cwd").is_some())
        .map(|record| {
            record["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_string())
                .collect()
        })
        .collect();
    assert_eq!(args.len(), 3, "{args:?}");
    assert!(
        args[0]
            .windows(2)
            .any(|pair| pair == ["--session-id", SESSION_UUID])
    );
    assert!(!args[0].iter().any(|arg| arg == "--resume"));
    for resumed in &args[1..] {
        assert!(
            resumed
                .windows(2)
                .any(|pair| pair == ["--resume", SESSION_UUID]),
            "{resumed:?}"
        );
        assert!(!resumed.iter().any(|arg| arg == "--session-id"));
    }
}

#[test]
fn an_error_result_fails_the_turn_and_never_settles() {
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "events": [
                init_event(SESSION_UUID),
                {"type":"result","subtype":"error_max_turns","is_error":true,"result":"ran out of turns"}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let engine = ClaudeEngine::start(config(&fake, state.path())).unwrap();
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
            message: "ran out of turns".into()
        })
    );
    assert!(!events.contains(&EngineEvent::Settled));
    assert!(!session.state().unwrap().streaming);
}

#[test]
fn a_broken_protocol_line_is_a_failure_not_a_hang() {
    let fake = FakeClaude::new(json!({
        "turns": [{
            "events": ["this is not json"]
        }]
    }));
    let state = TempDir::new().unwrap();
    let engine = ClaudeEngine::start(config(&fake, state.path())).unwrap();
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
    assert!(!session.state().unwrap().streaming);
}

#[test]
fn a_missing_binary_is_a_typed_unavailable_error() {
    let dir = TempDir::new().unwrap();
    let state = TempDir::new().unwrap();
    let config = ClaudeConfig {
        bin: dir.path().join("no-such-claude"),
        ..ClaudeConfig::default()
    };
    let engine = ClaudeEngine::start(ClaudeConfig {
        state_dir: state.path().join("engine/claude"),
        work_dir: state.path().to_path_buf(),
        ..config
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
                engine: EngineKind::ClaudeCode,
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
    let fake = FakeClaude::new(json!({}));
    assert_eq!(
        probe(&fake.bin, Duration::from_secs(5)).status,
        EngineStatus::Ok
    );
    let checked = probe(&fake.bin, Duration::from_secs(5));
    assert_eq!(checked.version.as_deref(), Some("2.1.300 (Claude Code)"));

    fake.set(json!({"version":"2.1.300 (Claude Code)","auth":"logged_out"}));
    assert_eq!(
        probe(&fake.bin, Duration::from_secs(5)).status,
        EngineStatus::LoggedOut
    );

    fake.set(json!({"version":"2.1.100 (Claude Code)","auth":"ok"}));
    assert_eq!(
        probe(&fake.bin, Duration::from_secs(5)).status,
        EngineStatus::Incompatible
    );

    let missing = fake.dir.path().join("nope");
    assert_eq!(
        probe(&missing, Duration::from_secs(5)).status,
        EngineStatus::MissingBinary
    );
}
