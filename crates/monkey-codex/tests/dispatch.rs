//! Dispatch behaviour against a fake Codex CLI script: the adapter's isolated
//! worktree and branch, Monkey's terminal JSON contract, git-derived changed
//! files, the changed+report fallback, typed steering refusal, cancel, and
//! malformed or failing runs.

mod support;

use std::fs;
use std::time::{Duration, Instant};

use monkey_app::{
    BotRules, DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine, EngineError,
    EngineEvent, EngineKind,
};
use monkey_codex::{CodexConfig, CodexDispatcher, CodexEngine};
use monkey_domain::{Bot, BotKind, Dispatch, Id, Project, Timestamp};
use serde_json::{Value, json};
use support::{FakeCodex, git, repo};
use tempfile::TempDir;

const THREAD_ID: &str = "0199a213-81c0-7800-8aa1-bbab2a035a53";

fn config(fake: &FakeCodex, state: &std::path::Path) -> CodexConfig {
    CodexConfig {
        bin: fake.bin.clone(),
        model: String::new(),
        state_dir: state.join("engine/codex"),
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
    fake: &FakeCodex,
    state: &std::path::Path,
    repo_dir: &std::path::Path,
) -> (std::sync::Arc<dyn DispatchRun>, Bot, Project, Dispatch) {
    let cfg = config(fake, state);
    let engine = CodexEngine::start(cfg).unwrap();
    assert_eq!(engine.kind(), Some(EngineKind::Codex));
    let dispatcher = CodexDispatcher::new(&engine);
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
    let fake = FakeCodex::new(json!({
        "runs": [{
            "touch": "notes.txt",
            "touch_content": "hello from codex\n",
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"},
                {"type":"item.completed","item":{"id":"item_1","type":"reasoning","text":"Planning the edit."}},
                {"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":"Working."}},
                {"type":"item.started","item":{"id":"item_3","type":"command_execution","command":"git status","status":"in_progress"}},
                {"type":"item.completed","item":{"id":"item_3","type":"command_execution","command":"git status","aggregated_output":"changed","exit_code":0,"status":"completed"}},
                {"type":"item.completed","item":{"id":"item_4","type":"agent_message","text": result_json}},
                {"type":"turn.completed","usage":{"input_tokens":100,"output_tokens":50}}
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
            DispatchEvent::Progress(EngineEvent::Text { text, .. }) if text == "Working."
        )),
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            DispatchEvent::Progress(EngineEvent::ToolStarted { name, .. }) if name == "command_execution"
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
    assert_eq!(cost, None, "codex exec reports tokens, not dollars");
    let branch = branch.expect("branch");
    assert_eq!(branch, format!("monkey/dispatch-{}", dispatch.id()));
    let artifact = artifact.expect("artifact");
    assert_eq!(fs::read_to_string(&artifact).unwrap(), result_json);
    assert_eq!(
        git(&project_dir, &["show", &format!("{branch}:notes.txt")]),
        "hello from codex"
    );
    let subject = git(&project_dir, &["log", "-1", "--format=%s", &branch]);
    assert_eq!(subject, "monkey dispatch d1");

    let invocation = fake.invocations().into_iter().next().unwrap();
    let args = argv(&invocation);
    for required in [
        "exec",
        "--json",
        "--dangerously-bypass-approvals-and-sandbox",
        "--skip-git-repo-check",
        "--output-schema",
        "-",
    ] {
        assert!(
            args.iter().any(|arg| arg == required),
            "missing {required}: {args:?}"
        );
    }
    assert!(!args.iter().any(|arg| arg == "resume"), "{args:?}");
    let schema: Value = serde_json::from_str(invocation["schema"].as_str().unwrap()).unwrap();
    assert_eq!(schema["required"], json!(["summary"]));
    assert!(schema["properties"]["summary"].is_object());
    let description = schema["properties"]["questions"]["description"]
        .as_str()
        .unwrap();
    for expected in [
        "Any genuinely unresolved decision or question",
        "parent bot or the person",
        "continue independent work",
        "normal typed result without waiting",
    ] {
        assert!(description.contains(expected), "schema missing {expected}: {description}");
    }
    assert_eq!(invocation["forbidden_env"], json!([]));
    let cwd = invocation["cwd"].as_str().unwrap();
    assert_ne!(
        cwd,
        project_dir.to_string_lossy(),
        "the child runs in the worktree"
    );
    assert!(cwd.contains("engine/codex/worktrees/d1"), "{cwd}");
    let text = invocation["stdin"].as_str().unwrap();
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
    let fake = FakeCodex::new(json!({
        "runs": [{
            "touch": "plain.txt",
            "touch_content": "plain\n",
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"},
                {"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"I did the work.\n\nMore detail follows."}},
                {"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}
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
    assert_eq!(cost, None);
}

#[test]
fn a_failed_turn_fails_the_dispatch() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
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
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    let reason = events
        .iter()
        .find_map(|event| match event {
            DispatchEvent::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected Failed: {events:?}"));
    assert_eq!(reason, "stopped by Codex");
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
    let fake = FakeCodex::new(json!({
        "runs": [{"events": ["this is not json"]}]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let events = collect(run.as_ref());
    assert!(
        matches!(events.last(), Some(DispatchEvent::Failed { .. })),
        "{events:?}"
    );

    let fake = FakeCodex::new(json!({
        "runs": [{
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"}
            ],
            "stderr": "codex exploded\n",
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
            assert!(reason.contains("codex exploded"), "{reason}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn an_empty_final_message_fails_the_dispatch() {
    let repo_dir = TempDir::new().unwrap();
    repo(&repo_dir.path().join("project"));
    let project_dir = repo_dir.path().join("project");
    let fake = FakeCodex::new(json!({
        "runs": [{
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"},
                {"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}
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
    let fake = FakeCodex::new(json!({
        "runs": [
            {"sleep": 30, "events": []},
            {"sleep": 30, "events": []}
        ]
    }));
    let state = TempDir::new().unwrap();
    let (run, _bot, _project, _dispatch) = start(&fake, state.path(), &project_dir);
    let error = run.steer("change course").unwrap_err();
    assert!(
        matches!(&error, EngineError::Unsupported(message) if message.contains("steering") && message.contains("codex")),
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
    let fake = FakeCodex::new(json!({
        "runs": [{
            "touch": "monkey-evidence/before.png",
            "touch_content": "png-before",
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"},
                {"type":"item.completed","item":{"id":"item_1","type":"agent_message","text": result_json}},
                {"type":"turn.completed","usage":{"input_tokens":100,"output_tokens":50}}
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
    let schema = invocation["schema"].as_str().unwrap();
    assert!(schema.contains("image_before"), "{schema}");
    assert!(schema.contains("proof_after"), "{schema}");
    let prompt = invocation["stdin"].as_str().unwrap();
    assert!(prompt.contains("monkey-evidence/"), "{prompt}");
    assert!(prompt.contains("diagram_before"), "{prompt}");
    assert!(prompt.contains("proof_after"), "{prompt}");

    let bad_typed = json!({
        "summary": "x",
        "evidence": [{"kind": "image_before", "label": "x", "path": "../secret.png"}]
    });
    let bad_text = bad_typed.to_string();
    let bad = FakeCodex::new(json!({
        "runs": [{
            "events": [
                {"type":"thread.started","thread_id":THREAD_ID},
                {"type":"turn.started"},
                {"type":"item.completed","item":{"id":"item_1","type":"agent_message","text": bad_text}},
                {"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}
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
