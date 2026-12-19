//! Session behaviour against a fake Grok Build CLI script: `streaming-json`
//! mapping, thought/text/tool rows, process-per-turn resume by session id,
//! typed errors, and the CLI's own probe. No vendor install, no network, no
//! model call.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use monkey_app::{
    Engine, EngineError, EngineEvent, EngineKind, EngineStatus, Prompt, Session, SessionRequest,
};
use monkey_domain::{Bot, BotKind, Id, SessionId, Thread};
use monkey_grok::{GrokConfig, GrokEngine, probe};
use serde_json::{Value, json};
use tempfile::TempDir;

mod support;

use support::FakeGrok;

const SESSION_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
const GROK_SESSION: &str = "abc123";

fn config(fake: &FakeGrok, state: &Path) -> GrokConfig {
    GrokConfig {
        bin: fake.bin.clone(),
        model: String::new(),
        state_dir: state.join("engine/grok"),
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

fn text_turn(session: &str, text: &str, cost: Option<f64>) -> Value {
    let mut end = json!({
        "type":"end",
        "stopReason":"end_turn",
        "sessionId":session,
        "requestId":"req_1",
        "usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},
        "num_turns":1
    });
    if let Some(cost) = cost {
        end["total_cost_usd"] = json!(cost);
    }
    json!({
        "events": [
            {"type":"thought","data":"Thinking about it."},
            {"type":"text","data":text},
            {"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}},
            end
        ]
    })
}

#[test]
fn a_turn_maps_thought_text_tools_and_settles_and_resumes_by_session_id() {
    let fake = FakeGrok::new(json!({
        "runs": [
            {
                "events": [
                    {"type":"thought","data":"Let me check."},
                    {"type":"text","data":"Hello "},
                    {"type":"text","data":"from Grok."},
                    {"type":"tool_call","toolCallId":"call_1","title":"Read","kind":"read","status":"in_progress","toolName":"read_file","rawInput":{"path":"src/main.rs"},"content":[],"locations":[]},
                    {"type":"tool_call_update","toolCallId":"call_1","status":"in_progress","content":[{"type":"content","content":{"type":"text","text":"partial"}}],"rawOutput":null,"locations":[]},
                    {"type":"tool_call_update","toolCallId":"call_1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"fn main() {}"}}],"rawOutput":{"lines":1},"locations":[]},
                    {"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}},
                    {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"num_turns":1,"total_cost_usd":0.0123}
                ]
            },
            text_turn(GROK_SESSION, "Second answer.", None),
            text_turn(GROK_SESSION, "Third answer.", None),
        ]
    }));
    let state = TempDir::new().unwrap();
    let cfg = config(&fake, state.path());
    let engine = GrokEngine::start(cfg.clone()).unwrap();
    assert_eq!(engine.kind(), Some(EngineKind::GrokBuild));
    let caps = engine.capabilities();
    assert!(!caps.persistent_session);
    assert!(caps.resume_by_id);
    assert!(!caps.mid_turn_steering);
    assert!(caps.thinking_stream);
    assert!(caps.tool_events);
    assert!(!caps.ask_person);
    assert!(!caps.host_tools);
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
        id: String::new(),
        text: "Let me check.".into(),
    }));
    assert!(events.contains(&EngineEvent::TextDelta {
        id: String::new(),
        text: "Hello ".into(),
    }));
    assert!(events.contains(&EngineEvent::Text {
        id: "resp_1".into(),
        text: "Hello from Grok.".into(),
    }));
    assert!(events.contains(&EngineEvent::ToolStarted {
        call: "call_1".into(),
        name: "read_file".into(),
        summary: "src/main.rs".into(),
    }));
    assert!(events.contains(&EngineEvent::ToolUpdate {
        call: "call_1".into(),
        output: "partial".into(),
    }));
    assert!(events.contains(&EngineEvent::Tool {
        call: "call_1".into(),
        name: "read_file".into(),
        command: "src/main.rs".into(),
        output: "fn main() {}".into(),
        is_error: false,
        duration_ms: None,
        exit_code: None,
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    let cost = session.cost().unwrap().expect("Grok reports spend on end");
    assert_eq!(cost.usd, 0.0123);
    assert_eq!(cost.tokens, 15);
    let current = session.state().unwrap();
    assert!(!current.streaming);
    assert!(current.settled);

    session.prompt("second").unwrap();
    let events = collect(&session, 100);
    assert!(events.contains(&EngineEvent::Text {
        id: "resp_1".into(),
        text: "Second answer.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    session.park();

    let engine = GrokEngine::start(cfg).unwrap();
    let session = engine.open(&request(&bot, &thread, &prompt)).unwrap();
    session.prompt("third").unwrap();
    let events = collect(&session, 100);
    assert!(events.contains(&EngineEvent::Text {
        id: "resp_1".into(),
        text: "Third answer.".into(),
    }));
    assert_eq!(events.last(), Some(&EngineEvent::Settled));
    session.park();

    let invocations = fake.invocations();
    assert_eq!(invocations.len(), 3, "{invocations:?}");
    let first = argv(&invocations[0]);
    for required in [
        "--no-auto-update",
        "--always-approve",
        "--output-format",
        "streaming-json",
        "--rules",
        "--prompt-file",
    ] {
        assert!(
            first.iter().any(|arg| arg == required),
            "missing {required}: {first:?}"
        );
    }
    assert!(!first.iter().any(|arg| arg == "--resume"), "{first:?}");
    assert_eq!(invocations[0]["rules"], "You are Monkey.");
    assert_eq!(invocations[0]["prompt"], "first");
    assert_eq!(invocations[0]["forbidden_env"], json!([]));
    for resumed in &invocations[1..] {
        let args = argv(resumed);
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--resume", GROK_SESSION]),
            "{args:?}"
        );
    }
    assert_eq!(invocations[1]["prompt"], "second");
    assert_eq!(invocations[2]["prompt"], "third");
}

#[test]
fn a_failed_turn_fails_and_never_settles() {
    let fake = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"thought","data":"Checking."},
                {"type":"error","message":"stopped by Grok"}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let engine = GrokEngine::start(config(&fake, state.path())).unwrap();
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
            message: "stopped by Grok".into()
        })
    );
    assert!(!events.contains(&EngineEvent::Settled));
    assert!(!session.state().unwrap().streaming);
}

#[test]
fn a_broken_protocol_line_is_a_failure_not_a_hang() {
    let fake = FakeGrok::new(json!({
        "runs": [{"events": ["this is not json"]}]
    }));
    let state = TempDir::new().unwrap();
    let engine = GrokEngine::start(config(&fake, state.path())).unwrap();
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
    let fake = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"thought","data":"Starting."}
            ],
            "stderr": "not signed in; run `grok login`\n",
            "exit_code": 1
        }]
    }));
    let state = TempDir::new().unwrap();
    let engine = GrokEngine::start(config(&fake, state.path())).unwrap();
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
            assert!(message.contains("grok login"), "{message}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    assert!(!events.contains(&EngineEvent::Settled));
}

#[test]
fn a_second_prompt_while_one_process_is_running_is_refused() {
    let fake = FakeGrok::new(json!({
        "runs": [{"sleep": 5, "events": []}]
    }));
    let state = TempDir::new().unwrap();
    let engine = GrokEngine::start(config(&fake, state.path())).unwrap();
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
    let engine = GrokEngine::start(GrokConfig {
        bin: dir.path().join("no-such-grok"),
        state_dir: state.path().join("engine/grok"),
        work_dir: state.path().to_path_buf(),
        ..GrokConfig::default()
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
                engine: EngineKind::GrokBuild,
                status: EngineStatus::MissingBinary,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(session.answer(&Id::parse("ask-1").unwrap(), "yes").is_err());
}

#[test]
fn the_probe_uses_the_clis_version_and_reports_sign_in_honestly() {
    let fake = FakeGrok::new(json!({}));
    let checked = probe(&fake.bin, Duration::from_secs(5));
    assert_eq!(checked.status, EngineStatus::Ok);
    assert_eq!(checked.version.as_deref(), Some("grok 1.0.45 (abc1234)"));
    assert!(
        checked.detail.as_deref().unwrap().contains("grok login"),
        "sign-in hint: {:?}",
        checked.detail
    );

    fake.set(json!({"version": "grok 0.9.9 (abc1234)"}));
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
