//! `monkeyd mcp`: a Model Context Protocol server on stdio.
//!
//! Newline-delimited JSON-RPC 2.0 in and out. Every tool is one request to the
//! daemon that owns this state root's socket: this process holds no state,
//! reimplements no rule, and never starts the daemon. If the daemon is not
//! running, a tool call answers with a typed error saying so.

mod tools;

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::client::{Client, ClientError};
use tools::{Args, ToolFailure};

/// The handshake revisions this server speaks, newest first. A client asking
/// for one of these gets it back; any other request is answered with the newest.
pub const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The stateless revision this server also accepts, without a handshake: a
/// request that carries its version in `_meta` is served directly.
pub const STATELESS_VERSION: &str = "2026-07-28";

const LATEST: &str = PROTOCOL_VERSIONS[0];

const SERVER_NAME: &str = "monkeyd";

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const INSTRUCTIONS: &str = "\
Monkey is the person's local development daemon. Every tool here is one request to that daemon \
on the state root this server was started with: it reads and writes through the daemon only, and \
it never starts, stops, configures or deletes anything. Start with home_get to see what needs \
attention, projects_list and bots_list for what exists, and issues_list or dispatches_list for \
work in flight. A dispatch runs in the background and never asks the person: poll \
dispatches_get for its state and progress, read its typed result once it settles, read \
dispatches_evidence to view its before/after evidence, read dispatches_files and dispatches_diff \
to review what it changed, and land it only through dispatches_land — landing is never a side \
effect of another call.";

/// One MCP server bound to a state root's daemon.
pub struct Server {
    client: Client,
    socket: PathBuf,
    state: PathBuf,
}

impl Server {
    /// A server for `state_root`. Nothing is opened or created here: the socket
    /// path is derived, and the daemon is only ever talked to.
    pub fn new(state_root: &Path) -> Server {
        let socket = crate::client::socket_in(state_root);
        Server {
            client: Client::new(socket.clone()),
            socket,
            state: state_root.to_path_buf(),
        }
    }

    /// The socket this server talks to and the state root it belongs to.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn state_root(&self) -> &Path {
        &self.state
    }

    /// Reads newline-delimited JSON-RPC messages until the input ends, writing
    /// one response line for every request and none for a notification.
    pub fn serve(&mut self, input: &mut dyn BufRead, output: &mut dyn Write) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let read = input.read_line(&mut line)?;
            if read == 0 {
                return Ok(());
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(response) = self.receive(trimmed) {
                let text = serde_json::to_string(&response)
                    .unwrap_or_else(|error| format!("{{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{{\"code\":-32603,\"message\":\"{error}\"}}}}"));
                output.write_all(text.as_bytes())?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
    }

    /// One message in, at most one response out. `None` for a notification.
    pub fn receive(&mut self, line: &str) -> Option<Value> {
        let message: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                return Some(error_response(
                    Value::Null,
                    -32700,
                    format!("parse error: {error}"),
                    None,
                ));
            }
        };
        self.handle(&message)
    }

    fn handle(&mut self, message: &Value) -> Option<Value> {
        let Some(object) = message.as_object() else {
            return Some(error_response(
                Value::Null,
                -32600,
                "invalid request: a message is one JSON object (batches are not supported)".into(),
                None,
            ));
        };
        let id = object.get("id").cloned();
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return Some(error_response(
                id.unwrap_or(Value::Null),
                -32600,
                "invalid request: no method".into(),
                None,
            ));
        };
        // No id means a notification: never answered, whatever it says.
        let id = id?;
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        let declared = declared_version(&params);
        if let Some(version) = declared
            && !known_version(version)
        {
            return Some(error_response(
                id,
                -32022,
                "unsupported protocol version".into(),
                Some(json!({ "supported": all_versions(), "requested": version })),
            ));
        }
        let stateless = declared.is_some();
        let outcome = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "server/discover" => Ok(discover()),
            "tools/list" => Ok(json!({ "tools": tools::definitions() })),
            "tools/call" => self.call_tool(&params),
            other => Err(ProtocolError::new(
                -32601,
                format!("method {other:?} is not supported"),
                None,
            )),
        };
        match outcome {
            Ok(mut result) => {
                if stateless {
                    result["_meta"] = json!({ "io.modelcontextprotocol/serverInfo": server_info() });
                }
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            }
            Err(error) => Some(error_response(id, error.code, error.message, error.data)),
        }
    }

    fn initialize(&self, params: &Value) -> Value {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(LATEST);
        let version = if PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            LATEST
        };
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        })
    }

    fn call_tool(&mut self, params: &Value) -> Result<Value, ProtocolError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ProtocolError::new(-32602, "tools/call needs a tool name".into(), None))?;
        let Some(tool) = tools::find(name) else {
            return Err(ProtocolError::new(
                -32602,
                format!("Unknown tool: {name}"),
                None,
            ));
        };
        let arguments = Args::parse(params.get("arguments")).map_err(ProtocolError::from_failure)?;
        match (tool.call)(&mut self.client, &arguments) {
            Ok(value) => Ok(tool_result(value)),
            Err(ToolFailure::Invalid(message)) => Err(ProtocolError::new(
                -32602,
                format!("Invalid arguments for {name}: {message}"),
                None,
            )),
            Err(ToolFailure::Missing { kind, message }) => {
                Ok(failure_result(kind, None, message))
            }
            Err(ToolFailure::Daemon(error)) => Ok(daemon_failure(&error, &self.state)),
        }
    }
}

/// Reads stdin and writes stdout until stdin closes.
pub fn serve(state_root: &Path) -> io::Result<()> {
    let mut server = Server::new(state_root);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    server.serve(&mut input, &mut output)
}

struct ProtocolError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl ProtocolError {
    fn new(code: i64, message: String, data: Option<Value>) -> ProtocolError {
        ProtocolError {
            code,
            message,
            data,
        }
    }

    fn from_failure(failure: ToolFailure) -> ProtocolError {
        match failure {
            ToolFailure::Invalid(message) => ProtocolError::new(-32602, message, None),
            ToolFailure::Missing { kind, message } => ProtocolError::new(
                -32602,
                message,
                Some(json!({ "type": kind })),
            ),
            ToolFailure::Daemon(error) => {
                ProtocolError::new(-32603, format!("could not talk to monkeyd: {error}"), None)
            }
        }
    }
}

fn server_info() -> Value {
    json!({ "name": SERVER_NAME, "version": VERSION })
}

fn all_versions() -> Vec<&'static str> {
    let mut versions = vec![STATELESS_VERSION];
    versions.extend(PROTOCOL_VERSIONS);
    versions
}

fn declared_version(params: &Value) -> Option<&str> {
    params
        .get("_meta")?
        .get("io.modelcontextprotocol/protocolVersion")?
        .as_str()
}

fn known_version(version: &str) -> bool {
    version == STATELESS_VERSION || PROTOCOL_VERSIONS.contains(&version)
}

fn discover() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": all_versions(),
        "capabilities": { "tools": {} },
        "serverInfo": server_info(),
        "instructions": INSTRUCTIONS,
    })
}

fn error_response(id: Value, code: i64, message: String, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

fn tool_result(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": value,
        "isError": false,
    })
}

fn failure_result(kind: &str, status: Option<u16>, message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "structuredContent": { "error": { "type": kind, "status": status, "message": message } },
        "isError": true,
    })
}

/// A failure the daemon or its socket reported, as a typed tool error.
fn daemon_failure(error: &ClientError, state: &Path) -> Value {
    match error {
        ClientError::Connect { path, source } => failure_result(
            "daemon_not_running",
            None,
            format!(
                "monkeyd is not running for the state root {}: nothing is listening on {} ({source}). \
                 Start it with: monkeyd --state {} serve",
                state.display(),
                path.display(),
                state.display()
            ),
        ),
        ClientError::Refused { status, message } => {
            failure_result(status_kind(*status), Some(*status), message.clone())
        }
        ClientError::Json(error) => failure_result(
            "daemon_protocol_error",
            None,
            format!("monkeyd answered with invalid JSON: {error}"),
        ),
        ClientError::Io(error) => failure_result(
            "daemon_io_error",
            None,
            format!("could not talk to monkeyd: {error}"),
        ),
    }
}

fn status_kind(status: u16) -> &'static str {
    match status {
        400 => "invalid_request",
        404 => "not_found",
        409 => "conflict",
        410 => "gone",
        500 => "store_failed",
        502 => "upstream_failed",
        503 => "not_configured",
        _ => "daemon_error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server::new(Path::new("/tmp/monkey-mcp-unit-state"))
    }

    fn call(server: &mut Server, request: Value) -> Value {
        server
            .receive(&request.to_string())
            .expect("a request is answered")
    }

    #[test]
    fn initialize_negotiates_a_supported_version_and_falls_back_to_the_newest() {
        let mut server = server();
        let asked = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } }
            }),
        );
        assert_eq!(asked["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(asked["result"]["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(asked["result"]["serverInfo"]["name"], "monkeyd");

        let unknown = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "initialize",
                "params": { "protocolVersion": "1999-01-01", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } }
            }),
        );
        assert_eq!(unknown["result"]["protocolVersion"], LATEST);
    }

    #[test]
    fn a_notification_is_never_answered() {
        let mut server = server();
        assert!(
            server
                .receive(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .is_none()
        );
    }

    #[test]
    fn bad_json_is_a_parse_error_with_a_null_id() {
        let mut server = server();
        let response = server.receive("{not json").unwrap();
        assert_eq!(response["error"]["code"], -32700);
        assert!(response["id"].is_null());
    }

    #[test]
    fn a_batch_is_refused_as_one_invalid_request() {
        let mut server = server();
        let response = server
            .receive(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#)
            .unwrap();
        assert_eq!(response["error"]["code"], -32600);
    }

    #[test]
    fn an_unknown_method_and_an_unknown_tool_are_typed_protocol_errors() {
        let mut server = server();
        let unknown = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }),
        );
        assert_eq!(unknown["error"]["code"], -32601);

        let tool = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "no_such_tool", "arguments": {} } }),
        );
        assert_eq!(tool["error"]["code"], -32602);
        assert!(tool["error"]["message"].as_str().unwrap().contains("Unknown tool"));
    }

    #[test]
    fn tools_list_declares_every_tool_with_a_schema() {
        let mut server = server();
        let listed = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        );
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 30, "{}", tools.len());
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            assert!(!tool["description"].as_str().unwrap_or_default().is_empty(), "{name}");
            assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        }
    }

    #[test]
    fn the_stateless_revision_is_served_without_a_handshake_and_an_unknown_one_is_refused() {
        let mut server = server();
        let listed = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/list",
                "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": STATELESS_VERSION } }
            }),
        );
        assert!(listed["result"]["tools"].is_array(), "{listed}");
        assert!(listed["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"].is_string());

        let discovered = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "server/discover",
                "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": STATELESS_VERSION } }
            }),
        );
        assert_eq!(discovered["result"]["resultType"], "complete");
        let versions = discovered["result"]["supportedVersions"].as_array().unwrap();
        assert!(versions.iter().any(|version| version == STATELESS_VERSION));
        assert!(versions.iter().any(|version| version == LATEST));

        let refused = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/list",
                "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "1900-01-01" } }
            }),
        );
        assert_eq!(refused["error"]["code"], -32022);
        assert_eq!(refused["error"]["data"]["requested"], "1900-01-01");
        assert!(refused["error"]["data"]["supported"].is_array());
    }

    #[test]
    fn invalid_arguments_are_refused_before_the_daemon_is_asked() {
        let mut server = server();
        let response = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "projects_create", "arguments": { "folder": "/tmp/x", "repo": "a/b" } }
            }),
        );
        assert_eq!(response["error"]["code"], -32602, "{response}");
        assert!(response["error"]["message"].as_str().unwrap().contains("exactly one"));
    }

    #[test]
    fn a_tool_call_with_no_daemon_running_is_a_typed_error_and_starts_nothing() {
        let state = std::env::temp_dir().join(format!("monkey-mcp-not-running-{}", std::process::id()));
        assert!(!state.exists());
        let mut server = Server::new(&state);
        let response = call(
            &mut server,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "projects_list", "arguments": {} }
            }),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert_eq!(
            response["result"]["structuredContent"]["error"]["type"],
            "daemon_not_running"
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("monkeyd --state"), "{text}");
        assert!(!state.exists(), "asking with no daemon must not create the state root");
    }
}
