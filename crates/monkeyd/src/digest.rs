//! The digest adapter and its routes: one bounded chat call over the configured
//! `[model]` endpoint, explicit generation, a read-only GET, and a per-bot
//! in-flight guard. Product rules live in `monkey_app::digest`; this module
//! only wires the endpoint, the cache peek and the wire JSON.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use monkey_app::digest::{
    self as app, DigestGeneration, DigestInputPorts, DigestStale, PullCacheRows,
};
use monkey_app::{ModelError, Prompt, Speaker, Summarizer, UseCaseError, use_cases};
use monkey_domain::{Digest, DigestTarget, Id};
use monkey_fs::dto::stamp_to_string;
use serde_json::{Value, json};

use crate::api::Api;
use crate::config::{ConfigError, DigestConfig, ModelConfig};
use crate::http::Response;

/// Largest chat-completions response body read before parsing.
pub const MAX_DIGEST_RESPONSE: usize = 128 * 1024;

/// The effective digest settings: the configured `[model]` endpoint's model or
/// the `[digest] model` pin, and the clamped wall-clock box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestSettings {
    pub model: String,
    pub timeout: Duration,
}

fn unconfigured(error: ConfigError) -> ModelError {
    match &error {
        ConfigError::Missing(_)
        | ConfigError::MissingField("base_url", _)
        | ConfigError::MissingField("model", _) => {
            ModelError::Unconfigured("no model endpoint configured".to_string())
        }
        _ => ModelError::Unconfigured(error.to_string()),
    }
}

/// Resolves whether digest generation can run on this install and with which
/// model and timeout. Reads the `[model]` key file to verify it is present and
/// private, but never returns or logs it.
pub fn settings(state_root: &Path) -> Result<DigestSettings, ModelError> {
    let base = ModelConfig::load(state_root).map_err(unconfigured)?;
    let key = base
        .read_key()
        .map_err(|error| ModelError::Unconfigured(error.to_string()))?;
    drop(key);
    let digest_config = DigestConfig::load(state_root)
        .map_err(|error| ModelError::Unconfigured(error.to_string()))?;
    let model = digest_config
        .model
        .clone()
        .unwrap_or_else(|| base.model.clone());
    Ok(DigestSettings {
        model,
        timeout: digest_config.budget(),
    })
}

/// A bounded OpenAI-compatible chat client for the digest's one-shot call.
pub struct DigestChat {
    state_root: PathBuf,
}

impl DigestChat {
    pub fn new(state_root: impl Into<PathBuf>) -> DigestChat {
        DigestChat {
            state_root: state_root.into(),
        }
    }
}

impl Summarizer for DigestChat {
    fn summarize(&self, prompt: &Prompt, timeout: Duration) -> Result<String, ModelError> {
        let base = ModelConfig::load(&self.state_root).map_err(unconfigured)?;
        let key = base
            .read_key()
            .map_err(|error| ModelError::Unconfigured(error.to_string()))?;
        let digest_config = DigestConfig::load(&self.state_root)
            .map_err(|error| ModelError::Unconfigured(error.to_string()))?;
        let model = digest_config
            .model
            .clone()
            .unwrap_or_else(|| base.model.clone());

        let mut messages = vec![json!({ "role": "system", "content": prompt.system })];
        for line in &prompt.history {
            let role = match line.speaker {
                Speaker::Person => "user",
                Speaker::Captain => "assistant",
            };
            messages.push(json!({ "role": role, "content": line.text }));
        }
        let body = json!({ "model": model, "messages": messages });

        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout(timeout)
            .build();
        let response = agent
            .post(&base.chat_url())
            .set("content-type", "application/json")
            .set("authorization", &format!("Bearer {key}"))
            .send_string(&body.to_string());
        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let message = response.into_string().unwrap_or_default();
                let message = message.trim();
                return Err(ModelError::Refused {
                    status,
                    message: if message.is_empty() {
                        "no reason given".to_string()
                    } else {
                        message.chars().take(400).collect()
                    },
                });
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(ModelError::Unreachable(error.to_string()));
            }
        };

        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX_DIGEST_RESPONSE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                ModelError::Unreachable(format!("could not read the answer: {error}"))
            })?;
        if bytes.len() > MAX_DIGEST_RESPONSE {
            return Err(ModelError::Unreachable(format!(
                "the model's answer was over {MAX_DIGEST_RESPONSE} bytes"
            )));
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            ModelError::Unreachable(format!("the answer was not JSON: {error}"))
        })?;
        value["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .filter(|reply| !reply.trim().is_empty())
            .ok_or(ModelError::Empty)
    }
}

static IN_FLIGHT: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();

fn in_flight() -> &'static Mutex<HashSet<(PathBuf, String)>> {
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

struct InFlightGuard {
    key: (PathBuf, String),
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut active = in_flight()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        active.remove(&self.key);
    }
}

fn try_begin(state_root: &Path, bot: &str) -> Option<InFlightGuard> {
    let key = (state_root.to_path_buf(), bot.to_string());
    let mut active = in_flight()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if active.insert(key.clone()) {
        Some(InFlightGuard { key })
    } else {
        None
    }
}

/// Hit-only cache peek for this daemon's state root, mapped to the app's plain
/// data shape. Never loads, fetches or spawns `gh`.
pub fn cached_pulls(api: &Api) -> Vec<PullCacheRows> {
    crate::pull_list::peek_cached(api.store.root())
        .into_iter()
        .map(|entry| PullCacheRows {
            repo: entry.repo,
            rows: entry.rows,
        })
        .collect()
}

fn evidence_available(state_root: &Path, dispatch: &Id, path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    let evidence_dir = state_root
        .join("dispatches")
        .join(dispatch.as_str())
        .join("evidence");
    let candidate = state_root.join(path);
    candidate.starts_with(&evidence_dir) && candidate.is_file()
}

fn generated_json(settings: &Result<DigestSettings, ModelError>) -> Value {
    match settings {
        Ok(_) => json!({ "available": true, "note": Value::Null }),
        Err(error) => json!({ "available": false, "note": error.to_string() }),
    }
}

/// `GET /bots/{id}/digest`: read-only. Never calls a model, never fetches
/// GitHub, writes nothing; a store failure fails the route.
pub fn read_route(api: &Api, bot: &str) -> Result<Response, UseCaseError> {
    let digest_settings = settings(api.store.root());
    let cached = cached_pulls(api);
    let state_root = api.store.root().to_path_buf();
    let evidence = |dispatch: &Id, path: &str| {
        evidence_available(&state_root, dispatch, path)
    };
    let ports = DigestInputPorts {
        store: &*api.store,
        live: &api.live,
        clock: &*api.clock,
        cached_pulls: &cached,
        evidence_available: &evidence,
    };
    let read = app::read_digest(&ports, bot)?;
    let generated = generated_json(&digest_settings);
    match read.digest {
        Some(record) => {
            let mut value = digest_record_json(&record);
            value["regenerated"] = Value::Null;
            value["stale"] = json!(read.stale.unwrap_or(DigestStale::Changed).as_str());
            value["generated"] = generated;
            Ok(Response::ok(&value))
        }
        None => Ok(Response::ok(&json!({
            "digest": Value::Null,
            "generated": generated,
        }))),
    }
}

/// `POST /bots/{id}/digest`: explicit generation with one in-flight guard per
/// bot. A malformed body is 400 before anything else runs.
pub fn generate_route(
    api: &Api,
    bot: &str,
    body: &str,
) -> Result<Response, UseCaseError> {
    let force = parse_force(body)?;
    let bot_id = use_cases::bot(&*api.store, bot)?.id().clone();
    let Some(_guard) = try_begin(api.store.root(), bot_id.as_str()) else {
        return Ok(Response::error(
            409,
            "a digest generation is already in flight for this bot",
        ));
    };
    let digest_settings = match settings(api.store.root()) {
        Ok(settings) => settings,
        Err(error) => return Ok(Response::error(409, error.to_string())),
    };
    let cached = cached_pulls(api);
    let state_root = api.store.root().to_path_buf();
    let evidence = |dispatch: &Id, path: &str| {
        evidence_available(&state_root, dispatch, path)
    };
    let ports = DigestInputPorts {
        store: &*api.store,
        live: &api.live,
        clock: &*api.clock,
        cached_pulls: &cached,
        evidence_available: &evidence,
    };
    match app::generate_digest(
        &ports,
        &*api.summarizer,
        &digest_settings.model,
        digest_settings.timeout,
        bot_id.as_str(),
        force,
    )? {
        DigestGeneration::Empty => Ok(Response::ok(&json!({ "status": "empty" }))),
        DigestGeneration::Unchanged(record) => {
            let mut value = digest_record_json(&record);
            value["regenerated"] = json!(false);
            Ok(Response::ok(&value))
        }
        DigestGeneration::Generated(record) => {
            let mut value = digest_record_json(&record);
            value["regenerated"] = json!(true);
            Ok(Response::ok(&value))
        }
    }
}

fn parse_force(body: &str) -> Result<bool, UseCaseError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|_| {
        UseCaseError::Domain(monkey_domain::DomainError::Invalid(
            "body must be JSON".to_string(),
        ))
    })?;
    let object = value.as_object().ok_or_else(|| {
        UseCaseError::Domain(monkey_domain::DomainError::Invalid(
            "body must be a JSON object".to_string(),
        ))
    })?;
    match object.get("force") {
        None => Ok(false),
        Some(Value::Bool(force)) => Ok(*force),
        Some(_) => Err(UseCaseError::Domain(monkey_domain::DomainError::Invalid(
            "\"force\" must be a boolean".to_string(),
        ))),
    }
}

fn digest_record_json(record: &Digest) -> Value {
    let coverage = record.coverage();
    json!({
        "digest_version": record.version(),
        "bot": record.bot().as_str(),
        "kind": record.kind().as_str(),
        "scope": record.scope().as_str(),
        "generated_at": stamp_to_string(record.generated_at()),
        "input_at": stamp_to_string(record.input_at()),
        "input_fingerprint": record.input_fingerprint(),
        "regenerated": Value::Null,
        "lines": record.lines().iter().map(|line| json!({
            "kind": line.kind().as_str(),
            "text": line.text(),
            "refs": line.refs(),
        })).collect::<Vec<_>>(),
        "suggestions": record.suggestions().iter().map(|suggestion| {
            let target = match suggestion.target() {
                DigestTarget::Ask(id) => json!({ "ask": id.as_str() }),
                DigestTarget::Dispatch(id) => json!({ "dispatch": id.as_str() }),
                DigestTarget::Pull(url) => json!({ "pull": url }),
                DigestTarget::Thread(id) => json!({ "thread": id.as_str() }),
            };
            json!({
                "kind": suggestion.kind().as_str(),
                "target": target,
                "title": suggestion.title(),
                "detail": suggestion.detail(),
                "refs": suggestion.refs(),
            })
        }).collect::<Vec<_>>(),
        "coverage": {
            "state": {
                "status": app::DIGEST_STATE_STATUS,
                "read_at": stamp_to_string(coverage.read_at),
            },
            "model": {
                "model": coverage.model,
                "generated_ms": coverage.generated_ms,
            },
            "github_pulls": {
                "read": app::DIGEST_GITHUB_READ,
                "cached_rows": coverage.github_pulls.cached_rows,
                "unknown_refs": coverage.github_pulls.unknown_refs,
            },
            "dropped": {
                "lines": coverage.dropped.lines,
                "suggestions": coverage.dropped.suggestions,
                "unresolved_refs": coverage.dropped.unresolved_refs,
                "kinds": coverage.dropped.kinds,
            },
            "limitations": coverage.limitations,
        },
    })
}
