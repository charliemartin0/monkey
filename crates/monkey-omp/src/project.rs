//! omp's frames, read as what the use cases understand.
//!
//! No rule lives here: one frame becomes zero or more [`EngineEvent`]s, and the
//! shapes it reads are the ones the spike recorded in
//! `handoffs/MONK-14/frames-fanout-trimmed.jsonl`.

use std::collections::BTreeMap;

use monkey_app::{AskDraft, AskKind, EngineEvent, Subagent};
use monkey_domain::Id;
use serde_json::Value;

use crate::codec::UiRequest;

/// Dialog methods that ask the person something we can carry.
pub fn ask_kind(method: &str) -> Option<AskKind> {
    match method {
        "select" => Some(AskKind::Select),
        "confirm" => Some(AskKind::Confirm),
        "input" => Some(AskKind::Input),
        "editor" => Some(AskKind::Editor),
        _ => None,
    }
}

/// Dialogs that need no answer, or one this build cannot give: a form is
/// cancelled rather than rendered half-way.
pub fn is_dismissed(method: &str) -> bool {
    matches!(
        method,
        "notify"
            | "setStatus"
            | "setWidget"
            | "setTitle"
            | "set_editor_text"
            | "open_url"
            | "form"
            | "ask"
            | "cancel"
    )
}

/// One dialog as an ask, when it is one we can answer. A permission request is
/// answered by the adapter and never becomes an ask.
pub fn draft(id: Id, ui: &UiRequest) -> Option<AskDraft> {
    if ui.is_approval() {
        return None;
    }
    let kind = ask_kind(&ui.method)?;
    let title = ui
        .title()
        .map(str::to_string)
        .or_else(|| ui.message().map(str::to_string))
        .unwrap_or_else(|| ui.method.clone());
    let detail = match kind {
        AskKind::Confirm => ui.message().map(str::to_string),
        _ => ui
            .raw
            .get("placeholder")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    Some(AskDraft {
        id,
        kind,
        title,
        detail,
        options: ui.options(),
    })
}

/// The crew roster as lifecycle frames report it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Projection {
    roster: BTreeMap<String, Subagent>,
    /// What each running call said it was about to do, kept from its start
    /// frame: the end frame names the call but does not repeat its arguments.
    commands: BTreeMap<String, String>,
}

impl Projection {
    pub fn new() -> Projection {
        Projection::default()
    }

    /// Every crew member the session has reported, in order.
    pub fn roster(&self) -> Vec<Subagent> {
        self.roster.values().cloned().collect()
    }

    /// What one session event means to monkey.
    pub fn event(&mut self, value: &Value) -> Vec<EngineEvent> {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "agent_start" => vec![EngineEvent::Started],
            "message_update" => {
                let update = value.get("assistantMessageEvent");
                match update
                    .and_then(|update| update.get("type"))
                    .and_then(Value::as_str)
                {
                    Some("text_delta") => update
                        .and_then(|update| update.get("delta"))
                        .and_then(Value::as_str)
                        .map(|text| {
                            vec![EngineEvent::TextDelta {
                                id: message_id(value),
                                text: text.to_string(),
                            }]
                        })
                        .unwrap_or_default(),
                    Some("thinking_delta") => update
                        .and_then(|update| update.get("delta"))
                        .and_then(Value::as_str)
                        .map(|text| {
                            vec![EngineEvent::ThinkingDelta {
                                id: message_id(value),
                                text: text.to_string(),
                            }]
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                }
            }
            "message_end" => {
                let message = value.get("message");
                if message
                    .and_then(|message| message.get("role"))
                    .and_then(Value::as_str)
                    != Some("assistant")
                {
                    return Vec::new();
                }
                let mut events = thinking_events(value);
                let text = message.map(message_text).unwrap_or_default();
                if !text.trim().is_empty() {
                    events.push(EngineEvent::Text {
                        id: message_id(value),
                        text,
                    });
                }
                events
            }
            "tool_execution_start" => {
                let call = call_id(value);
                let summary = tool_start_summary(value);
                self.commands.insert(call.clone(), summary.clone());
                vec![EngineEvent::ToolStarted {
                    call,
                    name: tool_name(value),
                    summary,
                }]
            }
            // A running tool repeats its output so far rather than appending a
            // piece, so this is a snapshot to replace the last one.
            "tool_execution_update" => vec![EngineEvent::ToolUpdate {
                call: call_id(value),
                output: result_text(value.get("partialResult").unwrap_or(&Value::Null)),
            }],
            "tool_execution_end" => {
                let call = call_id(value);
                let result = value.get("result").unwrap_or(&Value::Null);
                vec![EngineEvent::Tool {
                    call: call.clone(),
                    name: tool_name(value),
                    command: self.commands.remove(&call).unwrap_or_default(),
                    output: result_text(result),
                    is_error: value
                        .get("isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    duration_ms: tool_duration_ms(result),
                    exit_code: tool_exit_code(result),
                }]
            }
            "prompt_result" => {
                let status = value
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if status != "error" {
                    return Vec::new();
                }
                let message = value
                    .get("error")
                    .and_then(|error| error.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("the engine failed this turn without saying why");
                vec![EngineEvent::Failed {
                    message: message.to_string(),
                }]
            }
            "session_settled" => vec![EngineEvent::Settled],
            "notice" => {
                let level = value
                    .get("level")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if level != "error" {
                    return Vec::new();
                }
                let message = value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the engine reported an error");
                vec![EngineEvent::Failed {
                    message: message.to_string(),
                }]
            }
            "rpc_frame_error" => vec![EngineEvent::Failed {
                message: value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("a frame was too large to carry")
                    .to_string(),
            }],
            "subagent_lifecycle" => {
                let payload = value.get("payload").unwrap_or(&Value::Null);
                let Some(id) = payload.get("id").and_then(Value::as_str) else {
                    return Vec::new();
                };
                let member = Subagent {
                    id: id.to_string(),
                    agent: payload
                        .get("agent")
                        .and_then(Value::as_str)
                        .unwrap_or("task")
                        .to_string(),
                    status: payload
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("started")
                        .to_string(),
                    session_file: payload
                        .get("sessionFile")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                };
                self.roster.insert(member.id.clone(), member.clone());
                vec![EngineEvent::Subagents(vec![member])]
            }
            _ => Vec::new(),
        }
    }
}

/// The finished thinking blocks of an assistant `message_end`, each with the
/// duration omp stamped on it when it measured one. A message that is not a
/// finished assistant turn has none.
pub(crate) fn thinking_events(value: &Value) -> Vec<EngineEvent> {
    let Some(message) = value.get("message") else {
        return Vec::new();
    };
    if message.get("role").and_then(Value::as_str) != Some("assistant") {
        return Vec::new();
    }
    let id = message_id(value);
    message
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("thinking"))
                .filter_map(|block| {
                    let thinking = block.get("thinking").and_then(Value::as_str)?;
                    if thinking.trim().is_empty() {
                        return None;
                    }
                    Some(EngineEvent::Thinking {
                        id: id.clone(),
                        text: thinking.to_string(),
                        duration_ms: duration_ms_of(block.get("duration")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The prose of one message: its text blocks, joined. Tool calls and thinking
/// are not invented into text.
fn message_text(message: &Value) -> String {
    message
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// A millisecond duration from a JSON number, rounded when the engine gives a
/// fractional millisecond. Anything negative or not a number is absent.
fn duration_ms_of(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|ms| ms.is_finite() && *ms >= 0.0)
                .map(|ms| ms.round() as u64)
        }),
        _ => None,
    }
}

/// How long omp says a tool ran, from the result details it stamps for the
/// tool when it does (`wallTimeMs` for bash, `durationMs` for eval, the job
/// total for task/wait). Absent when the tool reported none.
pub(crate) fn tool_duration_ms(result: &Value) -> Option<u64> {
    let details = result.get("details")?;
    ["wallTimeMs", "durationMs", "totalDurationMs"]
        .iter()
        .find_map(|key| duration_ms_of(details.get(*key)))
}

/// The process exit code omp reported for a tool call, when it reported one.
pub(crate) fn tool_exit_code(result: &Value) -> Option<i32> {
    let code = result.get("details")?.get("exitCode")?.as_i64()?;
    i32::try_from(code).ok()
}

/// What a tool is about to do, short enough for a live row. The start frame
/// carries only the arguments worth summarising (`command`, `path`); anything
/// else is left out rather than dumped.
fn tool_start_summary(value: &Value) -> String {
    let args = value.get("args");
    let text = args
        .and_then(|args| args.get("command").and_then(Value::as_str))
        .or_else(|| args.and_then(|args| args.get("path").and_then(Value::as_str)))
        .or_else(|| value.get("intent").and_then(Value::as_str))
        .unwrap_or_default();
    shorten(text)
}

/// The engine's name for the message a frame belongs to, when it gave one.
fn message_id(value: &Value) -> String {
    value
        .get("messageId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn call_id(value: &Value) -> String {
    value
        .get("toolCallId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn tool_name(value: &Value) -> String {
    value
        .get("toolName")
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_string()
}

/// Everything a tool result carries as text, in full: the live route bounds
/// what a poll carries, the transcript keeps every line.
fn result_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// One line, at most 200 characters, ending in an ellipsis when cut.
fn shorten(text: &str) -> String {
    let text = text.trim();
    let short: String = text.chars().take(200).collect();
    if text.chars().count() > 200 {
        format!("{short}…")
    } else {
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn the_approval_frame() -> UiRequest {
        let value = json!({
            "type": "extension_ui_request",
            "id": "15f4453fd0a6bd40",
            "method": "select",
            "title": "Allow tool: bash\nCommand: echo monkey-rpc-approval-ok",
            "options": ["Approve", "Approve bash for this session", "Deny"],
            "approval": true
        });
        UiRequest {
            id: value["id"].as_str().unwrap().to_string(),
            method: value["method"].as_str().unwrap().to_string(),
            raw: value,
        }
    }

    #[test]
    fn a_permission_select_never_becomes_an_ask() {
        let ui = the_approval_frame();
        assert!(draft(Id::parse(ui.id.clone()).unwrap(), &ui).is_none());
    }

    #[test]
    fn thinking_delta_is_not_answer_text() {
        let mut projection = Projection::new();
        let events = projection.event(&json!({
            "type": "message_update",
            "messageId": "msg-1",
            "assistantMessageEvent": {"type": "thinking_delta", "delta": "considering"}
        }));
        assert_eq!(events, vec![EngineEvent::ThinkingDelta { id: "msg-1".into(), text: "considering".into() }]);
    }

    #[test]
    fn a_form_is_dismissed_rather_than_half_answered() {
        assert!(is_dismissed("form"));
        assert!(is_dismissed("setWidget"));
        assert!(!is_dismissed("select"));
        assert!(ask_kind("form").is_none());
    }

    #[test]
    fn a_settled_session_ends_the_turn() {
        let mut projection = Projection::new();
        assert_eq!(
            projection.event(&json!({ "type": "session_settled" })),
            vec![EngineEvent::Settled]
        );
        assert!(
            projection
                .event(&json!({ "type": "advisor_cost_changed" }))
                .is_empty()
        );
    }

    #[test]
    fn an_assistant_message_becomes_text_and_a_thought_does_not() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "message_end",
            "messageId": "msg-14",
            "message": {
                "role": "assistant",
                "stopReason": "stop",
                "content": [
                    { "type": "thinking", "thinking": "not the answer" },
                    { "type": "text", "text": "the answer" }
                ]
            }
        });
        assert_eq!(
            projection.event(&frame),
            vec![
                EngineEvent::Thinking {
                    id: "msg-14".to_string(),
                    text: "not the answer".to_string(),
                    duration_ms: None,
                },
                EngineEvent::Text {
                    id: "msg-14".to_string(),
                    text: "the answer".to_string()
                },
            ]
        );
    }

    #[test]
    fn a_finished_thought_carries_the_duration_omp_stamped_on_it() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "message_end",
            "messageId": "msg-4",
            "message": {
                "role": "assistant",
                "content": [
                    { "type": "thinking", "thinking": "weighing the retry path", "duration": 860 },
                    { "type": "text", "text": "done" }
                ]
            }
        });
        assert_eq!(
            projection.event(&frame),
            vec![
                EngineEvent::Thinking {
                    id: "msg-4".to_string(),
                    text: "weighing the retry path".to_string(),
                    duration_ms: Some(860),
                },
                EngineEvent::Text {
                    id: "msg-4".to_string(),
                    text: "done".to_string(),
                },
            ]
        );
    }

    #[test]
    fn a_tool_end_carries_omp_duration_and_exit_when_it_reported_them() {
        let mut projection = Projection::new();
        projection.event(&json!({
            "type": "tool_execution_start",
            "toolCallId": "c1",
            "toolName": "bash",
            "args": { "command": "false" }
        }));
        let failed = json!({
            "type": "tool_execution_end",
            "toolCallId": "c1",
            "toolName": "bash",
            "isError": true,
            "result": {
                "content": [{ "type": "text", "text": "boom" }],
                "details": { "wallTimeMs": 700.4, "exitCode": 3 }
            }
        });
        assert_eq!(
            projection.event(&failed),
            vec![EngineEvent::Tool {
                call: "c1".to_string(),
                name: "bash".to_string(),
                command: "false".to_string(),
                output: "boom".to_string(),
                is_error: true,
                duration_ms: Some(700),
                exit_code: Some(3),
            }]
        );
    }

    #[test]
    fn a_tool_end_without_engine_metrics_leaves_them_unset() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "tool_execution_end",
            "toolCallId": "c2",
            "toolName": "read",
            "isError": false,
            "result": { "content": [{ "type": "text", "text": "ok" }] }
        });
        assert_eq!(
            projection.event(&frame),
            vec![EngineEvent::Tool {
                call: "c2".to_string(),
                name: "read".to_string(),
                command: String::new(),
                output: "ok".to_string(),
                is_error: false,
                duration_ms: None,
                exit_code: None,
            }]
        );
    }

    #[test]
    fn a_delta_carries_the_name_of_the_message_it_belongs_to() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "message_update",
            "messageId": "msg-2",
            "message": { "role": "assistant", "content": [] },
            "assistantMessageEvent": { "type": "text_delta", "contentIndex": 0, "delta": "ok" }
        });
        assert_eq!(
            projection.event(&frame),
            vec![EngineEvent::TextDelta {
                id: "msg-2".to_string(),
                text: "ok".to_string()
            }]
        );
    }

    #[test]
    fn a_failed_prompt_is_a_failure_with_the_provider_message() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "prompt_result",
            "id": "p1",
            "agentInvoked": true,
            "status": "error",
            "error": { "message": "401 invalid x-api-key", "retryable": false }
        });
        assert_eq!(
            projection.event(&frame),
            vec![EngineEvent::Failed {
                message: "401 invalid x-api-key".to_string()
            }]
        );
    }

    #[test]
    fn lifecycle_frames_build_the_roster() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "subagent_lifecycle",
            "payload": {
                "id": "PyLines",
                "agent": "task",
                "status": "started",
                "index": 0,
                "sessionFile": "/tmp/PyLines.jsonl"
            }
        });
        let events = projection.event(&frame);
        assert_eq!(events.len(), 1);
        assert_eq!(projection.roster().len(), 1);
        assert_eq!(projection.roster()[0].id, "PyLines");
        assert_eq!(projection.roster()[0].status, "started");
    }

    #[test]
    fn a_started_tool_names_its_call_and_what_it_is_about_to_do() {
        let mut projection = Projection::new();
        let frame = json!({
            "type": "tool_execution_start",
            "toolCallId": "toolu_123",
            "toolName": "bash",
            "startedAt": "2026-12-14T10:00:00.000Z",
            "args": { "command": "ls -la" }
        });
        assert_eq!(
            projection.event(&frame),
            vec![EngineEvent::ToolStarted {
                call: "toolu_123".to_string(),
                name: "bash".to_string(),
                summary: "ls -la".to_string(),
            }]
        );

        // The end frame names the same call, and the command is the one its own
        // start frame carried: the end frame does not repeat the arguments.
        let end = json!({
            "type": "tool_execution_end",
            "toolCallId": "toolu_123",
            "toolName": "bash",
            "isError": false,
            "result": { "content": [{ "type": "text", "text": "total 0" }] }
        });
        assert_eq!(
            projection.event(&end),
            vec![EngineEvent::Tool {
                call: "toolu_123".to_string(),
                name: "bash".to_string(),
                command: "ls -la".to_string(),
                output: "total 0".to_string(),
                is_error: false,
                duration_ms: None,
                exit_code: None,
            }]
        );
    }

    #[test]
    fn a_tool_with_only_a_path_or_an_intent_still_gets_a_summary() {
        let mut projection = Projection::new();
        let read = json!({
            "type": "tool_execution_start",
            "toolCallId": "c1",
            "toolName": "read",
            "args": { "path": "src/main.rs" }
        });
        match projection.event(&read).as_slice() {
            [EngineEvent::ToolStarted { summary, .. }] => assert_eq!(summary, "src/main.rs"),
            other => panic!("unexpected events: {other:?}"),
        }
        let intent = json!({
            "type": "tool_execution_start",
            "toolCallId": "c2",
            "toolName": "task",
            "intent": "split the file by language"
        });
        match projection.event(&intent).as_slice() {
            [EngineEvent::ToolStarted { summary, .. }] => {
                assert_eq!(summary, "split the file by language")
            }
            other => panic!("unexpected events: {other:?}"),
        }
    }

    #[test]
    fn a_tool_result_is_carried_whole_and_an_update_is_a_snapshot() {
        let mut projection = Projection::new();
        let long = "x".repeat(400);
        let end = json!({
            "type": "tool_execution_end",
            "toolCallId": "c9",
            "toolName": "bash",
            "isError": false,
            "result": { "content": [{ "type": "text", "text": long }] }
        });
        match projection.event(&end).as_slice() {
            [
                EngineEvent::Tool {
                    name,
                    output,
                    is_error,
                    ..
                },
            ] => {
                assert_eq!(name, "bash");
                assert!(!is_error);
                assert_eq!(output.chars().count(), 400, "nothing is cut for a row");
            }
            other => panic!("unexpected events: {other:?}"),
        }

        let update = json!({
            "type": "tool_execution_update",
            "toolCallId": "c9",
            "toolName": "bash",
            "args": { "command": "seq 1 40" },
            "partialResult": { "content": [{ "type": "text", "text": "1\n2\n3\n" }] }
        });
        assert_eq!(
            projection.event(&update),
            vec![EngineEvent::ToolUpdate {
                call: "c9".to_string(),
                output: "1\n2\n3\n".to_string(),
            }]
        );
    }
}
