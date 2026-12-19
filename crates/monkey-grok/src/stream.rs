//! Grok Build's `streaming-json` lines, mapped to Monkey's event model.
//!
//! No product rule lives here: one JSON line becomes zero or more
//! [`EngineEvent`]s plus, on a terminal frame (`end` or `error`), the metadata a
//! session or dispatch needs. Grok Build's list of event types is explicitly
//! non-exhaustive, so unknown lines are ignored.

use std::collections::BTreeMap;

use monkey_app::EngineEvent;
use serde_json::Value;

/// What a terminal frame said.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultInfo {
    /// The last assistant message text in the turn, when there was any.
    pub text: String,
    pub is_error: bool,
    pub error: Option<String>,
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

/// Per-turn projection state: whether the turn started, the Grok session id,
/// the assistant text accumulating for the current response, the last finished
/// response text, and the calls that are running.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Projection {
    turn_started: bool,
    session_id: Option<String>,
    response_text: String,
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

    /// Projects one decoded `grok --output-format streaming-json` line.
    pub fn line(&mut self, value: &Value) -> Step {
        let mut step = Step::default();
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "thought" => {
                if let Some(text) = value.get("data").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    self.start(&mut step);
                    step.events.push(EngineEvent::ThinkingDelta {
                        id: String::new(),
                        text: text.to_string(),
                    });
                }
            }
            "text" => {
                if let Some(text) = value.get("data").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    self.start(&mut step);
                    self.response_text.push_str(text);
                    step.events.push(EngineEvent::TextDelta {
                        id: String::new(),
                        text: text.to_string(),
                    });
                }
            }
            "tool_call" => self.tool_call(value, &mut step),
            "tool_call_update" => self.tool_call_update(value, &mut step),
            "usage" => {
                let id = value
                    .get("messageId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.flush_text(&mut step, id);
            }
            "end" => self.end(value, &mut step),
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

    fn flush_text(&mut self, step: &mut Step, id: String) {
        if self.response_text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.response_text);
        self.last_text = Some(text.clone());
        step.events.push(EngineEvent::Text { id, text });
    }

    fn tool_call(&mut self, value: &Value, step: &mut Step) {
        let call = value
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = ["toolName", "kind", "title"]
            .iter()
            .find_map(|key| value.get(*key).and_then(Value::as_str))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("tool")
            .to_string();
        let input = value.get("rawInput").unwrap_or(&Value::Null);
        let summary = summarize(input);
        let summary = if summary.is_empty() {
            shorten(title)
        } else {
            summary
        };
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.start(step);
        if matches!(status, "completed" | "failed") {
            let output = tool_output(value);
            step.events.push(EngineEvent::Tool {
                call,
                name,
                command: summary,
                output,
                is_error: status == "failed",
                duration_ms: None,
                exit_code: None,
            });
            return;
        }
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

    fn tool_call_update(&mut self, value: &Value, step: &mut Step) {
        let call = value
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let output = tool_output(value);
        if matches!(status, "completed" | "failed") {
            self.start(step);
            let known = self.tool_calls.remove(&call);
            let name = known
                .as_ref()
                .map(|known| known.name.clone())
                .unwrap_or_else(|| "tool".to_string());
            let command = known.map(|known| known.summary).unwrap_or_default();
            step.events.push(EngineEvent::Tool {
                call,
                name,
                command,
                output,
                is_error: status == "failed",
                duration_ms: None,
                exit_code: None,
            });
            return;
        }
        if !output.is_empty() {
            self.start(step);
            step.events.push(EngineEvent::ToolUpdate { call, output });
        }
    }

    fn end(&mut self, value: &Value, step: &mut Step) {
        self.start(step);
        if let Some(session) = value.get("sessionId").and_then(Value::as_str)
            && !session.is_empty()
        {
            self.session_id = Some(session.to_string());
        }
        self.flush_text(step, String::new());
        let text = self.last_text.clone().unwrap_or_default();
        let stop_reason = value
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let cost_usd = cost_usd(value);
        let tokens = usage_tokens(value.get("usage"));
        let error = match stop_reason {
            "" | "end_turn" | "max_tokens" => None,
            "cancelled" => Some("Grok Build cancelled the run".to_string()),
            "refusal" => Some("Grok Build refused the request".to_string()),
            other => Some(format!("Grok Build ended with stop reason {other}")),
        };
        let is_error = error.is_some();
        if let Some(message) = &error {
            step.events.push(EngineEvent::Failed {
                message: message.clone(),
            });
        } else {
            step.events.push(EngineEvent::Settled);
        }
        step.result = Some(ResultInfo {
            text,
            is_error,
            error,
            cost_usd,
            tokens,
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
            .unwrap_or("Grok Build reported an error")
            .to_string();
        step.events.push(EngineEvent::Failed {
            message: message.clone(),
        });
        let text = self
            .last_text
            .clone()
            .unwrap_or_else(|| self.response_text.clone());
        step.result = Some(ResultInfo {
            text,
            is_error: true,
            error: Some(message),
            cost_usd: cost_usd(value),
            tokens: usage_tokens(value.get("usage")),
            session_id: self.session_id.clone(),
        });
        self.finish();
    }

    fn finish(&mut self) {
        self.turn_started = false;
        self.response_text.clear();
        self.last_text = None;
        self.tool_calls.clear();
    }
}

fn cost_usd(value: &Value) -> Option<f64> {
    value.get("total_cost_usd").and_then(Value::as_f64)
}

fn usage_tokens(usage: Option<&Value>) -> Option<u64> {
    let usage = usage?.as_object()?;
    if let Some(total) = usage.get("total_tokens").and_then(Value::as_u64) {
        return Some(total);
    }
    let mut total = 0u64;
    let mut seen = false;
    for key in [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ] {
        if let Some(count) = usage.get(key).and_then(Value::as_u64) {
            total = total.saturating_add(count);
            seen = true;
        }
    }
    seen.then_some(total)
}

/// A tool call's output: the text of its ACP content blocks, or its raw output
/// when the blocks carry no text.
fn tool_output(value: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(content) = value.get("content").filter(|content| !content.is_null()) {
        collect_content(content, &mut parts);
    }
    if !parts.is_empty() {
        return parts.join("\n");
    }
    match value.get("rawOutput").unwrap_or(&Value::Null) {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn collect_content(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            if !text.is_empty() {
                out.push(text.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_content(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    out.push(text.to_string());
                }
                return;
            }
            if let Some(inner) = map.get("content") {
                let mut nested = Vec::new();
                collect_content(inner, &mut nested);
                if !nested.is_empty() {
                    out.extend(nested);
                    return;
                }
            }
            if let Some(path) = map.get("path").and_then(Value::as_str) {
                out.push(path.to_string());
            }
        }
        _ => {}
    }
}

/// What a tool is about to do, short enough for a live row.
fn summarize(input: &Value) -> String {
    match input {
        Value::Null => String::new(),
        Value::String(text) => shorten(text),
        other => {
            let text = [
                "command",
                "cmd",
                "file_path",
                "path",
                "pattern",
                "query",
                "url",
                "description",
                "prompt",
            ]
            .iter()
            .find_map(|key| other.get(*key).and_then(Value::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| other.to_string());
            shorten(&text)
        }
    }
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
    fn one_turn_maps_thought_text_tools_spend_and_settled() {
        let mut projection = Projection::new();
        let lines = [
            json!({"type":"thought","data":"Looking around."}),
            json!({"type":"text","data":"Hello "}),
            json!({"type":"text","data":"from Grok."}),
            json!({"type":"tool_call","toolCallId":"call_1","title":"Read","kind":"read","status":"in_progress","toolName":"read_file","rawInput":{"path":"src/main.rs"},"content":[],"locations":[]}),
            json!({"type":"tool_call_update","toolCallId":"call_1","status":"in_progress","content":[{"type":"content","content":{"type":"text","text":"partial"}}],"rawOutput":null,"locations":[]}),
            json!({"type":"tool_call_update","toolCallId":"call_1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"fn main() {}"}}],"rawOutput":{"lines":1},"locations":[]}),
            json!({"type":"plan","entries":[{"content":"step"}]}),
            json!({"type":"available_commands","tools":["read_file"],"commands":[]}),
            json!({"type":"auto_compact_started","percentage":80}),
            json!({"type":"usage","messageId":"resp_1","stopReason":"end_turn","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}}),
            json!({"type":"end","stopReason":"end_turn","sessionId":"abc123","requestId":"req_1","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"num_turns":1,"total_cost_usd":0.0123}),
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
            id: String::new(),
            text: "Looking around.".into(),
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
        let text_events = events
            .iter()
            .filter(|event| matches!(event, EngineEvent::Text { .. }))
            .count();
        assert_eq!(text_events, 1, "the text is flushed once at the response boundary");
        let result = steps.last().unwrap().result.clone().unwrap();
        assert_eq!(result.text, "Hello from Grok.");
        assert!(!result.is_error);
        assert_eq!(result.cost_usd, Some(0.0123));
        assert_eq!(result.tokens, Some(15));
        assert_eq!(result.session_id.as_deref(), Some("abc123"));
        assert_eq!(projection.session_id(), Some("abc123"));
    }

    #[test]
    fn text_without_a_usage_line_is_flushed_at_end() {
        let mut projection = Projection::new();
        let first = projection.line(&json!({"type":"text","data":"Only text."}));
        assert_eq!(first.events.len(), 2, "{first:?}");
        let end = projection.line(&json!({"type":"end","stopReason":"end_turn","sessionId":"s1"}));
        assert!(end.events.contains(&EngineEvent::Text {
            id: String::new(),
            text: "Only text.".into(),
        }));
        assert_eq!(end.events.last(), Some(&EngineEvent::Settled));
        let result = end.result.unwrap();
        assert_eq!(result.text, "Only text.");
        assert_eq!(result.cost_usd, None);
        assert_eq!(result.tokens, None);
    }

    #[test]
    fn an_error_frame_and_a_cancelled_end_fail_the_turn() {
        let mut projection = Projection::new();
        let failed = projection.line(&json!({"type":"error","message":"stream broke"}));
        assert_eq!(
            failed.events.last(),
            Some(&EngineEvent::Failed {
                message: "stream broke".into()
            })
        );
        assert!(failed.result.unwrap().is_error);

        let mut projection = Projection::new();
        let cancelled = projection.line(&json!({
            "type":"end",
            "stopReason":"cancelled",
            "sessionId":"s1"
        }));
        assert_eq!(
            cancelled.events.last(),
            Some(&EngineEvent::Failed {
                message: "Grok Build cancelled the run".into()
            })
        );
        let result = cancelled.result.unwrap();
        assert!(result.is_error);
        assert!(!result.text.contains("cancelled"));
    }

    #[test]
    fn a_completed_tool_carries_status_without_engine_metrics() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({
            "type":"tool_call_update",
            "toolCallId":"call_1",
            "status":"failed",
            "content":[{"type":"content","content":{"type":"text","text":"boom"}}],
            "rawOutput":null
        }));
        assert_eq!(
            step.events,
            vec![
                EngineEvent::Started,
                EngineEvent::Tool {
                    call: "call_1".into(),
                    name: "tool".into(),
                    command: String::new(),
                    output: "boom".into(),
                    is_error: true,
                    duration_ms: None,
                    exit_code: None,
                },
            ]
        );
    }

    #[test]
    fn unknown_event_types_are_ignored() {
        let mut projection = Projection::new();
        let step = projection.line(&json!({"type":"future.event","payload":1}));
        assert!(step.events.is_empty());
        assert!(step.result.is_none());
    }
}
