//! Codex's `exec --json` lines, mapped to Monkey's event model.
//!
//! No product rule lives here: one JSON line becomes zero or more
//! [`EngineEvent`]s plus, on a terminal turn event, the metadata a session or
//! dispatch needs. Codex `exec` is one process per turn: `thread.started`
//! carries the thread id, `item.*` carries tool, reasoning and message items,
//! and `turn.completed` / `turn.failed` / `error` ends it.

use std::collections::BTreeMap;

use monkey_app::EngineEvent;
use serde_json::Value;

/// What a terminal turn event said.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultInfo {
    /// The last completed `agent_message` in this turn, when there was one.
    pub text: String,
    pub is_error: bool,
    pub error: Option<String>,
    /// Codex `exec --json` reports token usage, not dollars; kept for the rare
    /// event that does report a dollar total.
    pub cost_usd: Option<f64>,
    pub tokens: Option<u64>,
    pub session_id: Option<String>,
}

/// One line's worth of events, and its result when the line ended the turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Step {
    pub events: Vec<EngineEvent>,
    pub result: Option<ResultInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolCall {
    name: String,
    summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Started,
    Updated,
    Completed,
}

/// Per-turn projection state: whether the turn started, the Codex thread id,
/// the last completed agent message, and the calls that are running.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Projection {
    turn_started: bool,
    session_id: Option<String>,
    last_text: Option<String>,
    tool_calls: BTreeMap<String, ToolCall>,
}

impl Projection {
    pub fn new() -> Projection {
        Projection::default()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Projects one decoded `codex exec --json` line.
    pub fn line(&mut self, value: &Value) -> Step {
        let mut step = Step::default();
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "thread.started" => {
                if let Some(thread) = value.get("thread_id").and_then(Value::as_str)
                    && !thread.is_empty()
                {
                    self.session_id = Some(thread.to_string());
                }
            }
            "turn.started" => {
                self.start(&mut step);
                self.last_text = None;
                self.tool_calls.clear();
            }
            "item.started" => self.item(value, Phase::Started, &mut step),
            "item.updated" => self.item(value, Phase::Updated, &mut step),
            "item.completed" => self.item(value, Phase::Completed, &mut step),
            "turn.completed" => self.turn_completed(value, &mut step),
            "turn.failed" => self.turn_failed(value, &mut step),
            "error" => self.error(value, &mut step),
            _ => {}
        }
        step
    }

    fn start(&mut self, step: &mut Step) {
        if !self.turn_started {
            self.turn_started = true;
            step.events.push(EngineEvent::Started);
        }
    }

    fn item(&mut self, value: &Value, phase: Phase, step: &mut Step) {
        let item = value.get("item").unwrap_or(&Value::Null);
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let kind = item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "agent_message" => {
                if phase != Phase::Completed {
                    return;
                }
                let Some(text) = item.get("text").and_then(Value::as_str) else {
                    return;
                };
                if text.is_empty() {
                    return;
                }
                self.start(step);
                self.last_text = Some(text.to_string());
                step.events.push(EngineEvent::Text {
                    id,
                    text: text.to_string(),
                });
            }
            "reasoning" => {
                if phase != Phase::Completed {
                    return;
                }
                let Some(text) = item.get("text").and_then(Value::as_str) else {
                    return;
                };
                if text.trim().is_empty() {
                    return;
                }
                self.start(step);
                step.events.push(EngineEvent::ThinkingDelta {
                    id,
                    text: text.to_string(),
                });
            }
            "command_execution" => self.command(item, phase, id, step),
            "file_change" => self.file_change(item, phase, id, step),
            "mcp_tool_call" => self.mcp(item, phase, id, step),
            "web_search" => self.web_search(item, phase, id, step),
            "tool_call" => self.tool_call(item, phase, id, step),
            _ => {}
        }
    }

    fn command(&mut self, item: &Value, phase: Phase, id: String, step: &mut Step) {
        let command = item
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let output = item
            .get("aggregated_output")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match phase {
            Phase::Started => {
                self.start(step);
                let summary = shorten(&command);
                self.tool_calls.insert(
                    id.clone(),
                    ToolCall {
                        name: "command_execution".to_string(),
                        summary: summary.clone(),
                    },
                );
                step.events.push(EngineEvent::ToolStarted {
                    call: id,
                    name: "command_execution".to_string(),
                    summary,
                });
            }
            Phase::Updated => {
                if !output.is_empty() {
                    step.events.push(EngineEvent::ToolUpdate { call: id, output });
                }
            }
            Phase::Completed => {
                self.start(step);
                let known = self.tool_calls.remove(&id);
                let name = known
                    .as_ref()
                    .map(|call| call.name.clone())
                    .unwrap_or_else(|| "command_execution".to_string());
                let summary = known
                    .map(|call| call.summary)
                    .unwrap_or_else(|| shorten(&command));
                let exit_code = item
                    .get("exit_code")
                    .and_then(Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok());
                let is_error = matches!(status, "failed" | "declined")
                    || exit_code.is_some_and(|code| code != 0);
                step.events.push(EngineEvent::Tool {
                    call: id,
                    name,
                    command: if command.is_empty() {
                        summary
                    } else {
                        command
                    },
                    output,
                    is_error,
                    duration_ms: None,
                    exit_code,
                });
            }
        }
    }

    fn file_change(&mut self, item: &Value, phase: Phase, id: String, step: &mut Step) {
        let changes = item.get("changes").and_then(Value::as_array);
        let summary = changes
            .map(|changes| {
                changes
                    .iter()
                    .filter_map(|change| {
                        let path = change.get("path").and_then(Value::as_str)?;
                        let kind = change
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("update");
                        Some(format!("{kind} {path}"))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|summary| !summary.is_empty())
            .map(|summary| shorten(&summary))
            .unwrap_or_else(|| "file_change".to_string());
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match phase {
            Phase::Started => {
                self.start(step);
                self.tool_calls.insert(
                    id.clone(),
                    ToolCall {
                        name: "file_change".to_string(),
                        summary: summary.clone(),
                    },
                );
                step.events.push(EngineEvent::ToolStarted {
                    call: id,
                    name: "file_change".to_string(),
                    summary,
                });
            }
            Phase::Updated => {}
            Phase::Completed => {
                self.start(step);
                let known = self.tool_calls.remove(&id);
                let name = known
                    .as_ref()
                    .map(|call| call.name.clone())
                    .unwrap_or_else(|| "file_change".to_string());
                let command = known
                    .map(|call| call.summary)
                    .unwrap_or_else(|| summary.clone());
                step.events.push(EngineEvent::Tool {
                    call: id,
                    name,
                    command,
                    output: summary,
                    is_error: status == "failed",
                    duration_ms: None,
                    exit_code: None,
                });
            }
        }
    }

    fn mcp(&mut self, item: &Value, phase: Phase, id: String, step: &mut Step) {
        let server = item
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tool = item
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = match (server.is_empty(), tool.is_empty()) {
            (false, false) => format!("{server}.{tool}"),
            (false, true) => server.to_string(),
            (true, false) => tool.to_string(),
            (true, true) => "mcp_tool_call".to_string(),
        };
        let summary = summarize(item.get("arguments").unwrap_or(&Value::Null));
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match phase {
            Phase::Started => {
                self.start(step);
                self.tool_calls.insert(
                    id.clone(),
                    ToolCall {
                        name: name.clone(),
                        summary: summary.clone(),
                    },
                );
                step.events.push(EngineEvent::ToolStarted {
                    call: id,
                    name,
                    summary,
                });
            }
            Phase::Updated => {
                if let Some(output) = mcp_output(item)
                    && !output.is_empty()
                {
                    step.events.push(EngineEvent::ToolUpdate { call: id, output });
                }
            }
            Phase::Completed => {
                self.start(step);
                let known = self.tool_calls.remove(&id);
                let name = known
                    .as_ref()
                    .map(|call| call.name.clone())
                    .unwrap_or(name);
                let command = known
                    .map(|call| call.summary)
                    .unwrap_or_else(|| summary.clone());
                let output = mcp_output(item).unwrap_or_default();
                let is_error = status == "failed" || item.get("error").is_some_and(|v| !v.is_null());
                step.events.push(EngineEvent::Tool {
                    call: id,
                    name,
                    command,
                    output,
                    is_error,
                    duration_ms: None,
                    exit_code: None,
                });
            }
        }
    }

    fn web_search(&mut self, item: &Value, phase: Phase, id: String, step: &mut Step) {
        let query = item
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match phase {
            Phase::Started => {
                self.start(step);
                let summary = shorten(&query);
                self.tool_calls.insert(
                    id.clone(),
                    ToolCall {
                        name: "web_search".to_string(),
                        summary: summary.clone(),
                    },
                );
                step.events.push(EngineEvent::ToolStarted {
                    call: id,
                    name: "web_search".to_string(),
                    summary,
                });
            }
            Phase::Updated => {}
            Phase::Completed => {
                self.start(step);
                let known = self.tool_calls.remove(&id);
                let name = known
                    .as_ref()
                    .map(|call| call.name.clone())
                    .unwrap_or_else(|| "web_search".to_string());
                let command = known
                    .map(|call| call.summary)
                    .unwrap_or_else(|| shorten(&query));
                let output = item
                    .get("results")
                    .filter(|results| !results.is_null())
                    .map(|results| results.to_string())
                    .unwrap_or_default();
                step.events.push(EngineEvent::Tool {
                    call: id,
                    name,
                    command,
                    output,
                    is_error: false,
                    duration_ms: None,
                    exit_code: None,
                });
            }
        }
    }

    fn tool_call(&mut self, item: &Value, phase: Phase, id: String, step: &mut Step) {
        let tool = item
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_string();
        match phase {
            Phase::Started => {
                self.start(step);
                self.tool_calls.insert(
                    id.clone(),
                    ToolCall {
                        name: tool.clone(),
                        summary: String::new(),
                    },
                );
                step.events.push(EngineEvent::ToolStarted {
                    call: id,
                    name: tool,
                    summary: String::new(),
                });
            }
            Phase::Updated => {}
            Phase::Completed => {
                self.start(step);
                let name = self
                    .tool_calls
                    .remove(&id)
                    .map(|call| call.name)
                    .unwrap_or(tool);
                step.events.push(EngineEvent::Tool {
                    call: id,
                    name,
                    command: String::new(),
                    output: String::new(),
                    is_error: false,
                    duration_ms: None,
                    exit_code: None,
                });
            }
        }
    }

    fn turn_completed(&mut self, value: &Value, step: &mut Step) {
        self.start(step);
        let tokens = usage_tokens(value.get("usage"));
        let cost_usd = value
            .get("total_cost_usd")
            .and_then(Value::as_f64)
            .or_else(|| value.get("cost_usd").and_then(Value::as_f64));
        let text = self.last_text.clone().unwrap_or_default();
        step.events.push(EngineEvent::Settled);
        step.result = Some(ResultInfo {
            text,
            is_error: false,
            error: None,
            cost_usd,
            tokens,
            session_id: self.session_id.clone(),
        });
        self.finish();
    }

    fn turn_failed(&mut self, value: &Value, step: &mut Step) {
        self.start(step);
        let message = value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .or_else(|| value.get("message").and_then(Value::as_str))
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .unwrap_or("Codex CLI turn failed")
            .to_string();
        step.events.push(EngineEvent::Failed {
            message: message.clone(),
        });
        step.result = Some(ResultInfo {
            text: self.last_text.clone().unwrap_or_default(),
            is_error: true,
            error: Some(message),
            cost_usd: None,
            tokens: None,
            session_id: self.session_id.clone(),
        });
        self.finish();
    }

    fn error(&mut self, value: &Value, step: &mut Step) {
        self.start(step);
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .unwrap_or("Codex CLI reported an error")
            .to_string();
        step.events.push(EngineEvent::Failed {
            message: message.clone(),
        });
        step.result = Some(ResultInfo {
            text: self.last_text.clone().unwrap_or_default(),
            is_error: true,
            error: Some(message),
            cost_usd: None,
            tokens: None,
            session_id: self.session_id.clone(),
        });
        self.finish();
    }

    fn finish(&mut self) {
        self.turn_started = false;
        self.last_text = None;
        self.tool_calls.clear();
    }
}

fn usage_tokens(usage: Option<&Value>) -> Option<u64> {
    let usage = usage?.as_object()?;
    let mut total = 0u64;
    for key in ["input_tokens", "output_tokens"] {
        total = total.saturating_add(usage.get(key).and_then(Value::as_u64).unwrap_or(0));
    }
    Some(total)
}

fn mcp_output(item: &Value) -> Option<String> {
    if let Some(error) = item.get("error").filter(|error| !error.is_null()) {
        if let Some(message) = error.get("message").and_then(Value::as_str) {
            return Some(message.to_string());
        }
        return Some(error.to_string());
    }
    let result = item.get("result").filter(|result| !result.is_null())?;
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        let text = content
            .iter()
            .filter_map(content_text)
            .collect::<Vec<_>>()
            .join("");
        if !text.is_empty() {
            return Some(text);
        }
    }
    if let Some(structured) = result.get("structured_content").filter(|value| !value.is_null()) {
        return Some(structured.to_string());
    }
    Some(result.to_string())
}

fn content_text(block: &Value) -> Option<String> {
    match block {
        Value::String(text) => Some(text.clone()),
        other => other
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

/// What a tool is about to do, short enough for a live row.
fn summarize(input: &Value) -> String {
    if input.is_null() {
        return String::new();
    }
    let text = [
        "command",
        "file_path",
        "path",
        "pattern",
        "query",
        "url",
        "description",
        "prompt",
    ]
    .iter()
    .find_map(|key| input.get(*key).and_then(Value::as_str))
    .map(str::to_string)
    .unwrap_or_else(|| input.to_string());
    shorten(&text)
}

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
    use serde_json::json;

    use super::*;

    #[test]
    fn one_codex_turn_maps_thinking_text_tools_and_settled() {
        let mut projection = Projection::new();
        let lines = [
            json!({"type":"thread.started","thread_id":"0199a213-81c0-7800-8aa1-bbab2a035a53"}),
            json!({"type":"turn.started"}),
            json!({"type":"item.started","item":{"id":"item_1","type":"reasoning","text":"Looking around"}}),
            json!({"type":"item.completed","item":{"id":"item_1","type":"reasoning","text":"Looking around"}}),
            json!({"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}),
            json!({"type":"item.updated","item":{"id":"item_2","type":"command_execution","command":"bash -lc ls","aggregated_output":"file1\n","status":"in_progress"}}),
            json!({"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"bash -lc ls","aggregated_output":"file1\nfile2\n","exit_code":0,"status":"completed"}}),
            json!({"type":"item.completed","item":{"id":"item_3","type":"file_change","changes":[{"path":"notes.txt","kind":"add"}],"status":"completed"}}),
            json!({"type":"item.started","item":{"id":"item_4","type":"mcp_tool_call","server":"monkey","tool":"file_issue","arguments":{"title":"Bug"},"status":"in_progress"}}),
            json!({"type":"item.completed","item":{"id":"item_4","type":"mcp_tool_call","server":"monkey","tool":"file_issue","arguments":{"title":"Bug"},"result":{"content":[{"type":"text","text":"filed"}]},"status":"completed"}}),
            json!({"type":"item.started","item":{"id":"item_5","type":"web_search","query":"codex exec json","call_id":"ws_1"}}),
            json!({"type":"item.completed","item":{"id":"item_5","type":"web_search","query":"codex exec json","call_id":"ws_1","results":[{"title":"Docs"}]}}),
            json!({"type":"item.completed","item":{"id":"item_6","type":"agent_message","text":"Done."}}),
            json!({"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":25,"reasoning_output_tokens":5}}),
        ];
        let mut steps = Vec::new();
        for line in &lines {
            steps.push(projection.line(line));
        }
        let events: Vec<EngineEvent> = steps
            .iter()
            .flat_map(|step| step.events.clone())
            .collect();
        assert_eq!(events.first(), Some(&EngineEvent::Started));
        assert!(events.contains(&EngineEvent::ThinkingDelta {
            id: "item_1".into(),
            text: "Looking around".into(),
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
        assert!(events.iter().any(|event| matches!(
            event,
            EngineEvent::Tool { call, name, output, .. }
                if call == "item_3" && name == "file_change" && output == "add notes.txt"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            EngineEvent::Tool { call, name, output, is_error: false, .. }
                if call == "item_4" && name == "monkey.file_issue" && output == "filed"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            EngineEvent::Tool { call, name, command, .. }
                if call == "item_5" && name == "web_search" && command == "codex exec json"
        )));
        assert!(events.contains(&EngineEvent::Text {
            id: "item_6".into(),
            text: "Done.".into(),
        }));
        assert_eq!(events.last(), Some(&EngineEvent::Settled));
        let result = steps.last().unwrap().result.clone().unwrap();
        assert_eq!(result.text, "Done.");
        assert!(!result.is_error);
        assert_eq!(result.tokens, Some(125));
        assert_eq!(result.cost_usd, None);
        assert_eq!(projection.session_id(), Some("0199a213-81c0-7800-8aa1-bbab2a035a53"));
    }

    #[test]
    fn a_nonzero_command_exit_carries_its_code_and_leaves_duration_unset() {
        let mut projection = Projection::new();
        let started = projection.line(&json!({
            "type":"item.started",
            "item":{"id":"item_2","type":"command_execution","command":"false","status":"in_progress"}
        }));
        assert!(started.events.contains(&EngineEvent::ToolStarted {
            call: "item_2".into(),
            name: "command_execution".into(),
            summary: "false".into(),
        }));
        let completed = projection.line(&json!({
            "type":"item.completed",
            "item":{"id":"item_2","type":"command_execution","command":"false","aggregated_output":"boom","exit_code":7,"status":"completed"}
        }));
        assert_eq!(
            completed.events,
            vec![EngineEvent::Tool {
                call: "item_2".into(),
                name: "command_execution".into(),
                command: "false".into(),
                output: "boom".into(),
                is_error: true,
                duration_ms: None,
                exit_code: Some(7),
            }]
        );
    }

    #[test]
    fn a_file_change_has_no_exit_code_or_duration() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({
            "type":"item.completed",
            "item":{"id":"item_3","type":"file_change","status":"completed","changes":[{"path":"a.txt","kind":"add"}]}
        }));
        assert_eq!(
            step.events,
            vec![
                EngineEvent::Started,
                EngineEvent::Tool {
                    call: "item_3".into(),
                    name: "file_change".into(),
                    command: "add a.txt".into(),
                    output: "add a.txt".into(),
                    is_error: false,
                    duration_ms: None,
                    exit_code: None,
                },
            ]
        );
    }

    #[test]
    fn turn_failed_and_error_lines_fail_the_turn() {
        let mut projection = Projection::new();
        let failed = projection.line(&json!({
            "type":"turn.failed",
            "error":{"message":"stopped by Codex"}
        }));
        assert_eq!(
            failed.events.last(),
            Some(&EngineEvent::Failed {
                message: "stopped by Codex".into()
            })
        );
        assert_eq!(failed.result.unwrap().error.as_deref(), Some("stopped by Codex"));

        let mut projection = Projection::new();
        let error = projection.line(&json!({"type":"error","message":"stream broke"}));
        assert_eq!(
            error.events.last(),
            Some(&EngineEvent::Failed {
                message: "stream broke".into()
            })
        );
        assert!(error.result.unwrap().is_error);
    }

    #[test]
    fn unknown_event_types_are_ignored() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({"type":"future.event","payload":1}));
        assert!(step.events.is_empty());
        assert!(step.result.is_none());
    }
}
