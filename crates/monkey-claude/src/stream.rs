//! Claude Code's stream-json lines, mapped to Monkey's event model.
//!
//! No product rule lives here: one JSON line becomes zero or more
//! [`EngineEvent`]s plus, on `result`, the metadata a session or dispatch needs.

use std::collections::{BTreeMap, BTreeSet};

use monkey_app::EngineEvent;
use serde_json::Value;

/// What a `result` line said. The result line is the end of one turn; it can be
/// followed by another turn only if another user message was queued.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultInfo {
    pub text: String,
    pub is_error: bool,
    pub subtype: String,
    pub cost_usd: Option<f64>,
    pub tokens: Option<u64>,
    pub session_id: Option<String>,
    pub structured: Option<Value>,
}

/// One line's worth of events, and its result when the line was `result`.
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

/// Per-turn projection state: message id for deltas, which calls are running,
/// and whether a thinking stream already covered a message's thought block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Projection {
    turn_started: bool,
    message_id: String,
    thinking_deltas: BTreeSet<String>,
    text_seen: bool,
    tool_calls: BTreeMap<String, ToolCall>,
    session_id: Option<String>,
}

impl Projection {
    pub fn new() -> Projection {
        Projection::default()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Projects one decoded stream-json line.
    pub fn line(&mut self, value: &Value) -> Step {
        let mut step = Step::default();
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "system" => {
                if let Some(session) = value.get("session_id").and_then(Value::as_str)
                    && !session.is_empty()
                {
                    self.session_id = Some(session.to_string());
                }
                if value.get("subtype").and_then(Value::as_str) == Some("init") {
                    self.start(&mut step);
                }
            }
            "stream_event" => self.stream_event(value, &mut step),
            "assistant" => self.assistant(value, &mut step),
            "user" => self.user(value, &mut step),
            "result" => self.result(value, &mut step),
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

    fn stream_event(&mut self, value: &Value, step: &mut Step) {
        let event = value.get("event").unwrap_or(&Value::Null);
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                self.start(step);
                if let Some(id) = event.pointer("/message/id").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    self.message_id = id.to_string();
                }
            }
            Some("content_block_start") => self.start(step),
            Some("content_block_delta") => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta.get("text").and_then(Value::as_str) {
                            self.start(step);
                            step.events.push(EngineEvent::TextDelta {
                                id: self.message_id.clone(),
                                text: text.to_string(),
                            });
                        }
                    }
                    Some("thinking_delta") => {
                        let text = delta
                            .get("thinking")
                            .or_else(|| delta.get("text"))
                            .and_then(Value::as_str);
                        if let Some(text) = text {
                            self.start(step);
                            self.thinking_deltas.insert(self.message_id.clone());
                            step.events.push(EngineEvent::ThinkingDelta {
                                id: self.message_id.clone(),
                                text: text.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn assistant(&mut self, value: &Value, step: &mut Step) {
        if !value.get("parent_tool_use_id").is_none_or(Value::is_null) {
            return;
        }
        self.start(step);
        let message = value.get("message").unwrap_or(&Value::Null);
        let id = message
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.message_id.clone());
        if !id.is_empty() {
            self.message_id = id.clone();
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            return;
        };
        let mut texts = Vec::new();
        for block in content {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        texts.push(text.to_string());
                    }
                }
                Some("thinking") => {
                    if let Some(text) = block.get("thinking").and_then(Value::as_str)
                        && !text.trim().is_empty()
                        && !self.thinking_deltas.contains(&id)
                    {
                        step.events.push(EngineEvent::ThinkingDelta {
                            id: id.clone(),
                            text: text.to_string(),
                        });
                    }
                }
                Some("tool_use") => {
                    let call = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_string();
                    let summary = summarize(block.get("input").unwrap_or(&Value::Null));
                    self.tool_calls.insert(
                        call.clone(),
                        ToolCall {
                            name: name.clone(),
                            summary: summary.clone(),
                        },
                    );
                    step.events.push(EngineEvent::ToolStarted {
                        call,
                        name,
                        summary,
                    });
                }
                _ => {}
            }
        }
        let text = texts.join("");
        if !text.is_empty() {
            self.text_seen = true;
            step.events.push(EngineEvent::Text { id, text });
        }
    }

    fn user(&mut self, value: &Value, step: &mut Step) {
        if !value.get("parent_tool_use_id").is_none_or(Value::is_null) {
            return;
        }
        let Some(content) = value.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        for block in content {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let call = block
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let output = content_text(block.get("content").unwrap_or(&Value::Null));
            let is_error = block
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let known = self.tool_calls.remove(&call);
            let (name, command) = match known {
                Some(call) => (call.name, call.summary),
                None => ("tool".to_string(), String::new()),
            };
            step.events.push(EngineEvent::Tool {
                call,
                name,
                command,
                output,
                is_error,
                duration_ms: None,
                exit_code: None,
            });
        }
    }

    fn result(&mut self, value: &Value, step: &mut Step) {
        self.start(step);
        if let Some(session) = value.get("session_id").and_then(Value::as_str)
            && !session.is_empty()
        {
            self.session_id = Some(session.to_string());
        }
        let text = value
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let subtype = value
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let is_error = value
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || !matches!(subtype.as_str(), "" | "success");
        let cost_usd = value.get("total_cost_usd").and_then(Value::as_f64);
        let tokens = usage_tokens(value.get("usage"));
        let structured = value
            .get("structured_output")
            .filter(|value| !value.is_null())
            .cloned();
        if is_error {
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| (!text.trim().is_empty()).then(|| text.trim().to_string()))
                .or_else(|| errors_text(value))
                .unwrap_or_else(|| {
                    if subtype.is_empty() {
                        "Claude Code failed without saying why".to_string()
                    } else {
                        format!("Claude Code ended with {subtype}")
                    }
                });
            step.events.push(EngineEvent::Failed { message });
        } else {
            if !self.text_seen && !text.trim().is_empty() {
                step.events.push(EngineEvent::Text {
                    id: self.message_id.clone(),
                    text: text.clone(),
                });
            }
            step.events.push(EngineEvent::Settled);
        }
        step.result = Some(ResultInfo {
            text,
            is_error,
            subtype,
            cost_usd,
            tokens,
            session_id: self.session_id.clone(),
            structured,
        });
        self.turn_started = false;
        self.message_id.clear();
        self.thinking_deltas.clear();
        self.text_seen = false;
        self.tool_calls.clear();
    }
}

fn usage_tokens(usage: Option<&Value>) -> Option<u64> {
    let usage = usage?.as_object()?;
    let mut total = 0u64;
    for key in [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ] {
        total = total.saturating_add(usage.get(key).and_then(Value::as_u64).unwrap_or(0));
    }
    Some(total)
}

fn errors_text(value: &Value) -> Option<String> {
    let errors = value.get("errors")?.as_array()?;
    let joined = errors
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("; ");
    (!joined.trim().is_empty()).then_some(joined)
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block {
                Value::String(text) => Some(text.clone()),
                other => other
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
            .collect::<Vec<_>>()
            .join(""),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// What a tool is about to do, short enough for a live row.
fn summarize(input: &Value) -> String {
    let text = [
        "command",
        "file_path",
        "path",
        "pattern",
        "query",
        "url",
        "description",
    ]
    .iter()
    .find_map(|key| input.get(*key).and_then(Value::as_str))
    .map(str::to_string)
    .unwrap_or_else(|| {
        if input.is_null() {
            String::new()
        } else {
            input.to_string()
        }
    });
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
    fn one_claude_turn_maps_to_text_thinking_tool_and_settled() {
        let mut projection = Projection::new();
        let lines = [
            json!({"type":"system","subtype":"init","session_id":"550e8400-e29b-41d4-a716-446655440000"}),
            json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[]}}}),
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me "}}}),
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"check."}}}),
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Look"}}}),
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ing."}}}),
            json!({"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[
                {"type":"thinking","thinking":"Let me check."},
                {"type":"text","text":"Looking."},
                {"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls -la"}}
            ]}}),
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_1","content":"file1\nfile2","is_error":false}
            ]}}),
            json!({"type":"assistant","message":{"id":"msg_2","role":"assistant","content":[{"type":"text","text":"Done."}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"result":"Done.","session_id":"550e8400-e29b-41d4-a716-446655440000","total_cost_usd":0.012,"usage":{"input_tokens":10,"output_tokens":5}}),
        ];
        let mut events = Vec::new();
        let mut result = None;
        for line in lines {
            let step = projection.line(&line);
            events.extend(step.events);
            result = result.or(step.result);
        }
        assert_eq!(events[0], EngineEvent::Started);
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
        let started = events
            .iter()
            .find_map(|event| match event {
                EngineEvent::ToolStarted {
                    call,
                    name,
                    summary,
                } => Some((call.clone(), name.clone(), summary.clone())),
                _ => None,
            })
            .expect("a tool started");
        assert_eq!(started, ("toolu_1".into(), "Bash".into(), "ls -la".into()));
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
            text: "Done.".into(),
        }));
        assert_eq!(events.last(), Some(&EngineEvent::Settled));
        let result = result.expect("a result");
        assert_eq!(result.text, "Done.");
        assert!(!result.is_error);
        assert_eq!(result.cost_usd, Some(0.012));
        assert_eq!(result.tokens, Some(15));
        assert_eq!(
            result.session_id.as_deref(),
            Some("550e8400-e29b-41d4-a716-446655440000")
        );
        assert!(!events.iter().any(|event| matches!(
            event,
            EngineEvent::ThinkingDelta { text, .. } if text == "Let me check."
        )));
    }

    #[test]
    fn a_tool_result_carries_completion_state_without_an_exit_code_or_duration() {
        let mut projection = Projection::new();
        projection.line(&json!({
            "type":"assistant",
            "message":{"id":"msg_1","role":"assistant","content":[
                {"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"false"}}
            ]}
        }));
        let step = projection.line(&json!({
            "type":"user",
            "message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_1","content":"boom","is_error":true}
            ]}
        }));
        assert_eq!(
            step.events,
            vec![EngineEvent::Tool {
                call: "toolu_1".into(),
                name: "Bash".into(),
                command: "false".into(),
                output: "boom".into(),
                is_error: true,
                duration_ms: None,
                exit_code: None,
            }]
        );
    }

    #[test]
    fn an_error_result_is_failed_and_never_settled() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({
            "type":"result","subtype":"error_max_turns","is_error":true,
            "result":"stopped","total_cost_usd":0.5
        }));
        assert_eq!(
            step.events,
            vec![
                EngineEvent::Started,
                EngineEvent::Failed {
                    message: "stopped".into()
                }
            ]
        );
        assert!(step.result.is_some_and(|result| result.is_error));
    }

    #[test]
    fn a_structured_output_is_kept_without_inventing_one_from_prose() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({
            "type":"result","subtype":"success","is_error":false,"result":"{\"summary\":\"done\"}",
            "structured_output":{"summary":"done","changed":["a.txt"]}
        }));
        let result = step.result.expect("a result");
        assert_eq!(
            result.structured,
            Some(json!({"summary":"done","changed":["a.txt"]}))
        );
        assert!(step.events.contains(&EngineEvent::Settled));
    }

    #[test]
    fn subagent_messages_do_not_leak_into_the_main_transcript() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({
            "type":"assistant","parent_tool_use_id":"toolu_parent",
            "message":{"id":"msg_sub","role":"assistant","content":[{"type":"text","text":"sub"}]}
        }));
        assert!(step.events.is_empty(), "{:?}", step.events);
    }
}
