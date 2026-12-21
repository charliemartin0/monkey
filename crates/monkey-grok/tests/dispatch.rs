//! Dispatch behaviour against a fake Grok Build CLI script: the adapter's
//! isolated worktree and branch, Monkey's terminal JSON contract enforced by
//! the prompt and parser, git-derived changed files, the changed+report
//! fallback, typed steering refusal, cancel, and malformed or failing runs.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use monkey_app::{
    BotRules, DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError,
    EngineEvent, EngineKind,
};
use monkey_domain::{Bot, BotKind, Dispatch, Id, Project, Timestamp};
use monkey_grok::{GrokConfig, GrokDispatcher, GrokEngine};
use serde_json::{Value, json};
use support::{FakeGrok, git, repo};
use tempfile::TempDir;

const GROK_SESSION: &str = "abc123";

fn config(fake: &FakeGrok, state: &std::path::Path) -> GrokConfig {
    GrokConfig {
        bin: fake.bin.clone(),
        model: String::new(),
        state_dir: state.join("engine/grok"),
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
    fake: &FakeGrok,
    state: &std::path::Path,
    repo_dir: &std::path::Path,
) -> (std::sync::Arc<dyn DispatchRun>, Bot, Project, Dispatch) {
    let cfg = config(fake, state);
    let engine = GrokEngine::start(cfg).unwrap();
    assert_eq!(engine.kind(), Some(EngineKind::GrokBuild));
    let dispatcher = GrokDispatcher::new(&engine);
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

fn argv(record: &Value) -> Vec<String> {
    record["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_dispatch_commits_its_worktree_and_settles_monkeys_typed_result() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let result_json = r#"{"summary":"Added notes","changed":["ghost.md"],"findings":["found it"],"questions":["which branch?"],"report":"./notes.md"}"#;
    let fake = FakeGrok::new(json!({
        "runs": [{
            "touch": "notes.txt",
            "touch_content": "hello from grok\n",
            "events": [
                {"type":"thought","data":"Planning the edit."},
                {"type":"text","data":"Working."},
                {"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5}},
                {"type":"tool_call","toolCallId":"call_1","title":"Run","kind":"execute","status":"in_progress","toolName":"run_terminal_cmd","rawInput":{"command":"git status"},"content":[],"locations":[]},
                {"type":"tool_call_update","toolCallId":"call_1","status":"completed","content":[],"rawOutput":"changed","locations":[]},
                {"type":"text","data": result_json},
                {"type":"usage","messageId":"resp_2","stopReason":"end_turn","usage":{"input_tokens":20,"output_tokens":10}},
                {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1","usage":{"input_tokens":30,"output_tokens":15,"total_tokens":45},"num_turns":2,"total_cost_usd":0.0123}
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
            DispatchEvent::Progress(EngineEvent::TextDelta { text, .. }) if text == "Working."
        )),
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            DispatchEvent::Progress(EngineEvent::ToolStarted { name, .. }) if name == "run_terminal_cmd"
        )),
        "{events:?}"
    );
    assert!(
        run.progress().text.contains("Added notes"),
        "progress carries the final message: {:?}",
        run.progress().text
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
    assert_eq!(cost, Some(0.0123), "cost comes from the CLI's end spend");
    let branch = branch.expect("branch");
    assert_eq!(branch, format!("monkey/dispatch-{}", dispatch.id()));
    let artifact = artifact.expect("artifact");
    assert_eq!(fs::read_to_string(&artifact).unwrap(), result_json);
    assert_eq!(
        git(&project_dir, &["show", &format!("{branch}:notes.txt")]),
        "hello from grok"
    );
    let subject = git(&project_dir, &["log", "-1", "--format=%s", &branch]);
    assert_eq!(subject, "monkey dispatch d1");

    let invocation = fake.invocations().into_iter().next().unwrap();
    let args = argv(&invocation);
    for required in [
        "--no-auto-update",
        "--always-approve",
        "--output-format",
        "streaming-json",
        "--prompt-file",
    ] {
        assert!(
            args.iter().any(|arg| arg == required),
            "missing {required}: {args:?}"
        );
    }
    assert!(
        !args.iter().any(|arg| arg == "--output-schema" || arg == "--json-schema"),
        "the adapter relies on the prompt and parser: {args:?}"
    );
    assert!(!args.iter().any(|arg| arg == "--resume"), "{args:?}");
    assert_eq!(invocation["forbidden_env"], json!([]));
    let cwd = invocation["cwd"].as_str().unwrap();
    assert_ne!(
        cwd,
        project_dir.to_string_lossy(),
        "the child runs in the worktree"
    );
    assert!(cwd.contains("engine/grok/worktrees/d1"), "{cwd}");
    let text = invocation["prompt"].as_str().unwrap();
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
}

#[test]
fn prose_without_a_result_object_falls_back_to_changed_files_and_report() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeGrok::new(json!({
        "runs": [{
            "touch": "plain.txt",
            "touch_content": "plain\n",
            "events": [
                {"type":"text","data":"I did the work.\n\nMore detail follows."},
                {"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5}},
                {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"num_turns":1}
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
    assert_eq!(cost, None, "no spend was reported");
}

#[test]
fn a_failed_turn_fails_the_dispatch() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"thought","data":"Working."},
                {"type":"error","message":"stopped by Grok"}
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
    assert_eq!(reason, "stopped by Grok");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, DispatchEvent::Settled { .. }))
    );
}

#[test]
fn a_malformed_stream_and_a_non_zero_exit_fail_the_dispatch() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeGrok::new(json!({
        "runs": [{"events": ["this is not json"]}]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    assert!(
        matches!(events.last(), Some(DispatchEvent::Failed { .. })),
        "{events:?}"
    );

    let fake = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"thought","data":"Starting."}
            ],
            "stderr": "grok exploded\n",
            "exit_code": 9
        }]
    }));
    let state2 = TempDir::new().unwrap();
    let repo2 = TempDir::new().unwrap();
    repo(&repo2.path().join("project2"));
    let project_dir2 = repo2.path().join("project2");
    let (run, _bot, _project, _dispatch) = start(&fake, state2.path(), &project_dir2);
    let events = collect(run.as_ref());
    match events.last() {
        Some(DispatchEvent::Failed { reason, .. }) => {
            assert!(reason.contains("grok exploded"), "{reason}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn an_empty_final_message_fails_the_dispatch() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1"}
            ]
        }]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    match events.last() {
        Some(DispatchEvent::Failed { reason, .. }) => {
            assert!(reason.contains("without a final message"), "{reason}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn steering_is_a_typed_refusal_and_cancel_stops_the_worker() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeGrok::new(json!({
        "runs": [
            {"sleep": 30, "events": []},
            {"sleep": 30, "events": []}
        ]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let error = run.steer("change course").unwrap_err();
    assert!(
        matches!(&error, EngineError::Unsupported(message) if message.contains("steering") && message.contains("grok")),
        "{error:?}"
    );
    run.cancel("stopped by the test").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut cancelled = false;
    while Instant::now() < deadline {
        if let Some(event) = run.next(Duration::from_millis(50)).unwrap()
            && matches!(event, DispatchEvent::Cancelled)
        {
            cancelled = true;
            break;
        }
    }
    assert!(cancelled, "cancel arrives through next()");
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
    let result_json = typed.to_string();
    let fake = FakeGrok::new(json!({
        "runs": [{
            "touch": "monkey-evidence/before.png",
            "touch_content": "png-before",
            "events": [
                {"type":"text","data": result_json},
                {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"num_turns":1}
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
    let invocation = fake.invocations().into_iter().next().unwrap();
    let prompt = invocation["prompt"].as_str().unwrap();
    assert!(prompt.contains("monkey-evidence/"), "{prompt}");
    assert!(prompt.contains("diagram_before"), "{prompt}");
    assert!(prompt.contains("proof_after"), "{prompt}");

    let bad_typed = json!({
        "summary": "x",
        "evidence": [{"kind": "image_before", "label": "x", "path": "../secret.png"}]
    });
    let bad_text = bad_typed.to_string();
    let bad = FakeGrok::new(json!({
        "runs": [{
            "events": [
                {"type":"text","data": bad_text},
                {"type":"end","stopReason":"end_turn","sessionId":GROK_SESSION,"requestId":"req_1","usage":{"input_tokens":1,"output_tokens":1},"num_turns":1}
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
