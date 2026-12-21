//! Dispatch behaviour against a fake Claude Code script: the adapter's isolated
//! worktree and branch, Monkey's terminal JSON contract, git-derived changed
//! files, the changed+report fallback, steering, cancel, and typed failure.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use monkey_app::{
    BotRules, DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError,
    EngineEvent, EngineKind,
};
use monkey_claude::{ClaudeConfig, ClaudeDispatcher, ClaudeEngine};
use monkey_domain::{Bot, BotKind, Dispatch, Id, Project, Timestamp};
use serde_json::{Value, json};
use support::{FakeClaude, git, repo};
use tempfile::TempDir;

fn config(fake: &FakeClaude, state: &std::path::Path) -> ClaudeConfig {
    ClaudeConfig {
        bin: fake.bin.clone(),
        model: String::new(),
        state_dir: state.join("engine/claude"),
        work_dir: state.to_path_buf(),
        probe_timeout: Duration::from_secs(5),
    }
}

fn subject(repo_dir: &std::path::Path) -> (Bot, Project, Dispatch) {
    let bot = Bot::start(
        Id::parse("bot1").unwrap(),
        "monkey",
        BotKind::Project,
        "The monkey project's resident bot.",
    )
    .unwrap();
    let project = Project::start(
        Id::parse("p1").unwrap(),
        "monkey",
        vec![repo_dir.to_string_lossy().to_string()],
        Timestamp::from_millis(1),
        vec![bot.id().clone()],
    )
    .unwrap();
    let dispatch = Dispatch::start(
        Id::parse("d1").unwrap(),
        bot.id().clone(),
        None,
        Some(project.id().clone()),
        "write notes.txt and report",
        Timestamp::from_millis(2),
    )
    .unwrap();
    (bot, project, dispatch)
}

fn start(
    fake: &FakeClaude,
    state: &std::path::Path,
    repo_dir: &std::path::Path,
) -> (std::sync::Arc<dyn DispatchRun>, Bot, Project, Dispatch) {
    let cfg = config(fake, state);
    let engine = ClaudeEngine::start(cfg).unwrap();
    assert_eq!(engine.kind(), Some(EngineKind::ClaudeCode));
    let dispatcher = ClaudeDispatcher::new(&engine);
    let (bot, project, dispatch) = subject(repo_dir);
    let rules = BotRules {
        name: bot.name().to_string(),
        rules: "Be careful and never ask.".to_string(),
        ..BotRules::default()
    };
    let request = DispatchRequest {
        dispatch: &dispatch,
        bot: &bot,
        project: &project,
        rules: &rules,
        evidence_dir: Some("/tmp/monkey-test-evidence"),
    };
    let run = dispatcher.start(&request).unwrap();
    (run, bot, project, dispatch)
}

fn collect(run: &dyn DispatchRun) -> Vec<DispatchEvent> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        if let Some(event) = run.next(Duration::from_millis(50)).unwrap() {
            let terminal = matches!(
                event,
                DispatchEvent::Settled { .. }
                    | DispatchEvent::Failed { .. }
                    | DispatchEvent::Cancelled
            );
            events.push(event);
            if terminal {
                return events;
            }
        }
    }
    events
}

fn init_event() -> Value {
    json!({"type":"system","subtype":"init","session_id":"11111111-1111-4111-8111-111111111111"})
}

#[test]
fn a_dispatch_commits_its_worktree_and_settles_monkeys_typed_result() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "touch": "notes.txt",
            "touch_content": "hello from claude\n",
            "events": [
                init_event(),
                {"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[]}}},
                {"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Working"}}},
                {"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[
                    {"type":"text","text":"Working."},
                    {"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"git status"}}
                ]}},
                {"type":"user","message":{"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"toolu_1","content":"changed","is_error":false}
                ]}},
                {"type":"result","subtype":"success","is_error":false,
                 "result":"{\"summary\":\"Added notes\",\"changed\":[\"ghost.md\"],\"findings\":[\"found it\"],\"questions\":[\"which branch?\"],\"report\":\"./notes.md\"}",
                 "structured_output":{"summary":"Added notes","changed":["ghost.md"],"findings":["found it"],"questions":["which branch?"],"report":"./notes.md"},
                 "session_id":"11111111-1111-4111-8111-111111111111","total_cost_usd":0.05,
                 "usage":{"input_tokens":100,"output_tokens":50}}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, dispatch) = start(&fake, state.path(), &project_dir);
    let session = run.session();
    assert!(!session.is_empty());
    let events = collect(run.as_ref());
    assert!(
        events.iter().any(|event| matches!(
            event,
            DispatchEvent::Progress(EngineEvent::TextDelta { text, .. }) if text == "Working"
        )),
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            DispatchEvent::Progress(EngineEvent::ToolStarted { name, .. }) if name == "Bash"
        )),
        "{events:?}"
    );
    let settled = events
        .iter()
        .find_map(|event| match event {
            DispatchEvent::Settled {
                result,
                branch,
                artifact,
                cost,
            } => Some((result.clone(), branch.clone(), artifact.clone(), *cost)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Settled: {events:?}"));
    let (result, branch, artifact, cost) = settled;
    assert_eq!(result.summary(), "Added notes");
    assert_eq!(
        result.changed(),
        ["notes.txt"],
        "changed comes from git, not the agent's advisory list"
    );
    assert_eq!(result.findings(), ["found it"]);
    assert_eq!(result.questions(), ["which branch?"]);
    assert_eq!(result.report(), Some("./notes.md"));
    assert_eq!(cost, Some(0.05));
    let branch = branch.expect("branch");
    assert_eq!(branch, format!("monkey/dispatch-{}", dispatch.id()));
    let artifact = artifact.expect("artifact");
    assert_eq!(
        fs::read_to_string(&artifact).unwrap(),
        "{\"summary\":\"Added notes\",\"changed\":[\"ghost.md\"],\"findings\":[\"found it\"],\"questions\":[\"which branch?\"],\"report\":\"./notes.md\"}"
    );
    assert_eq!(
        git(&project_dir, &["show", &format!("{branch}:notes.txt")]),
        "hello from claude"
    );
    let subject = git(&project_dir, &["log", "-1", "--format=%s", &branch]);
    assert_eq!(subject, "monkey dispatch d1");

    let prompt = fake
        .records()
        .into_iter()
        .find(|record| record.get("stdin").is_some())
        .unwrap();
    let text = prompt["stdin"]["message"]["content"][0]["text"]
        .as_str()
        .unwrap();
    for expected in [
        "write notes.txt and report",
        "never ask a question mid-work and never wait for a reply",
        "any genuinely unresolved decision or question — for your parent bot or the person",
        "continue independent work",
        "record it in the result's `questions`",
        "yield the normal structured result without waiting",
        "summary",
        "Do not commit",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }

    let invocation = fake
        .records()
        .into_iter()
        .find(|record| record.get("cwd").is_some())
        .unwrap();
    let argv: Vec<String> = invocation["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    for required in [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--permission-mode",
        "bypassPermissions",
        "--permission-prompts",
        "none",
        "--json-schema",
    ] {
        assert!(
            argv.iter().any(|arg| arg == required),
            "missing {required}: {argv:?}"
        );
    }
    let cwd = invocation["cwd"].as_str().unwrap();
    assert_ne!(
        cwd,
        project_dir.to_string_lossy(),
        "the child runs in the worktree"
    );
    assert!(cwd.contains("worktrees/d1"), "{cwd}");
}

#[test]
fn prose_without_a_result_object_falls_back_to_changed_files_and_report() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "touch": "plain.txt",
            "touch_content": "plain\n",
            "events": [
                init_event(),
                {"type":"result","subtype":"success","is_error":false,
                 "result":"I did the work.\n\nMore detail follows.",
                 "session_id":"11111111-1111-4111-8111-111111111111","total_cost_usd":0.01}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    let (result, branch, artifact, cost) = events
        .iter()
        .find_map(|event| match event {
            DispatchEvent::Settled {
                result,
                branch,
                artifact,
                cost,
            } => Some((result.clone(), branch.clone(), artifact.clone(), *cost)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Settled: {events:?}"));
    assert_eq!(result.summary(), "I did the work.");
    assert_eq!(result.changed(), ["plain.txt"]);
    assert!(result.findings().is_empty());
    assert!(result.questions().is_empty());
    let artifact = artifact.expect("artifact");
    assert_eq!(result.report(), Some(artifact.as_str()));
    assert_eq!(
        fs::read_to_string(&artifact).unwrap(),
        "I did the work.\n\nMore detail follows."
    );
    assert!(branch.is_some());
    assert_eq!(cost, Some(0.01));
}

#[test]
fn an_error_result_fails_the_dispatch() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "events": [
                init_event(),
                {"type":"result","subtype":"error_max_turns","is_error":true,"result":"stopped by Claude"}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    let reason = events
        .iter()
        .find_map(|event| match event {
            DispatchEvent::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Failed: {events:?}"));
    assert_eq!(reason, "stopped by Claude");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, DispatchEvent::Settled { .. }))
    );
}

#[test]
fn steering_writes_another_user_message_and_cancel_stops_the_worker() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "events": [
                init_event(),
                {"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[]}}},
                {"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Before steer"}}}
            ],
            "wait_steer": true,
            "after_steer": [
                {"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"After steer."}]}},
                {"type":"result","subtype":"success","is_error":false,
                 "result":"{\"summary\":\"steered\"}",
                 "structured_output":{"summary":"steered"},
                 "session_id":"11111111-1111-4111-8111-111111111111","total_cost_usd":0.02}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !run.progress().text.contains("Before steer") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(run.progress().text.contains("Before steer"));
    run.steer("change course").unwrap();
    let events = collect(run.as_ref());
    assert!(
        events.iter().any(|event| matches!(event, DispatchEvent::Settled { result, .. } if result.summary() == "steered")),
        "{events:?}"
    );
    let steer = fake
        .records()
        .into_iter()
        .find(|record| record.get("steer").and_then(Value::as_bool) == Some(true))
        .expect("the fake saw the steer");
    assert_eq!(
        steer["stdin"]["message"]["content"][0]["text"],
        "change course"
    );

    let sleeper = FakeClaude::new(json!({
        "turns": [{
            "sleep": 30,
            "events": [init_event(), {"type":"result","subtype":"success","is_error":false,"result":"late"}]
        }]
    }));
    let repo2 = TempDir::new().unwrap();
    repo(&repo2.path().join("project2"));
    let project_dir2 = repo2.path().join("project2");
    let state2 = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&sleeper, state2.path(), &project_dir2);
    let cancelled = collect_after_cancel(run.as_ref());
    assert!(
        cancelled
            .iter()
            .any(|event| matches!(event, DispatchEvent::Cancelled))
    );
}

fn collect_after_cancel(run: &dyn DispatchRun) -> Vec<DispatchEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if run.progress().text.is_empty() {
            break;
        }
    }
    run.cancel("stopped by the test").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        if let Some(event) = run.next(Duration::from_millis(50)).unwrap() {
            let terminal = matches!(
                event,
                DispatchEvent::Cancelled
                    | DispatchEvent::Failed { .. }
                    | DispatchEvent::Settled { .. }
            );
            events.push(event);
            if terminal {
                break;
            }
        }
    }
    events
}

#[test]
fn a_missing_binary_is_a_typed_unavailable_start() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let state = TempDir::new().unwrap();
    let config = ClaudeConfig {
        bin: state.path().join("no-such-claude"),
        model: String::new(),
        state_dir: state.path().join("engine/claude"),
        work_dir: state.path().to_path_buf(),
        probe_timeout: Duration::from_secs(5),
    };
    let engine = ClaudeEngine::start(config).unwrap();
    let dispatcher = ClaudeDispatcher::new(&engine);
    let (bot, project, dispatch) = subject(&project_dir);
    let rules = BotRules::default();
    let request = DispatchRequest {
        dispatch: &dispatch,
        bot: &bot,
        project: &project,
        rules: &rules,
        evidence_dir: Some("/tmp/monkey-test-evidence"),
    };
    let error = dispatcher
        .start(&request)
        .err()
        .expect("a typed start error");
    assert!(
        matches!(
            error,
            EngineError::Unavailable {
                engine: EngineKind::ClaudeCode,
                status: monkey_app::EngineStatus::MissingBinary,
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn evidence_is_carried_from_the_result_and_traversal_is_refused() {
    use monkey_domain::{EvidenceContent, EvidenceKind};

    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let typed = json!({
        "summary": "Updated the view",
        "evidence": [
            {"kind": "image_before", "label": "Before", "path": "monkey-evidence/before.png"},
            {"kind": "diagram_after", "label": "After", "content": "flowchart LR\n  a --> b"},
            {"kind": "proof_before", "label": "Failing input", "content": "x -> error"}
        ]
    });
    let result_text = typed.to_string();
    let fake = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "touch": "monkey-evidence/before.png",
            "touch_content": "png-before",
            "events": [
                init_event(),
                {"type": "result", "subtype": "success", "is_error": false,
                 "result": result_text,
                 "structured_output": typed,
                 "session_id": "11111111-1111-4111-8111-111111111111", "total_cost_usd": 0.01}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    let settled = events
        .iter()
        .find_map(|event| match event {
            DispatchEvent::Settled { result, branch, .. } => {
                Some((result.clone(), branch.clone()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Settled: {events:?}"));
    let (result, branch) = settled;
    let evidence = result.evidence();
    assert_eq!(evidence.len(), 3);
    assert_eq!(evidence[0].kind(), EvidenceKind::ImageBefore);
    assert_eq!(evidence[0].label(), "Before");
    assert_eq!(
        evidence[0].content(),
        &EvidenceContent::File("monkey-evidence/before.png".into())
    );
    assert_eq!(evidence[1].kind(), EvidenceKind::DiagramAfter);
    assert_eq!(evidence[2].kind(), EvidenceKind::ProofBefore);
    let branch = branch.expect("branch");
    assert_eq!(
        git(&project_dir, &["show", &format!("{branch}:monkey-evidence/before.png")]),
        "png-before"
    );
    let invocation = fake
        .records()
        .into_iter()
        .find(|record| record.get("cwd").is_some())
        .unwrap();
    let schema = invocation["argv"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let schema_arg = schema
        .windows(2)
        .find(|pair| pair[0] == "--json-schema")
        .map(|pair| pair[1])
        .unwrap();
    assert!(schema_arg.contains("image_before"), "{schema_arg}");
    assert!(schema_arg.contains("diagram_after"), "{schema_arg}");
    let prompt = fake
        .records()
        .into_iter()
        .find(|record| record.get("stdin").is_some())
        .unwrap();
    let text = prompt["stdin"]["message"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("monkey-evidence/"), "{text}");
    assert!(text.contains("diagram_before"), "{text}");
    assert!(text.contains("proof_after"), "{text}");

    let bad_typed = json!({
        "summary": "x",
        "evidence": [{"kind": "image_before", "label": "x", "path": "../secret.png"}]
    });
    let bad_text = bad_typed.to_string();
    let bad = FakeClaude::new(json!({
        "exit_after_turn": true,
        "turns": [{
            "events": [
                init_event(),
                {"type": "result", "subtype": "success", "is_error": false,
                 "result": bad_text, "structured_output": bad_typed,
                 "session_id": "11111111-1111-4111-8111-111111111111"}
            ]
        }]
    }));
    let repo2 = TempDir::new().unwrap();
    repo(&repo2.path().join("project"));
    let project2 = repo2.path().join("project");
    let state2 = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&bad, state2.path(), &project2);
    let events = collect(run.as_ref());
    match events.last() {
        Some(DispatchEvent::Failed { reason, .. }) => {
            assert!(reason.contains("state root"), "{reason}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}
