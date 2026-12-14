//! The newline-delimited JSON codec omp speaks on its stdio.
//!
//! One JSON object per line, in both directions. stdout frames are capped at
//! [`MAX_FRAME_BYTES`]; a larger logical frame arrives as a `rpc_chunk` sequence
//! once protocol v2 is negotiated, which this decoder reassembles and validates
//! against [`MAX_REASSEMBLED_BYTES`].

use std::collections::BTreeMap;

use base64::Engine as _;
use serde_json::{Value, json};

/// The cap on one physical stdout frame, advertised by the ready frame.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
/// The cap on one reassembled logical frame.
pub const MAX_REASSEMBLED_BYTES: usize = 64 * 1024 * 1024;

/// One frame omp wrote.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The startup frame: protocol versions and transport limits.
    Ready {
        protocol_version: u32,
        supported: Vec<u32>,
        max_frame_bytes: usize,
    },
    /// A command's answer, correlated by the id the command carried.
    Response {
        id: Option<String>,
        command: String,
        success: bool,
        data: Option<Value>,
        error: Option<String>,
    },
    /// A dialog omp wants answered.
    Ui(UiRequest),
    /// Anything else: session events, kept whole for the projection.
    Event(Value),
}

/// A dialog, with the frame it arrived in.
#[derive(Debug, Clone, PartialEq)]
pub struct UiRequest {
    pub id: String,
    pub method: String,
    pub raw: Value,
}

impl UiRequest {
    pub fn title(&self) -> Option<&str> {
        self.raw.get("title").and_then(Value::as_str)
    }

    pub fn message(&self) -> Option<&str> {
        self.raw.get("message").and_then(Value::as_str)
    }

    pub fn options(&self) -> Vec<String> {
        self.raw
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A permission request rather than a question.
    pub fn is_approval(&self) -> bool {
        self.raw
            .get("approval")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The dialog a `cancel` names.
    pub fn target(&self) -> Option<&str> {
        self.raw.get("targetId").and_then(Value::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    #[error("a frame of {bytes} bytes is over the {limit}-byte cap")]
    TooLarge { bytes: usize, limit: usize },
    #[error("a frame is not JSON: {0}")]
    NotJson(String),
    #[error("chunked frame {chunk_id}: {why}")]
    Chunk { chunk_id: String, why: String },
    #[error("a chunked frame is over the {limit}-byte reassembly cap")]
    ReassemblyTooLarge { limit: usize },
}

/// A decoded frame, or nothing when the line was empty or a chunk still waiting.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoder {
    chunks: BTreeMap<String, Partial>,
}

#[derive(Debug, Clone, PartialEq)]
struct Partial {
    count: usize,
    byte_length: usize,
    parts: BTreeMap<usize, Vec<u8>>,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder {
            chunks: BTreeMap::new(),
        }
    }

    /// Decodes one line, without its newline.
    pub fn frame(&mut self, line: &[u8]) -> Result<Option<Frame>, CodecError> {
        let line = trim(line);
        if line.is_empty() {
            return Ok(None);
        }
        if line.len() > MAX_FRAME_BYTES {
            return Err(CodecError::TooLarge {
                bytes: line.len(),
                limit: MAX_FRAME_BYTES,
            });
        }
        let value: Value =
            serde_json::from_slice(line).map_err(|error| CodecError::NotJson(error.to_string()))?;
        if value.get("type").and_then(Value::as_str) == Some("rpc_chunk") {
            return match self.chunk(&value)? {
                Some(value) => Ok(Some(classify(value)?)),
                None => Ok(None),
            };
        }
        Ok(Some(classify(value)?))
    }
}

fn trim(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && (line[end - 1] == b'\n' || line[end - 1] == b'\r') {
        end -= 1;
    }
    &line[..end]
}

impl Decoder {
    /// Adds one chunk, returning the whole frame on its last part.
    fn chunk(&mut self, value: &Value) -> Result<Option<Value>, CodecError> {
        let id = value
            .get("chunkId")
            .and_then(Value::as_str)
            .ok_or_else(|| CodecError::Chunk {
                chunk_id: "?".to_string(),
                why: "no chunkId".to_string(),
            })?;
        let index = value.get("index").and_then(Value::as_u64).unwrap_or(u64::MAX) as usize;
        let count = value.get("count").and_then(Value::as_u64).unwrap_or(0) as usize;
        let byte_length = value
            .get("byteLength")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        if count == 0 || index >= count {
            return Err(CodecError::Chunk {
                chunk_id: id.to_string(),
                why: format!("index {index} of {count}"),
            });
        }
        if byte_length > MAX_REASSEMBLED_BYTES {
            return Err(CodecError::ReassemblyTooLarge {
                limit: MAX_REASSEMBLED_BYTES,
            });
        }
        if let Some(other) = self.chunks.keys().find(|known| known.as_str() != id) {
            return Err(CodecError::Chunk {
                chunk_id: id.to_string(),
                why: format!("{other} is still being reassembled"),
            });
        }
        let data = value.get("data").and_then(Value::as_str).unwrap_or_default();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|error| CodecError::Chunk {
                chunk_id: id.to_string(),
                why: format!("data is not base64: {error}"),
            })?;
        let entry = self.chunks.entry(id.to_string()).or_insert(Partial {
            count,
            byte_length,
            parts: BTreeMap::new(),
        });
        if entry.count != count || entry.byte_length != byte_length {
            return Err(CodecError::Chunk {
                chunk_id: id.to_string(),
                why: "the sequence changed shape midway".to_string(),
            });
        }
        if entry.parts.insert(index, bytes).is_some() {
            return Err(CodecError::Chunk {
                chunk_id: id.to_string(),
                why: format!("index {index} arrived twice"),
            });
        }
        if entry.parts.len() < entry.count {
            return Ok(None);
        }
        let done = self.chunks.remove(id).expect("the sequence is here");
        let total = done.parts.values().map(Vec::len).sum::<usize>();
        if total != done.byte_length || total > MAX_REASSEMBLED_BYTES {
            return Err(CodecError::ReassemblyTooLarge {
                limit: MAX_REASSEMBLED_BYTES,
            });
        }
        let joined = done.parts.into_values().flatten().collect::<Vec<u8>>();
        let text = String::from_utf8(joined).map_err(|error| CodecError::Chunk {
            chunk_id: id.to_string(),
            why: format!("the frame is not UTF-8: {error}"),
        })?;
        serde_json::from_str(&text).map(Some).map_err(|error| CodecError::Chunk {
            chunk_id: id.to_string(),
            why: format!("the frame is not JSON: {error}"),
        })
    }
}

fn classify(value: Value) -> Result<Frame, CodecError> {
    let kind = value.get("type").and_then(Value::as_str).unwrap_or_default();
    let frame = match kind {
        "ready" => Frame::Ready {
            protocol_version: value
                .get("protocolVersion")
                .and_then(Value::as_u64)
                .unwrap_or(1) as u32,
            supported: value
                .get("supportedProtocolVersions")
                .and_then(Value::as_array)
                .map(|versions| {
                    versions
                        .iter()
                        .filter_map(Value::as_u64)
                        .map(|version| version as u32)
                        .collect()
                })
                .unwrap_or_default(),
            max_frame_bytes: value
                .get("maxFrameBytes")
                .and_then(Value::as_u64)
                .unwrap_or(MAX_FRAME_BYTES as u64) as usize,
        },
        "response" => Frame::Response {
            id: value
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string),
            command: value
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            success: value
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            data: value.get("data").cloned(),
            error: value.get("error").map(|error| match error {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            }),
        },
        "extension_ui_request" => {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| CodecError::Chunk {
                    chunk_id: "?".to_string(),
                    why: "a dialog without an id".to_string(),
                })?
                .to_string();
            let method = value
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Frame::Ui(UiRequest {
                id,
                method,
                raw: value,
            })
        }
        _ => Frame::Event(value),
    };
    Ok(frame)
}

/// One command line: an id, a type, and its fields.
pub fn command(id: &str, kind: &str, mut fields: Value) -> String {
    if let Value::Object(map) = &mut fields {
        map.insert("id".to_string(), json!(id));
        map.insert("type".to_string(), json!(kind));
        return Value::Object(map.clone()).to_string();
    }
    json!({ "id": id, "type": kind }).to_string()
}

/// An answer to a dialog, without a `type` and `id` of its own invention.
pub fn ui_response(id: &str, mut fields: Value) -> String {
    if let Value::Object(map) = &mut fields {
        map.insert("type".to_string(), json!("extension_ui_response"));
        map.insert("id".to_string(), json!(id));
        return Value::Object(map.clone()).to_string();
    }
    json!({ "type": "extension_ui_response", "id": id }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_over_the_cap_is_refused() {
        let mut decoder = Decoder::new();
        let line = vec![b'x'; MAX_FRAME_BYTES + 1];
        assert_eq!(
            decoder.frame(&line),
            Err(CodecError::TooLarge {
                bytes: MAX_FRAME_BYTES + 1,
                limit: MAX_FRAME_BYTES
            })
        );
    }

    #[test]
    fn empty_lines_and_broken_json_are_two_different_answers() {
        let mut decoder = Decoder::new();
        assert_eq!(decoder.frame(b"\n"), Ok(None));
        assert!(matches!(
            decoder.frame(b"{not json}"),
            Err(CodecError::NotJson(_))
        ));
    }

    #[test]
    fn chunks_are_reassembled_in_index_order() {
        let payload = json!({ "type": "events_are_whole", "value": "abcdef" }).to_string();
        let bytes = payload.as_bytes();
        let (first, second) = bytes.split_at(10);
        let encode = |part: &[u8], index: usize| {
            let frame = json!({
                "type": "rpc_chunk",
                "chunkId": "rpc-1",
                "index": index,
                "count": 2,
                "byteLength": bytes.len(),
                "data": base64::engine::general_purpose::STANDARD.encode(part),
            });
            frame.to_string()
        };
        let mut decoder = Decoder::new();
        assert_eq!(decoder.frame(encode(first, 0).as_bytes()), Ok(None));
        let frame = decoder.frame(encode(second, 1).as_bytes()).unwrap();
        assert_eq!(
            frame,
            Some(Frame::Event(
                json!({ "type": "events_are_whole", "value": "abcdef" })
            ))
        );
    }

    #[test]
    fn a_second_chunk_sequence_interleaved_is_refused() {
        let mut decoder = Decoder::new();
        let one = json!({
            "type": "rpc_chunk", "chunkId": "a", "index": 0, "count": 2,
            "byteLength": 10, "data": "e30="
        });
        let two = json!({
            "type": "rpc_chunk", "chunkId": "b", "index": 0, "count": 2,
            "byteLength": 10, "data": "e30="
        });
        assert_eq!(decoder.frame(one.to_string().as_bytes()), Ok(None));
        assert!(matches!(
            decoder.frame(two.to_string().as_bytes()),
            Err(CodecError::Chunk { .. })
        ));
    }

    #[test]
    fn a_command_carries_its_id_and_type() {
        let line = command("m1", "prompt", json!({ "message": "hi" }));
        assert_eq!(
            line,
            json!({ "id": "m1", "type": "prompt", "message": "hi" }).to_string()
        );
        let answer = ui_response("ui-1", json!({ "value": "Approve" }));
        assert_eq!(
            answer,
            json!({ "type": "extension_ui_response", "id": "ui-1", "value": "Approve" })
                .to_string()
        );
    }
}
