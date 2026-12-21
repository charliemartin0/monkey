//! Host tool registration and unavailable-bridge behaviour for the omp adapter.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use monkey_app::{Engine, EngineEvent, Prompt, SessionRequest};
use monkey_domain::{Bot, BotKind, Id, SessionId, Thread};
use monkey_omp::{EngineConfig, OmpEngine};
use serde_json::{Value, json};
use tempfile::TempDir;

fn engine(tmp: &TempDir) -> Arc<OmpEngine> {
    let engine_dir = tmp.path().join("engine");
    fs::create_dir_all(&engine_dir).unwrap();
    fs::write(engine_dir.join("models.yml"), "apiKey: TEST_KEY\n").unwrap();
    let key = tmp.path().join("key");
    fs::write(&key, "local-test").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let executable = tmp.path().join("omp-double");
    fs::write(
        &executable,
        include_str!("../../monkeyd/tests/fixtures/host-tool-engine.py"),
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    Arc::new(
        OmpEngine::start(EngineConfig {
            bin: executable,
            model: "local/test".into(),
            agent_dir: engine_dir,
            key_file: key,
            work_dir: tmp.path().to_path_buf(),
            request_timeout: Duration::from_secs(5),
            ready_timeout: Duration::from_secs(5),
            ..Default::default()
        })
        .unwrap(),
    )
}

#[test]
fn registered_host_tools_are_essential_and_include_root_pa_reads() {
    let names = monkey_omp::host_tool_names();
    for name in [
        "monkey.status_snapshot",
        "monkey.pr_list",
        "monkey.file_issue",
        "monkey.dispatch",
        "monkey.pr_get",
        "monkey.pr_checks",
        "monkey.submit_root_answer",
        "monkey.report_parent",
    ] {
        assert!(names.iter().any(|known| known == name), "{names:?}");
    }
    let tools = monkey_omp::host_tools();
    let array = tools.as_array().unwrap();
    assert_eq!(array.len(), names.len());
    for tool in array {
        assert_eq!(tool["loadMode"], "essential");
        assert_eq!(tool["parameters"]["additionalProperties"], false);
    }
    let status = array
        .iter()
        .find(|tool| tool["name"] == "monkey.status_snapshot")
        .unwrap();
    assert!(
        status["description"]
            .as_str()
            .unwrap()
            .contains("Root turn only")
    );
    assert!(
        status["description"]
            .as_str()
            .unwrap()
            .contains("not a live bot query or outreach")
    );
    let pr_list = array
        .iter()
        .find(|tool| tool["name"] == "monkey.pr_list")
        .unwrap();
    assert!(pr_list["description"].as_str().unwrap().contains("cached"));
    assert!(
        pr_list["description"]
            .as_str()
            .unwrap()
            .contains("never merges")
    );
}

#[test]
fn omp_without_host_bridge_refuses_host_tool_calls_honestly() {
    let tmp = TempDir::new().unwrap();
    let engine = engine(&tmp);
    let bot = Bot::start(
        Id::parse("root").unwrap(),
        "Monkey",
        BotKind::Root,
        "holds the person's attention",
    )
    .unwrap();
    let thread = Thread::start(
        Id::parse("thread").unwrap(),
        bot.id().clone(),
        None,
        SessionId::parse("23557197-b940-4ce3-9c74-aa101cb9e433").unwrap(),
    );
    let prompt = Prompt {
        system: "test".into(),
        history: Vec::new(),
    };
    let session = engine
        .open(&SessionRequest {
            bot: &bot,
            project: None,
            thread: &thread,
            prompt: &prompt,
            model: None,
            engine: None,
        })
        .unwrap();
    session
        .prompt(r#"{"__tool":"monkey.status_snapshot"}"#)
        .unwrap();
    let mut tool = None;
    for _ in 0..50 {
        match session.next(Duration::from_secs(2)).unwrap() {
            Some(EngineEvent::Tool {
                name,
                is_error,
                output,
                ..
            }) => tool = Some((name, is_error, output)),
            Some(EngineEvent::Settled) | Some(EngineEvent::Failed { .. }) => break,
            _ => {}
        }
    }
    let (name, is_error, output) =
        tool.expect("the double called the host tool and recorded its refusal");
    assert_eq!(name, "monkey.status_snapshot");
    assert!(is_error, "no bridge means the tool call fails: {output}");
    assert!(output.contains("host tool unavailable"), "{output}");
    assert!(!output.contains("recorded_status_snapshot"), "{output}");
}

#[test]
fn root_answer_host_tool_result_uses_the_bound_generation_and_clears_it() {
    let tmp = TempDir::new().unwrap();
    let engine = engine(&tmp);
    let seen = Arc::new(Mutex::new(Vec::<(String, Option<String>, String, Value)>::new()));
    let captured = Arc::clone(&seen);
    engine.set_host_dispatch(Arc::new(move |thread, context, tool, args| {
        captured.lock().unwrap().push((
            thread.to_string(),
            context.map(str::to_string),
            tool.to_string(),
            args.clone(),
        ));
        match context {
            Some("ra-1") => Ok(json!({
                "accepted": true,
                "status": "partial",
                "sections": 1,
                "actions": 0,
                "dropped": {"sections": 0, "items": 0, "actions": 0, "refs": 0}
            })
            .to_string()),
            _ => Err("root answer turn context is missing or stale".to_string()),
        }
    }));
    let bot = Bot::start(
        Id::parse("root").unwrap(),
        "Monkey",
        BotKind::Root,
        "holds the person's attention",
    )
    .unwrap();
    let thread = Thread::start(
        Id::parse("thread-root-answer").unwrap(),
        bot.id().clone(),
        None,
        SessionId::parse("23557197-b940-4ce3-9c74-aa101cb9e434").unwrap(),
    );
    let system = Prompt {
        system: "test".into(),
        history: Vec::new(),
    };
    let session = engine
        .open(&SessionRequest {
            bot: &bot,
            project: None,
            thread: &thread,
            prompt: &system,
            model: None,
            engine: None,
        })
        .unwrap();
    session.begin_host_turn("ra-1").unwrap();
    let input = json!({
        "__tool": "monkey.submit_root_answer",
        "summary": "Short answer.",
        "sections": [{
            "kind": "status",
            "title": "Now",
            "items": [{"text": "A recorded issue.", "refs": ["issue:p1:i1"]}]
        }]
    })
    .to_string();
    session.prompt(&input).unwrap();
    let mut tool = None;
    for _ in 0..50 {
        match session.next(Duration::from_secs(2)).unwrap() {
            Some(EngineEvent::Tool {
                name,
                is_error,
                output,
                ..
            }) if name == "monkey.submit_root_answer" => {
                tool = Some((is_error, output));
            }
            Some(EngineEvent::Settled) => break,
            Some(EngineEvent::Failed { .. }) => break,
            _ => {}
        }
    }
    let (is_error, output) = tool.expect("the tool result is reported");
    assert!(!is_error, "{output}");
    assert!(output.contains("\"accepted\":true"), "{output}");
    let seen_rows = seen.lock().unwrap().clone();
    assert_eq!(seen_rows.len(), 1);
    assert_eq!(seen_rows[0].0, "thread-root-answer");
    assert_eq!(seen_rows[0].1.as_deref(), Some("ra-1"));
    assert_eq!(seen_rows[0].2, "monkey.submit_root_answer");
    assert_eq!(seen_rows[0].3["summary"], "Short answer.");
    assert_eq!(seen_rows[0].3["sections"][0]["items"][0]["refs"], json!(["issue:p1:i1"]));
    assert!(
        !output.contains("A recorded issue."),
        "the host result never echoes source content: {output}"
    );

    session.end_host_turn("ra-1").unwrap();
    session.prompt(&input).unwrap();
    let mut late = None;
    for _ in 0..50 {
        match session.next(Duration::from_secs(2)).unwrap() {
            Some(EngineEvent::Tool {
                name,
                is_error,
                output,
                ..
            }) if name == "monkey.submit_root_answer" => {
                late = Some((is_error, output));
            }
            Some(EngineEvent::Settled) => break,
            Some(EngineEvent::Failed { .. }) => break,
            _ => {}
        }
    }
    let (is_error, output) = late.expect("the cleared context refuses the tool call");
    assert!(is_error, "{output}");
    assert!(
        output.contains("root answer turn context is missing or stale"),
        "{output}"
    );
    let seen_rows = seen.lock().unwrap().clone();
    assert_eq!(seen_rows.len(), 2);
    assert_eq!(seen_rows[1].1, None);
}
