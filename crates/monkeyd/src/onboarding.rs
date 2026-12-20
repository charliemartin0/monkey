use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use monkey_app::{EngineKind, EngineStatus, ProjectStore};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::api::Api;
use crate::http::Response;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    base_url: String,
    model: String,
    key_file: String,
    #[serde(default)]
    context_window: Option<u32>,
    #[serde(default)]
    max_output_tokens: Option<u32>,
}

fn invalid(section: &str, field: &str, reason: &str) -> Response {
    Response::json(
        400,
        &json!({"section": section, "field": field, "reason": reason}),
    )
}

fn load(root: &Path) -> Result<toml::Value, Response> {
    match fs::read_to_string(root.join("config.toml")) {
        Ok(text) => toml::from_str(&text).map_err(|_| Response::error(500, "invalid config.toml")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(toml::Value::Table(toml::map::Map::new()))
        }
        Err(_) => Err(Response::error(500, "cannot read config.toml")),
    }
}

pub(crate) fn is_managed(root: &Path) -> bool {
    load(root)
        .ok()
        .is_some_and(|config| str_at(&config, "engine", "base_url").is_some())
}

fn save(root: &Path, config: &toml::Value) -> Result<(), Response> {
    let text = toml::to_string(config).map_err(|_| Response::error(500, "cannot encode config"))?;
    fs::create_dir_all(root).map_err(|_| Response::error(500, "cannot create state root"))?;
    let mut temp = tempfile::NamedTempFile::new_in(root)
        .map_err(|_| Response::error(500, "cannot write config"))?;
    temp.write_all(text.as_bytes())
        .map_err(|_| Response::error(500, "cannot write config"))?;
    temp.as_file()
        .sync_all()
        .map_err(|_| Response::error(500, "cannot sync config"))?;
    temp.persist(root.join("config.toml"))
        .map_err(|_| Response::error(500, "cannot commit config"))?;
    Ok(())
}

fn key(path: &Path) -> Result<String, &'static str> {
    let meta = fs::metadata(path).map_err(|_| "missing")?;
    if !meta.is_file() {
        return Err("not_file");
    }
    if meta.permissions().mode() & 0o777 != 0o600 {
        return Err("insecure");
    }
    let value = fs::read_to_string(path).map_err(|_| "unreadable")?;
    let value = value.trim();
    if value.is_empty() {
        return Err("empty");
    }
    Ok(value.to_string())
}

pub(crate) fn legacy_key_usable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o077 == 0)
        && fs::read_to_string(path).is_ok_and(|value| !value.trim().is_empty())
}

fn key_view(path: &Path) -> Value {
    let reason = key(path).err();
    json!({"path":path, "expected_mode":"0600", "set":reason != Some("missing"),
        "usable":reason.is_none(), "reason":reason})
}

fn endpoint(body: &str, section: &str) -> Result<Endpoint, Response> {
    let mut input: Endpoint =
        serde_json::from_str(body).map_err(|_| invalid(section, "body", "invalid_fields"))?;
    let parsed = Url::parse(input.base_url.trim())
        .map_err(|_| invalid(section, "base_url", "invalid_url"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(invalid(section, "base_url", "invalid_url"));
    }
    input.base_url = parsed.as_str().trim_end_matches('/').to_string();
    input.model = input.model.trim().to_string();
    if input.model.is_empty() || input.model.chars().any(char::is_whitespace) {
        return Err(invalid(section, "model", "invalid_model"));
    }
    if input.context_window == Some(0) {
        return Err(invalid(section, "context_window", "must_be_positive"));
    }
    if input.max_output_tokens == Some(0) {
        return Err(invalid(section, "max_output_tokens", "must_be_positive"));
    }
    if matches!((input.context_window, input.max_output_tokens), (Some(context), Some(output)) if output > context)
    {
        return Err(invalid(
            section,
            "max_output_tokens",
            "exceeds_context_window",
        ));
    }
    if section == "image" && (input.context_window.is_some() || input.max_output_tokens.is_some()) {
        return Err(invalid(section, "body", "invalid_fields"));
    }
    if !Path::new(&input.key_file).is_absolute() {
        return Err(invalid(section, "key_file", "absolute_path_required"));
    }
    key(Path::new(&input.key_file)).map_err(|reason| invalid(section, "key_file", reason))?;
    Ok(input)
}

fn str_at<'a>(config: &'a toml::Value, section: &str, field: &str) -> Option<&'a str> {
    config.get(section)?.get(field)?.as_str()
}

fn safe_base_url(config: &toml::Value, section: &str) -> Option<String> {
    literal_url(str_at(config, section, "base_url")?)
}

fn literal_url(value: &str) -> Option<String> {
    if value.contains(['$', '{', '}']) {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url.to_string())
}

#[derive(Default)]
struct LegacyMetadata {
    base_url: Option<String>,
    context_window: Option<u32>,
    max_output_tokens: Option<u32>,
}

fn legacy_metadata(root: &Path, model: &str) -> Option<LegacyMetadata> {
    let (provider, model_id) = model.split_once('/')?;
    if provider.is_empty() || model_id.is_empty() {
        return None;
    }
    let engine = crate::config::EngineConfig::load(root).ok().flatten()?;
    let path = ["models.yml", "models.yaml"]
        .iter()
        .map(|name| engine.agent_dir.join(name))
        .find(|path| path.exists())?;
    let file = fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(1_048_577).read_to_string(&mut text).ok()?;
    if text.len() > 1_048_576 {
        return None;
    }
    let yaml: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    let providers = yaml.get("providers")?.as_mapping()?;
    let provider = providers.get(serde_yaml::Value::String(provider.to_string()))?;
    let base_url = provider
        .get("baseUrl")
        .and_then(serde_yaml::Value::as_str)
        .and_then(literal_url);
    let matching: Vec<_> = provider
        .get("models")
        .and_then(serde_yaml::Value::as_sequence)
        .into_iter()
        .flatten()
        .filter(|model| model.get("id").and_then(serde_yaml::Value::as_str) == Some(model_id))
        .collect();
    let (context_window, max_output_tokens) = if matching.len() == 1 {
        let entry = matching[0];
        let context = entry
            .get("contextWindow")
            .and_then(serde_yaml::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0);
        let output = entry
            .get("maxTokens")
            .and_then(serde_yaml::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0);
        match (context, output) {
            (Some(context), Some(output)) if output <= context => (Some(context), Some(output)),
            (Some(_), Some(_)) => (None, None),
            values => values,
        }
    } else {
        (None, None)
    };
    Some(LegacyMetadata {
        base_url,
        context_window,
        max_output_tokens,
    })
}

fn path_for(root: &Path, path: Option<&str>, default: &str) -> PathBuf {
    let path = PathBuf::from(path.unwrap_or(default));
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

fn capabilities_json(kind: EngineKind) -> Value {
    let caps = monkey_app::EngineCapabilities::for_kind(kind);
    json!({
        "persistent_session": caps.persistent_session,
        "resume_by_id": caps.resume_by_id,
        "mid_turn_steering": caps.mid_turn_steering,
        "thinking_stream": caps.thinking_stream,
        "tool_events": caps.tool_events,
        "ask_person": caps.ask_person,
        "subagents": caps.subagents,
        "worktree_fan_out": caps.worktree_fan_out,
        "host_tools": caps.host_tools,
    })
}

pub(crate) fn engine_hints(kind: EngineKind) -> (&'static str, &'static str) {
    match kind {
        EngineKind::Omp => (
            "Install omp 19.6.1 and make `omp` available (`$MONKEY_OMP` or PATH).",
            "Configure a model key with `monkeyd config key` and models.yml in the agent directory.",
        ),
        EngineKind::ClaudeCode => (
            "Install Claude Code so `claude` is on PATH (`$MONKEY_CLAUDE` overrides it).",
            "Run `claude auth login`; Monkey uses the CLI's own sign-in and never stores a key.",
        ),
        EngineKind::Codex => (
            "Install the Codex CLI so `codex` is on PATH (`$MONKEY_CODEX` overrides it).",
            "Run `codex login`; Monkey uses the CLI's own sign-in and never stores a key.",
        ),
        EngineKind::GrokBuild => (
            "Install Grok Build so `grok` is on PATH (`$MONKEY_GROK` overrides it).",
            "Run `grok login` (or `grok login --device-auth` on SSH); Monkey uses the CLI's own sign-in and never stores a key.",
        ),
    }
}

/// The settings one engine kind takes, as the window edits them. omp owns the
/// model selector, the extra overlay, its own agent directory and the key's
/// presence; a CLI engine takes an overlay only and never holds a key here.
fn engine_settings_json(
    kind: EngineKind,
    root: &Path,
    config: &toml::Value,
    engine_key: &Path,
) -> Value {
    let configured = config.get("engine").is_some_and(|section| {
        let raw = section
            .get("kind")
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("omp");
        raw == kind.as_str()
    });
    let field = |name: &str| {
        configured
            .then(|| str_at(config, "engine", name))
            .flatten()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    let mut settings = json!({
        "kind": kind.as_str(),
        "label": kind.label(),
        "bin": crate::engine::bin_for(kind).to_string_lossy(),
        "model": field("model"),
        "overlay": field("overlay").map(|value| path_for(root, Some(value), "")),
    });
    if kind == EngineKind::Omp {
        let agent_dir = field("agent_dir")
            .map(|value| path_for(root, Some(value), ""))
            .unwrap_or_else(|| root.join("engine").join("omp"));
        let key_meta = fs::metadata(engine_key).ok().filter(|meta| meta.is_file());
        settings["agent_dir"] = json!(agent_dir.to_string_lossy());
        settings["key_present"] = json!(key_meta.is_some());
        settings["key_mode_ok"] =
            json!(key_meta.is_some_and(|meta| meta.permissions().mode() & 0o777 == 0o600));
    }
    settings
}

fn engine_entries(
    selected: Option<EngineKind>,
    omp_version: crate::engine::VersionStatus,
    root: &Path,
    config: &toml::Value,
    engine_key: &Path,
) -> (Value, Value) {
    let mut entries = Vec::new();
    let mut selected_entry = Value::Null;
    for kind in EngineKind::ALL {
        let probe =
            if kind == EngineKind::Omp && omp_version != crate::engine::VersionStatus::Unchecked {
                let status = match omp_version {
                    crate::engine::VersionStatus::Ok => EngineStatus::Ok,
                    crate::engine::VersionStatus::Missing => EngineStatus::MissingBinary,
                    crate::engine::VersionStatus::Incompatible => EngineStatus::Incompatible,
                    crate::engine::VersionStatus::Timeout => EngineStatus::Timeout,
                    crate::engine::VersionStatus::Error => EngineStatus::Error,
                    crate::engine::VersionStatus::Unchecked => EngineStatus::Unchecked,
                };
                crate::engine::Probe {
                    status,
                    version: (status == EngineStatus::Ok).then(|| "omp/19.6.1".to_string()),
                    detail: (status == EngineStatus::Incompatible)
                        .then(|| "omp must be 19.6.1".to_string()),
                }
            } else {
                crate::engine::probe(kind)
            };
        let (install_hint, sign_in_hint) = engine_hints(kind);
        let bin = crate::engine::bin_for(kind);
        let entry = json!({
            "kind": kind.as_str(),
            "label": kind.label(),
            "bin": bin.to_string_lossy(),
            "status": probe.status.as_str(),
            "detail": probe.detail,
            "version": probe.version,
            "install_hint": install_hint,
            "sign_in_hint": sign_in_hint,
            "model_required": kind.model_required(),
            "capabilities": capabilities_json(kind),
            "settings": engine_settings_json(kind, root, config, engine_key),
        });
        if selected == Some(kind) {
            selected_entry = entry.clone();
        }
        entries.push(entry);
    }
    (Value::Array(entries), selected_entry)
}

/// The `[route]` settings view, read from `config.toml` in the #88 settings
/// style. Slice 1 has no write route: editing config.toml is how routing is
/// enabled. The key is reported only as present/missing, never echoed.
fn route_json(root: &Path, config: &toml::Value) -> Value {
    let route = crate::config::RouteConfig::from_value(root, config);
    let snapshots = monkey_app::snapshots();
    let key_present = key(&route.subscription.key_file).is_ok();
    json!({
        "enabled": route.enabled,
        "mode": route.mode,
        "backend": route.backend,
        "modes": ["subscription", "priced"],
        "backends": ["rules", "jev"],
        "reserve_pct": route.reserve_pct,
        "spend_down_hours": route.spend_down_hours,
        "allow_overage": route.allow_overage,
        "models": route.models.iter().map(|model| json!({
            "engine_kind": model.engine_kind.map(EngineKind::as_str),
            "model": model.model,
            "strength": model.strength,
            "burn": model.burn,
            "subscription_eligible": model.subscription_eligible,
            "context_tokens": model.context_tokens,
            "ability": model.ability,
        })).collect::<Vec<_>>(),
        "ability_floor": route.ability_floor,
        "price_overrides": route.price_overrides.iter().map(|row| json!({
            "model": row.model,
            "engine_kind": row.engine_kind.map(EngineKind::as_str).unwrap_or("*"),
            "input_usd_per_mtok": row.input_usd_per_mtok,
            "cached_input_usd_per_mtok": row.cached_input_usd_per_mtok,
            "output_usd_per_mtok": row.output_usd_per_mtok,
            "context_tokens": row.context_tokens,
            "currency": row.currency,
            "billing_route": row.billing_route,
        })).collect::<Vec<_>>(),
        "abilities": {
            "snapshot_version": snapshots.abilities_meta.snapshot_version,
            "source": snapshots.abilities_meta.source_url,
            "index_version": snapshots.abilities_meta.index_version,
            "fetched_at": snapshots.abilities_meta.fetched_at,
        },
        "prices": {
            "snapshot_version": snapshots.prices_meta.snapshot_version,
            "source": snapshots.prices_meta.source_url,
            "fetched_at": snapshots.prices_meta.fetched_at,
        },
        "jev": {
            "base_url": route.jev.base_url,
            "model": route.jev.model,
            "key_file": route.jev.key_file,
            "key": match key(&route.jev.key_file) {
                Ok(_) => "present",
                Err(reason) => reason,
            },
            "configured": route.jev_section_present
                && !route.jev.base_url.trim().is_empty()
                && key(&route.jev.key_file).is_ok(),
            "min_probability": route.jev.min_probability,
            "timeout_ms": route.jev.timeout_ms,
            "max_instruction_chars": route.jev.max_instruction_chars,
        },
        "subscription": {
            "provider": route.subscription.provider,
            "quota_base_url": route.subscription.quota_base_url,
            "key_file": route.subscription.key_file,
            "key": if key_present { "present" } else { "missing" },
            "refresh_secs": route.subscription.refresh_secs,
        },
    })
}

fn budget_json(budget: &monkey_app::Budget) -> Value {
    json!({
        "usage_pct": budget.usage_pct,
        "renews_at": budget.renews_at.map(monkey_fs::dto::stamp_to_string),
        "limit": budget.limit,
        "source": budget.source,
        "fetched_at": budget.fetched_at.map(monkey_fs::dto::stamp_to_string),
    })
}

/// The route settings view plus one explicit quota read. GET /config never
/// calls the quota endpoint; this route is how a client asks for the parsed
/// budget and its typed failure states.
pub fn route_view(api: &Api) -> Response {
    let root = api.store.root();
    let config = match load(root) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let quota = match api.dispatches.read_quota() {
        Ok(budget) => json!({
            "state": "ok",
            "budget": budget_json(&budget),
            "reason": Value::Null,
        }),
        Err(error) => json!({
            "state": error.code(),
            "budget": Value::Null,
            "reason": error.to_string(),
        }),
    };
    Response::ok(&json!({
        "config_version": 1,
        "route": route_json(root, &config),
        "quota": quota,
    }))
}

pub fn config(api: &Api) -> Response {
    let root = api.store.root();
    let config = match load(root) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let legacy_key = str_at(&config, "model", "key_file");
    let engine_key = path_for(
        root,
        str_at(&config, "engine", "key_file").or(legacy_key),
        "model.key",
    );
    let image_key = path_for(
        root,
        str_at(&config, "image", "key_file").filter(|value| !value.trim().is_empty()),
        "image.key",
    );
    let projects = match api.store.projects() {
        Ok(projects) => projects,
        Err(_) => return Response::error(500, "cannot read projects"),
    };
    let engine_model = str_at(&config, "engine", "model");
    let managed = str_at(&config, "engine", "base_url").is_some();
    let engine_section = config.get("engine").is_some();
    let engine_kind_raw = engine_section.then(|| {
        str_at(&config, "engine", "kind")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("omp")
            .to_string()
    });
    let engine_kind = engine_kind_raw.as_deref().and_then(EngineKind::parse);
    let version = api
        .binding
        .as_ref()
        .map(|binding| binding.version())
        .unwrap_or(crate::engine::VersionStatus::Unchecked);
    let (engine_entries_json, selected_entry) =
        engine_entries(engine_kind, version, root, &config, &engine_key);
    let legacy = (!managed)
        .then(|| engine_model.and_then(|model| legacy_metadata(root, model)))
        .flatten()
        .unwrap_or_default();
    let engine_url = safe_base_url(&config, "engine").or(legacy.base_url);
    let context_window = config
        .get("engine")
        .and_then(|v| v.get("context_window"))
        .and_then(toml::Value::as_integer)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0)
        .or(legacy.context_window);
    let max_output_tokens = config
        .get("engine")
        .and_then(|v| v.get("max_output_tokens"))
        .and_then(toml::Value::as_integer)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0)
        .or(legacy.max_output_tokens);
    let limits_valid = matches!((context_window, max_output_tokens), (Some(context), Some(output)) if output <= context);
    let engine_url_status = if engine_url.is_some() {
        "set"
    } else if engine_model.is_some_and(|model| !model.is_empty()) {
        "needs_reentry"
    } else {
        "unset"
    };
    let image_set = str_at(&config, "image", "base_url").is_some_and(|v| !v.is_empty())
        && str_at(&config, "image", "model").is_some_and(|v| !v.is_empty());
    let image_skipped = config
        .get("image")
        .and_then(|v| v.get("skipped"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let legacy_ready = if managed {
        key(&engine_key).is_ok()
            && (str_at(&config, "engine", "legacy_agent_dir").is_some()
                || crate::config::ModelConfig::load(root)
                    .is_ok_and(|model| model.read_key().is_ok()))
    } else {
        match engine_model {
            Some(model) => !model.is_empty() && legacy_key_usable(&engine_key),
            None => {
                crate::config::ModelConfig::load(root).is_ok_and(|model| model.read_key().is_ok())
            }
        }
    };
    let selected_status = selected_entry
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or(if engine_section {
            "error"
        } else {
            "unconfigured"
        });
    let selected_detail = selected_entry.get("detail").cloned().unwrap_or(Value::Null);
    let selected_version = selected_entry
        .get("version")
        .cloned()
        .unwrap_or(Value::Null);
    let cli_engine = engine_kind.filter(|kind| *kind != EngineKind::Omp);
    let step = if let Some(_kind) = cli_engine {
        if selected_status != EngineStatus::Ok.as_str() {
            Some("engine")
        } else if (!image_set || key(&image_key).is_err()) && !image_skipped {
            Some("image")
        } else if projects.is_empty() {
            Some("project")
        } else {
            None
        }
    } else if managed && (version != crate::engine::VersionStatus::Ok || !limits_valid) {
        Some("engine")
    } else if legacy_ready {
        None
    } else if engine_model.is_none_or(str::is_empty) || key(&engine_key).is_err() {
        Some("engine")
    } else if (!image_set || key(&image_key).is_err()) && !image_skipped {
        Some("image")
    } else if projects.is_empty() {
        Some("project")
    } else {
        None
    };
    Response::ok(&json!({
        "config_version": 1,
        "base_url":safe_base_url(&config,"model"),
        "model":str_at(&config,"model","model"),
        "key_file":path_for(root, legacy_key, "model.key"),
        "key": if legacy_key_usable(&path_for(root, legacy_key, "model.key")) {"present"} else {"missing"},
        "bootstrap": if let Some(step) = step { json!({"state":"unconfigured", "step":step}) } else {json!({"state":"configured", "step":null})},
        "engine": {
            "kind": engine_kind.map(EngineKind::as_str).or(engine_kind_raw.as_deref()),
            "label": engine_kind.map(EngineKind::label),
            "status": selected_status,
            "detail": selected_detail,
            "version": selected_version,
            "capabilities": engine_kind.map(capabilities_json),
            "engines": engine_entries_json,
            "model":engine_model, "base_url":engine_url, "base_url_status":engine_url_status,
            "context_window":context_window, "max_output_tokens":max_output_tokens,
            "limits_status":if limits_valid {"set"} else {"needs_input"},
            "omp":{"bin":crate::engine::omp_bin(), "expected_version":"19.6.1", "status":version.as_str()},
            "key":key_view(&engine_key), "probed":config.get("engine").and_then(|v|v.get("probed")).and_then(toml::Value::as_bool).unwrap_or(false),
            "operator_only":{"overlay":str_at(&config,"engine","overlay").is_some()}},
        "image": {"model":str_at(&config,"image","model"), "base_url":safe_base_url(&config,"image"),
            "key":key_view(&image_key), "set":image_set, "skipped":image_skipped,
            "probed":config.get("image").and_then(|v|v.get("probed")).and_then(toml::Value::as_bool).unwrap_or(false)},
        "route": route_json(root, &config)
    }))
}

pub fn bootstrap(api: &Api) -> Response {
    let response = config(api);
    if response.status != 200 {
        return response;
    }
    let value: Value = match serde_json::from_slice(&response.body) {
        Ok(value) => value,
        Err(_) => return Response::error(500, "cannot read bootstrap"),
    };
    Response::ok(&value["bootstrap"])
}

pub fn save_endpoint(api: &Api, section: &str, body: &str) -> Response {
    let input = match endpoint(body, section) {
        Ok(input) => input,
        Err(e) => return e,
    };
    if section == "engine" && input.context_window.is_none() {
        return invalid(section, "context_window", "required");
    }
    if section == "engine" && input.max_output_tokens.is_none() {
        return invalid(section, "max_output_tokens", "required");
    }
    let Some(binding) = &api.binding else {
        return Response::error(503, "configuration unavailable");
    };
    let Ok(_guard) = binding.activity.try_write() else {
        return Response::json(409, &json!({"reason":"active_turn"}));
    };
    if api.live.running() != 0 || api.dispatches.running() != 0 {
        return Response::json(409, &json!({"reason":"active_turn"}));
    }
    let root = api.store.root();
    let mut config = match load(root) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let was_managed = str_at(&config, "engine", "base_url").is_some();
    let Some(table) = config.as_table_mut() else {
        return Response::error(500, "invalid config.toml");
    };
    let mut section_value = table
        .get(section)
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    section_value.insert("base_url".into(), input.base_url.clone().into());
    section_value.insert("key_file".into(), input.key_file.clone().into());
    let mut replacement = None;
    let mut replacement_version = None;
    if section == "engine" {
        section_value.insert("kind".into(), EngineKind::Omp.as_str().into());
        let dir_root = root.join("engine").join("managed");
        if fs::create_dir_all(&dir_root).is_err() {
            return Response::error(500, "cannot create engine projection");
        }
        let dir = match tempfile::Builder::new()
            .prefix("provider-")
            .tempdir_in(dir_root)
        {
            Ok(dir) => dir.keep(),
            Err(_) => return Response::error(500, "cannot create engine projection"),
        };
        let previous = crate::config::EngineConfig::load(root)
            .ok()
            .flatten()
            .map(|engine| engine.agent_dir);
        if !was_managed && let Some(previous) = &previous {
            section_value.insert(
                "legacy_agent_dir".into(),
                previous.to_string_lossy().to_string().into(),
            );
        }
        let sessions = previous
            .as_ref()
            .map(|path| path.join("sessions"))
            .unwrap_or_else(|| root.join("engine").join("sessions"));
        if fs::create_dir_all(&sessions).is_err() {
            return Response::error(500, "cannot preserve engine sessions");
        }
        let sessions = match sessions.canonicalize() {
            Ok(path) => path,
            Err(_) => return Response::error(500, "cannot preserve engine sessions"),
        };
        if std::os::unix::fs::symlink(sessions, dir.join("sessions")).is_err() {
            return Response::error(500, "cannot preserve engine sessions");
        }
        if let Some(previous) = previous {
            for name in ["config.yml", "config.yaml", "mcp.json", "skills"] {
                let path = previous.join(name);
                if path.exists() {
                    let source = match path.canonicalize() {
                        Ok(source) => source,
                        Err(_) => return Response::error(500, "cannot preserve engine settings"),
                    };
                    if std::os::unix::fs::symlink(source, dir.join(name)).is_err() {
                        return Response::error(500, "cannot preserve engine settings");
                    }
                }
            }
        }
        let model = format!("monkey/{}", input.model);
        let context_window = input.context_window.expect("validated context window");
        let max_output_tokens = input.max_output_tokens.expect("validated output limit");
        let document = format!(
            "providers:\n  monkey:\n    baseUrl: {}\n    apiKey: MONKEY_MODEL_API_KEY\n    models:\n      - id: {}\n        name: {}\n        api: openai-completions\n        reasoning: false\n        input: [text]\n        contextWindow: {}\n        maxTokens: {}\n        cost: {{input: 0, output: 0, cacheRead: 0, cacheWrite: 0}}\n",
            json!(input.base_url),
            json!(input.model),
            json!(input.model),
            context_window,
            max_output_tokens,
        );
        if fs::write(dir.join("models.yml"), document).is_err() {
            return Response::error(500, "cannot write engine projection");
        }
        let overlay = section_value
            .get("overlay")
            .and_then(toml::Value::as_str)
            .map(|value| path_for(root, Some(value), ""));
        let version = crate::engine::check_version();
        replacement_version = Some(version);
        let started = if version == crate::engine::VersionStatus::Ok {
            match crate::engine::start_managed(
                root,
                &model,
                Path::new(&input.key_file),
                &dir,
                overlay,
            ) {
                Ok(started) => started,
                Err(_) => return Response::error(500, "cannot prepare engine"),
            }
            .into()
        } else {
            None
        };
        if let Some(omp) = started.as_ref().and_then(|started| started.omp.as_ref()) {
            crate::bots::project(api.store.as_ref(), omp);
        }
        section_value.insert("model".into(), model.into());
        section_value.insert("agent_dir".into(), dir.to_string_lossy().to_string().into());
        section_value.insert("probed".into(), false.into());
        section_value.insert("context_window".into(), i64::from(context_window).into());
        section_value.insert(
            "max_output_tokens".into(),
            i64::from(max_output_tokens).into(),
        );
        replacement = started;
    } else {
        section_value.insert("model".into(), input.model.into());
        section_value.insert("skipped".into(), false.into());
        section_value.insert("probed".into(), false.into());
    }
    table.insert(section.into(), toml::Value::Table(section_value));
    if let Err(e) = save(root, &config) {
        return e;
    }
    if let Some(started) = replacement {
        if let Some(omp) = &started.omp {
            crate::scheduler::supervise(omp.clone(), monkey_omp::EngineConfig::IDLE, Arc::clone(api.dispatches.drain()));
        }
        binding.replace(started);
    }
    if let Some(version) = replacement_version {
        binding.set_version(version);
    }
    config_response(api)
}

fn config_response(api: &Api) -> Response {
    config(api)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineKindInput {
    kind: String,
    #[serde(default)]
    model: Option<String>,
}

/// Selects the engine kind. The selection is saved even when the CLI is
/// missing or logged out; the response carries the typed state and the binding
/// stays unavailable rather than falling back to omp.
pub fn save_engine_kind(api: &Api, body: &str) -> Response {
    let input: EngineKindInput = match serde_json::from_str(body) {
        Ok(input) => input,
        Err(_) => return invalid("engine", "body", "invalid_fields"),
    };
    let Some(kind) = EngineKind::parse(&input.kind) else {
        return invalid("engine", "kind", "invalid_kind");
    };
    let Some(binding) = &api.binding else {
        return Response::error(503, "configuration unavailable");
    };
    let Ok(_guard) = binding.activity.try_write() else {
        return Response::json(409, &json!({"reason":"active_turn"}));
    };
    if api.live.running() != 0 || api.dispatches.running() != 0 {
        return Response::json(409, &json!({"reason":"active_turn"}));
    }
    let root = api.store.root();
    if let Err(error) = crate::config::set_engine_kind(root, kind, input.model.as_deref()) {
        return match error {
            crate::config::ConfigError::MissingField("engine.model", _) => {
                invalid("engine", "model", "required")
            }
            other => Response::error(400, other.to_string()),
        };
    }
    let section = match crate::config::EngineConfig::load(root) {
        Ok(Some(section)) => section,
        Ok(None) => return config_response(api),
        Err(error) => return Response::error(500, error.to_string()),
    };
    let started = if kind == EngineKind::Omp {
        let checked = crate::engine::check_version();
        binding.set_version(checked);
        if checked != crate::engine::VersionStatus::Ok {
            crate::engine::unavailable()
        } else {
            match crate::engine::start_section(root, section) {
                Ok(started) => started,
                Err(error) => crate::engine::unavailable_for(kind, EngineStatus::Error, error),
            }
        }
    } else {
        match crate::engine::start_section(root, section) {
            Ok(started) => started,
            Err(error) => crate::engine::unavailable_for(kind, EngineStatus::Error, error),
        }
    };
    if let Some(omp) = started.omp.as_ref() {
        crate::bots::project(api.store.as_ref(), omp);
        crate::scheduler::supervise(omp.clone(), monkey_omp::EngineConfig::IDLE, Arc::clone(api.dispatches.drain()));
    }
    binding.replace(started);
    config_response(api)
}

/// The nonempty value a settings field carries: absence and an explicit null
/// (or an empty string) both mean "leave the setting alone" to the checks.
fn trimmed_setting(value: &Option<Option<String>>) -> Option<&str> {
    match value {
        Some(Some(value)) => Some(value.trim()).filter(|value| !value.is_empty()),
        _ => None,
    }
}

/// A field that is absent keeps its stored value and a field that is `null`
/// clears it, so `Option<Option<String>>` needs help telling the two apart:
/// serde reads `null` as plain absence otherwise.
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineSettingsInput {
    kind: String,
    #[serde(default, deserialize_with = "double_option")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    overlay: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    agent_dir: Option<Option<String>>,
}

/// A path with `.` and `..` folded in, so containment does not depend on which
/// parts of the state root exist yet.
fn normalized(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}

fn overlay_checked(root: &Path, raw: &str) -> Result<(), Response> {
    let overlay = path_for(root, Some(raw), "");
    match fs::metadata(&overlay) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(invalid("engine", "overlay", "overlay_not_found"))
        }
        Err(_) => Err(invalid("engine", "overlay", "overlay_unreadable")),
        Ok(meta) if !meta.is_file() => Err(invalid("engine", "overlay", "overlay_unreadable")),
        Ok(_) => fs::read_to_string(&overlay)
            .map(|_| ())
            .map_err(|_| invalid("engine", "overlay", "overlay_unreadable")),
    }
}

/// Saves one engine kind's settings: omp's model selector, extra overlay and
/// agent directory, or the overlay a CLI engine takes. The save persists even
/// when the kind's binary is missing — availability is the picker's typed
/// state — and posting a kind other than the stored one selects it, like
/// `save_engine_kind`.
pub fn save_engine_settings(api: &Api, body: &str) -> Response {
    let input: EngineSettingsInput = match serde_json::from_str(body) {
        Ok(input) => input,
        Err(_) => return invalid("engine", "body", "invalid_fields"),
    };
    let Some(kind) = EngineKind::parse(&input.kind) else {
        return invalid("engine", "kind", "invalid_kind");
    };
    for (field, value) in [("model", &input.model), ("agent_dir", &input.agent_dir)] {
        if kind != EngineKind::Omp && trimmed_setting(value).is_some() {
            return invalid("engine", field, "not_a_setting_for_kind");
        }
    }
    if let Some(overlay) = trimmed_setting(&input.overlay)
        && let Err(response) = overlay_checked(api.store.root(), overlay)
    {
        return response;
    }
    if let Some(agent_dir) = trimmed_setting(&input.agent_dir) {
        let root = normalized(api.store.root());
        if !normalized(&path_for(api.store.root(), Some(agent_dir), "")).starts_with(&root) {
            return invalid("engine", "agent_dir", "agent_dir_outside_state_root");
        }
    }
    let Some(binding) = &api.binding else {
        return Response::error(503, "configuration unavailable");
    };
    let Ok(_guard) = binding.activity.try_write() else {
        return Response::json(409, &json!({"reason":"active_turn"}));
    };
    if api.live.running() != 0 || api.dispatches.running() != 0 {
        return Response::json(409, &json!({"reason":"active_turn"}));
    }
    let root = api.store.root();
    if let Some(agent_dir) = trimmed_setting(&input.agent_dir)
        && fs::create_dir_all(path_for(root, Some(agent_dir), "")).is_err()
    {
        return Response::error(500, "cannot create agent directory");
    }
    let settings = crate::config::EngineSettings {
        kind,
        model: input.model,
        overlay: input.overlay,
        agent_dir: input.agent_dir,
    };
    if let Err(error) = crate::config::save_engine_settings(root, settings) {
        return match error {
            crate::config::ConfigError::MissingField("engine.model", _) => {
                invalid("engine", "model", "model_required")
            }
            other => Response::error(500, other.to_string()),
        };
    }
    let section = match crate::config::EngineConfig::load(root) {
        Ok(Some(section)) => section,
        Ok(None) => return config_response(api),
        Err(error) => return Response::error(500, error.to_string()),
    };
    let started = if kind == EngineKind::Omp {
        let checked = crate::engine::check_version();
        binding.set_version(checked);
        if checked != crate::engine::VersionStatus::Ok {
            crate::engine::unavailable()
        } else {
            match crate::engine::start_section(root, section) {
                Ok(started) => started,
                Err(error) => crate::engine::unavailable_for(kind, EngineStatus::Error, error),
            }
        }
    } else {
        match crate::engine::start_section(root, section) {
            Ok(started) => started,
            Err(error) => crate::engine::unavailable_for(kind, EngineStatus::Error, error),
        }
    };
    if let Some(omp) = started.omp.as_ref() {
        crate::bots::project(api.store.as_ref(), omp);
        crate::scheduler::supervise(omp.clone(), monkey_omp::EngineConfig::IDLE, Arc::clone(api.dispatches.drain()));
    }
    binding.replace(started);
    config_response(api)
}

fn route_setting_number(value: &Value) -> Result<Option<f64>, ()> {
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()).map(Some).ok_or(()),
        _ => Err(()),
    }
}

fn route_models(value: &Value) -> Result<Option<Vec<crate::config::RouteModelConfig>>, Response> {
    let invalid_entry = || invalid("route", "models", "invalid_model_entry");
    match value {
        Value::Null => Ok(None),
        Value::Array(items) => {
            let mut models = Vec::with_capacity(items.len());
            for item in items {
                let Some(object) = item.as_object() else {
                    return Err(invalid_entry());
                };
                let allowed = [
                    "engine_kind",
                    "model",
                    "strength",
                    "burn",
                    "subscription_eligible",
                    "context_tokens",
                    "ability",
                ];
                if object.keys().any(|key| !allowed.contains(&key.as_str())) {
                    return Err(invalid_entry());
                }
                let Some(model) = object
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                else {
                    return Err(invalid_entry());
                };
                let Some(strength) = object
                    .get("strength")
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite())
                else {
                    return Err(invalid_entry());
                };
                let Some(burn) = object
                    .get("burn")
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite() && *value >= 0.0)
                else {
                    return Err(invalid_entry());
                };
                let subscription_eligible = match object.get("subscription_eligible") {
                    None => true,
                    Some(Value::Bool(value)) => *value,
                    Some(_) => return Err(invalid_entry()),
                };
                let context_tokens = match object.get("context_tokens") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(number)) => {
                        let Some(value) = number
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0)
                        else {
                            return Err(invalid_entry());
                        };
                        Some(value)
                    }
                    Some(_) => return Err(invalid_entry()),
                };
                let engine_kind = match object.get("engine_kind") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(value)) => match EngineKind::parse(value) {
                        Some(kind) => Some(kind),
                        None => return Err(invalid_entry()),
                    },
                    Some(_) => return Err(invalid_entry()),
                };
                let ability = match object.get("ability") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(number)) => {
                        let Some(value) = number
                            .as_f64()
                            .filter(|value| value.is_finite() && *value >= 0.0 && *value <= 1.0)
                        else {
                            return Err(invalid_entry());
                        };
                        Some(value)
                    }
                    Some(_) => return Err(invalid_entry()),
                };
                models.push(crate::config::RouteModelConfig {
                    engine_kind,
                    model: model.to_string(),
                    strength,
                    burn,
                    subscription_eligible,
                    context_tokens,
                    ability,
                });
            }
            Ok(Some(models))
        }
        _ => Err(invalid_entry()),
    }
}

fn route_price_overrides(
    value: &Value,
) -> Result<Option<Vec<crate::config::RoutePriceConfig>>, Response> {
    let invalid_entry = || invalid("route", "price_overrides", "invalid_price_entry");
    match value {
        Value::Null => Ok(None),
        Value::Array(items) => {
            let mut rows = Vec::with_capacity(items.len());
            for item in items {
                let Some(object) = item.as_object() else {
                    return Err(invalid_entry());
                };
                let allowed = [
                    "model",
                    "engine_kind",
                    "input_usd_per_mtok",
                    "cached_input_usd_per_mtok",
                    "output_usd_per_mtok",
                    "context_tokens",
                    "currency",
                    "billing_route",
                ];
                if object.keys().any(|key| !allowed.contains(&key.as_str())) {
                    return Err(invalid_entry());
                }
                let Some(model) = object
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                else {
                    return Err(invalid_entry());
                };
                let engine_kind = match object.get("engine_kind") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(text)) => {
                        let text = text.trim();
                        if text == "*" {
                            None
                        } else {
                            match EngineKind::parse(text) {
                                Some(kind) => Some(kind),
                                None => return Err(invalid_entry()),
                            }
                        }
                    }
                    Some(_) => return Err(invalid_entry()),
                };
                let rate = |key: &str| -> Result<f64, Response> {
                    object
                        .get(key)
                        .and_then(Value::as_f64)
                        .filter(|value| value.is_finite() && *value >= 0.0)
                        .ok_or_else(invalid_entry)
                };
                let input_usd_per_mtok = rate("input_usd_per_mtok")?;
                let cached_input_usd_per_mtok = rate("cached_input_usd_per_mtok")?;
                let output_usd_per_mtok = rate("output_usd_per_mtok")?;
                let context_tokens = match object.get("context_tokens") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(number)) => {
                        let Some(value) = number
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0)
                        else {
                            return Err(invalid_entry());
                        };
                        Some(value)
                    }
                    Some(_) => return Err(invalid_entry()),
                };
                let currency = match object.get("currency") {
                    None | Some(Value::Null) => "USD".to_string(),
                    Some(Value::String(text)) => {
                        let text = text.trim();
                        if text.is_empty() {
                            return Err(invalid_entry());
                        }
                        text.to_string()
                    }
                    Some(_) => return Err(invalid_entry()),
                };
                let billing_route = match object.get("billing_route") {
                    None | Some(Value::Null) => "usage".to_string(),
                    Some(Value::String(text)) => {
                        let text = text.trim();
                        if !matches!(text, "usage" | "subscription_discounted") {
                            return Err(invalid_entry());
                        }
                        text.to_string()
                    }
                    Some(_) => return Err(invalid_entry()),
                };
                rows.push(crate::config::RoutePriceConfig {
                    model: model.to_string(),
                    engine_kind,
                    input_usd_per_mtok,
                    cached_input_usd_per_mtok,
                    output_usd_per_mtok,
                    context_tokens,
                    currency,
                    billing_route,
                });
            }
            Ok(Some(rows))
        }
        _ => Err(invalid_entry()),
    }
}

fn route_jev_setting(
    root: &Path,
    map: &serde_json::Map<String, Value>,
    existing: &crate::config::JevConfig,
) -> Result<crate::config::JevSettings, Response> {
    let invalid_entry = || invalid("route", "jev", "invalid_jev_entry");
    let allowed = [
        "base_url",
        "endpoint",
        "model",
        "key_file",
        "min_probability",
        "timeout_ms",
        "max_instruction_chars",
    ];
    if map.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid_entry());
    }
    let mut base_url = existing.base_url.clone();
    let base_value = map.get("base_url").or_else(|| map.get("endpoint"));
    if let Some(value) = base_value {
        base_url = match value {
            Value::Null => monkey_app::DEFAULT_JEV_BASE_URL.to_string(),
            Value::String(text) => {
                let parsed = Url::parse(text.trim()).map_err(|_| invalid_entry())?;
                if !matches!(parsed.scheme(), "http" | "https")
                    || parsed.host_str().is_none()
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(invalid_entry());
                }
                parsed.as_str().trim_end_matches('/').to_string()
            }
            _ => return Err(invalid_entry()),
        };
    }
    let model = match map.get("model") {
        None => existing.model.clone(),
        Some(Value::Null) => monkey_app::DEFAULT_JEV_MODEL.to_string(),
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() || text.chars().any(char::is_whitespace) {
                return Err(invalid_entry());
            }
            text.to_string()
        }
        Some(_) => return Err(invalid_entry()),
    };
    let key_file = match map.get("key_file") {
        None => existing.key_file.to_string_lossy().to_string(),
        Some(Value::Null) => root.join("jev.key").to_string_lossy().to_string(),
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() {
                return Err(invalid_entry());
            }
            text.to_string()
        }
        Some(_) => return Err(invalid_entry()),
    };
    let min_probability = match map.get("min_probability") {
        None => existing.min_probability,
        Some(Value::Null) => monkey_app::DEFAULT_JEV_MIN_PROBABILITY,
        Some(value) => match route_setting_number(value) {
            Ok(Some(value)) if (0.0..=1.0).contains(&value) => value,
            _ => return Err(invalid_entry()),
        },
    };
    let timeout_ms = match map.get("timeout_ms") {
        None => existing.timeout_ms,
        Some(Value::Null) => monkey_app::DEFAULT_JEV_TIMEOUT_MS,
        Some(value) => match value.as_u64() {
            Some(value) if (1..=30_000).contains(&value) => value,
            _ => return Err(invalid_entry()),
        },
    };
    let max_instruction_chars = match map.get("max_instruction_chars") {
        None => existing.max_instruction_chars,
        Some(Value::Null) => monkey_app::DEFAULT_JEV_MAX_INSTRUCTION_CHARS,
        Some(value) => match value.as_u64() {
            Some(value) if (1..=monkey_app::DEFAULT_JEV_MAX_INSTRUCTION_CHARS as u64).contains(&value) => {
                value as usize
            }
            _ => return Err(invalid_entry()),
        },
    };
    Ok(crate::config::JevSettings {
        base_url,
        model,
        key_file,
        min_probability,
        timeout_ms,
        max_instruction_chars,
    })
}

/// Saves routing settings with the #88 rules: absent keeps, null clears to the
/// default, a value sets. Every invalid field is a typed 400 naming the field
/// and the reason; a turn or dispatch in flight is a 409 active_turn. Returns
/// the updated config view, route section included.
pub fn save_route_settings(api: &Api, body: &str) -> Response {
    let value: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => return invalid("route", "body", "invalid_fields"),
    };
    let Some(object) = value.as_object() else {
        return invalid("route", "body", "invalid_fields");
    };
    let allowed = [
        "enabled",
        "mode",
        "backend",
        "reserve_pct",
        "spend_down_hours",
        "allow_overage",
        "models",
        "ability_floor",
        "price_overrides",
        "jev",
    ];
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return invalid("route", "body", "invalid_fields");
    }
    let enabled = match object.get("enabled") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Bool(value)) => Some(Some(*value)),
        Some(_) => return invalid("route", "enabled", "invalid_fields"),
    };
    let mode = match object.get("mode") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(value)) => {
            let value = value.trim();
            if !matches!(value, "subscription" | "priced") {
                return invalid("route", "mode", "unknown_mode");
            }
            Some(Some(value.to_string()))
        }
        Some(_) => return invalid("route", "mode", "unknown_mode"),
    };
    let backend = match object.get("backend") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(value)) => {
            let value = value.trim();
            if !matches!(value, "rules" | "jev") {
                return invalid("route", "backend", "unknown_backend");
            }
            Some(Some(value.to_string()))
        }
        Some(_) => return invalid("route", "backend", "unknown_backend"),
    };
    let reserve_pct = match object.get("reserve_pct") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => match route_setting_number(value) {
            Ok(Some(value)) if (0.0..=100.0).contains(&value) => Some(Some(value as f32)),
            Ok(Some(_)) | Err(()) => return invalid("route", "reserve_pct", "invalid_reserve_pct"),
            Ok(None) => Some(None),
        },
    };
    let spend_down_hours = match object.get("spend_down_hours") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => match route_setting_number(value) {
            Ok(Some(value)) if (0.0..=8760.0).contains(&value) => Some(Some(value as f32)),
            Ok(Some(_)) | Err(()) => {
                return invalid("route", "spend_down_hours", "invalid_spend_down_hours");
            }
            Ok(None) => Some(None),
        },
    };
    let allow_overage = match object.get("allow_overage") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Bool(value)) => Some(Some(*value)),
        Some(_) => return invalid("route", "allow_overage", "invalid_fields"),
    };
    let models = match object.get("models") {
        None => None,
        Some(value) => match route_models(value) {
            Ok(Some(models)) => Some(Some(models)),
            Ok(None) => Some(None),
            Err(response) => return response,
        },
    };
    let ability_floor = match object.get("ability_floor") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => match route_setting_number(value) {
            Ok(Some(value)) if (0.0..=1.0).contains(&value) => Some(Some(value)),
            Ok(Some(_)) | Err(()) => {
                return invalid("route", "ability_floor", "invalid_ability_floor");
            }
            Ok(None) => Some(None),
        },
    };
    let price_overrides = match object.get("price_overrides") {
        None => None,
        Some(value) => match route_price_overrides(value) {
            Ok(Some(rows)) => Some(Some(rows)),
            Ok(None) => Some(None),
            Err(response) => return response,
        },
    };
    let root = api.store.root();
    let existing = match crate::config::RouteConfig::load(root) {
        Ok(config) => config,
        Err(error) => return Response::error(500, error.to_string()),
    };
    let jev = match object.get("jev") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Object(map)) => match route_jev_setting(root, map, &existing.jev) {
            Ok(settings) => Some(Some(settings)),
            Err(response) => return response,
        },
        Some(_) => return invalid("route", "jev", "invalid_jev_entry"),
    };
    let effective_mode = match &mode {
        Some(Some(value)) => value.as_str(),
        Some(None) => "subscription",
        None => existing.mode.as_str(),
    };
    let effective_models = match &models {
        Some(Some(value)) => value.len(),
        Some(None) => 0,
        None => existing.models.len(),
    };
    if effective_mode == "priced" && effective_models == 0 {
        return invalid("route", "models", "priced_without_models");
    }

    let Some(binding) = &api.binding else {
        return Response::error(503, "configuration unavailable");
    };
    let Ok(_guard) = binding.activity.try_write() else {
        return Response::json(409, &json!({"reason":"active_turn"}));
    };
    if api.live.running() != 0 || api.dispatches.running() != 0 {
        return Response::json(409, &json!({"reason":"active_turn"}));
    }
    let settings = crate::config::RouteSettings {
        enabled,
        mode,
        backend,
        reserve_pct,
        spend_down_hours,
        allow_overage,
        models,
        ability_floor,
        price_overrides,
        jev,
    };
    if let Err(error) = crate::config::save_route_settings(root, settings) {
        return Response::error(500, error.to_string());
    }
    config_response(api)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutePreviewInput {
    #[serde(default)]
    work: Option<String>,
    #[serde(default)]
    instruction: Option<String>,
    #[serde(default)]
    context_tokens: Option<u32>,
    #[serde(default)]
    engine_kind: Option<String>,
    #[serde(default)]
    needs: Option<Vec<String>>,
}

/// Explains the rules decision for one typed preview request. Read-only: it
/// never starts an engine or a turn; rules mode reads the quota provider and a
/// quota failure is reported as a typed error alongside the degraded decision.
pub fn route_preview(api: &Api, body: &str) -> Response {
    let input: RoutePreviewInput = match serde_json::from_str(body) {
        Ok(input) => input,
        Err(_) => return invalid("route", "body", "invalid_fields"),
    };
    let work = match input.work.as_deref().map(str::trim) {
        None | Some("") | Some("dispatch") => monkey_app::WorkClass::Dispatch,
        Some("conversation_turn") => monkey_app::WorkClass::ConversationTurn,
        Some(_) => return invalid("route", "work", "unknown_work"),
    };
    let engine_kind = match input.engine_kind.as_deref().map(str::trim) {
        None | Some("") => api.dispatches.configured_engine_kind(),
        Some(value) => match EngineKind::parse(value) {
            Some(kind) => kind,
            None => return invalid("route", "engine_kind", "unknown_engine_kind"),
        },
    };
    let mut needs = monkey_app::WorkNeeds::default();
    for need in input.needs.unwrap_or_default() {
        match need.trim() {
            "host_tools" => needs.host_tools = true,
            "subagents" => needs.subagents = true,
            "worktree_fan_out" => needs.worktree_fan_out = true,
            _ => return invalid("route", "needs", "unknown_need"),
        }
    }
    let instruction = input.instruction.unwrap_or_default();
    let preview = api.dispatches.route_preview(
        work,
        &instruction,
        input.context_tokens,
        engine_kind,
        needs,
    );
    let target = if preview.decision.model.is_some() {
        "model"
    } else {
        "engine_default"
    };
    let candidates: Vec<Value> = preview
        .candidates
        .iter()
        .map(|candidate| {
            json!({
                "engine_kind": candidate.engine_kind.as_str(),
                "model": candidate.model,
                "strength": candidate.strength,
                "burn": candidate.burn,
                "subscription_eligible": candidate.subscription_eligible,
                "context_tokens": candidate.context_tokens,
                "ability": candidate.ability,
                "ability_source": candidate.ability_source,
                "wall_time_sec": candidate.wall_time_sec,
                "expected_cost_usd": candidate.expected_cost_usd,
                "input_usd_per_mtok": candidate.input_usd_per_mtok,
                "cached_input_usd_per_mtok": candidate.cached_input_usd_per_mtok,
                "output_usd_per_mtok": candidate.output_usd_per_mtok,
                "price_source": candidate.price_source,
                "eligible": candidate.eligible,
                "chosen": candidate.chosen,
                "notes": candidate.notes,
            })
        })
        .collect();
    let kind_candidates: Vec<Value> = preview
        .engines
        .iter()
        .map(|engine| {
            let capabilities = monkey_app::EngineCapabilities::for_kind(engine.kind);
            json!({
                "kind": engine.kind.as_str(),
                "label": engine.kind.label(),
                "status": engine.status.as_str(),
                "configured_default": engine.configured_default,
                "models": engine.models,
                "eligible": engine.eligible,
                "notes": engine.notes,
                "capabilities": {
                    "persistent_session": capabilities.persistent_session,
                    "resume_by_id": capabilities.resume_by_id,
                    "mid_turn_steering": capabilities.mid_turn_steering,
                    "thinking_stream": capabilities.thinking_stream,
                    "tool_events": capabilities.tool_events,
                    "ask_person": capabilities.ask_person,
                    "subagents": capabilities.subagents,
                    "worktree_fan_out": capabilities.worktree_fan_out,
                    "host_tools": capabilities.host_tools,
                },
            })
        })
        .collect();
    let (abilities_version, prices_version) = monkey_app::snapshot_versions();
    let rules = json!({
        "engine": preview.rules.engine.map(EngineKind::as_str),
        "model": preview.rules.model,
        "reason": preview.rules.reason,
        "backend": preview.rules.backend.as_str(),
        "degraded": preview.rules.degraded,
        "confidence": preview.rules.confidence,
    });
    let jev = preview.jev.as_ref().map(|trace| json!({
        "called": trace.called,
        "status": trace.status.as_str(),
        "model": trace.model,
        "answered_model": trace.answered_model,
        "choice": trace.choice,
        "engine": trace.engine.map(EngineKind::as_str),
        "chosen_model": trace.chosen_model,
        "reported_confidence": trace.confidence,
        "top_probability": trace.top_probability,
        "margin": trace.margin,
        "fits_noul": trace.fits_noul,
        "probabilities": trace.probabilities,
        "input_tokens": trace.input_tokens,
        "output_tokens": trace.output_tokens,
        "degraded": trace.degraded,
        "notes": trace.notes,
    }));
    Response::ok(&json!({
        "enabled": preview.enabled,
        "work": preview.work.as_str(),
        "engine_kind": preview.engine_kind.as_str(),
        "engine": preview.decision.engine.map(EngineKind::as_str),
        "target": target,
        "model": preview.decision.model,
        "reason": preview.decision.reason,
        "backend": preview.decision.backend.as_str(),
        "degraded": preview.decision.degraded,
        "confidence": preview.decision.confidence,
        "rules": rules,
        "jev": jev,
        "abilities_version": abilities_version,
        "prices_version": prices_version,
        "needs": {
            "host_tools": needs.host_tools,
            "subagents": needs.subagents,
            "worktree_fan_out": needs.worktree_fan_out,
        },
        "candidates": candidates,
        "kind_candidates": kind_candidates,
        "budget": preview.budget.as_ref().map(budget_json),
        "budget_error": preview.budget_error.as_ref().map(|error| json!({
            "code": error.code(),
            "reason": error.to_string(),
        })),
    }))
}

pub fn skip_image(api: &Api) -> Response {
    let Some(binding) = &api.binding else {
        return Response::error(503, "configuration unavailable");
    };
    let Ok(_guard) = binding.activity.try_write() else {
        return Response::json(409, &json!({"reason":"active_turn"}));
    };
    let root = api.store.root();
    let mut config = match load(root) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let image_key_file = str_at(&config, "image", "key_file")
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    let Some(table) = config.as_table_mut() else {
        return Response::error(500, "invalid config.toml");
    };
    let mut image = table
        .get("image")
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    if image
        .get("model")
        .and_then(toml::Value::as_str)
        .is_some_and(|v| !v.is_empty())
        && image
            .get("base_url")
            .and_then(toml::Value::as_str)
            .is_some_and(|v| !v.is_empty())
        && key(&path_for(root, image_key_file.as_deref(), "image.key")).is_ok()
    {
        return config_response(api);
    }
    image.insert("skipped".into(), true.into());
    table.insert("image".into(), toml::Value::Table(image));
    if let Err(e) = save(root, &config) {
        return e;
    }
    config_response(api)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectInput {
    folder: String,
}

pub fn project(api: &Api, body: &str) -> Response {
    let input: ProjectInput = match serde_json::from_str(body) {
        Ok(input) => input,
        Err(_) => return invalid("project", "body", "invalid_fields"),
    };
    let path = Path::new(&input.folder);
    if !path.is_absolute() {
        return invalid("project", "folder", "absolute_path_required");
    }
    let path = match path.canonicalize() {
        Ok(path) if path.is_dir() => path,
        _ => return invalid("project", "folder", "not_directory"),
    };
    let root = match api.store.root().canonicalize() {
        Ok(root) => root,
        Err(_) => return Response::error(500, "cannot read state root"),
    };
    if path.starts_with(&root) || root.starts_with(&path) {
        return invalid("project", "folder", "overlaps_state");
    }
    if tempfile::Builder::new()
        .prefix(".monkey-check-")
        .tempfile_in(&path)
        .is_err()
    {
        return invalid("project", "folder", "not_writable");
    }
    let bots = match api.store.bots() {
        Ok(bots) => bots,
        Err(_) => return Response::error(500, "cannot read bots"),
    };
    for bot in bots {
        if path
            .join(".omp")
            .join("agents")
            .join(format!("{}.md", bot.id().as_str()))
            .exists()
        {
            return invalid("project", "folder", "agent_shadow");
        }
    }
    let projects = match api.store.projects() {
        Ok(projects) => projects,
        Err(_) => return Response::error(500, "cannot read projects"),
    };
    for project in projects {
        for known in project.roots() {
            let known = fs::canonicalize(known).unwrap_or_else(|_| PathBuf::from(known));
            if known == path {
                return Response::ok(
                    &json!({"project":project.id().as_str(),"default_bot":project.default_bot().as_str()}),
                );
            }
            if path.starts_with(&known) || known.starts_with(&path) {
                return Response::json(
                    409,
                    &json!({"section":"project","field":"folder","reason":"overlap","project":project.id().as_str()}),
                );
            }
        }
    }
    let project = match monkey_app::use_cases::create_project(
        api.store.as_ref(),
        api.clock.as_ref(),
        &path.to_string_lossy(),
    ) {
        Ok(project) => project,
        Err(_) => return Response::error(400, "cannot create project"),
    };
    if let Some(omp) = api.binding.as_ref().and_then(|binding| binding.omp()) {
        crate::bots::project(api.store.as_ref(), &omp);
    }
    Response::json(
        201,
        &json!({"project":project.id().as_str(),"default_bot":project.default_bot().as_str()}),
    )
}

pub fn probe(api: &Api, body: &str, section: &str) -> Response {
    let response = probe_request(body, section);
    let result: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    if result["state"] == "ok"
        && let Ok(input) = endpoint(body, section)
        && let Some(binding) = &api.binding
        && let Ok(_guard) = binding.activity.try_write()
        && let Ok(mut config) = load(api.store.root())
    {
        let expected_model = if section == "engine" {
            format!("monkey/{}", input.model)
        } else {
            input.model
        };
        let matches = str_at(&config, section, "base_url") == Some(input.base_url.as_str())
            && str_at(&config, section, "model") == Some(expected_model.as_str())
            && str_at(&config, section, "key_file") == Some(input.key_file.as_str());
        if matches && let Some(table) = config.get_mut(section).and_then(toml::Value::as_table_mut)
        {
            table.insert("probed".into(), true.into());
            let _ = save(api.store.root(), &config);
        }
    }
    response
}

fn probe_request(body: &str, section: &str) -> Response {
    let input = match endpoint(body, section) {
        Ok(input) => input,
        Err(e) => return e,
    };
    let credential = match key(Path::new(&input.key_file)) {
        Ok(key) => key,
        Err(reason) => return invalid(section, "key_file", reason),
    };
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .try_proxy_from_env(false)
        .timeout(Duration::from_secs(8))
        .build();
    let start = Instant::now();
    let models = agent
        .get(&format!("{}/models", input.base_url))
        .set("Authorization", &format!("Bearer {credential}"))
        .call();
    let result = if section == "engine"
        && matches!(models, Ok(_) | Err(ureq::Error::Status(404 | 405, _)))
    {
        agent.post(&format!("{}/chat/completions", input.base_url))
            .set("Authorization", &format!("Bearer {credential}"))
            .set("Content-Type", "application/json")
            .send_string(&json!({"model":input.model,"messages":[{"role":"user","content":"Hi"}],"max_tokens":1}).to_string())
    } else {
        models
    };
    let (state, status) = match result {
        Ok(response) => ("ok", Some(response.status())),
        Err(ureq::Error::Status(status, response)) => {
            let mut body = Vec::new();
            let _ = response.into_reader().take(65536).read_to_end(&mut body);
            let missing = serde_json::from_slice::<Value>(&body)
                .ok()
                .is_some_and(|value| {
                    value.pointer("/error/code").and_then(Value::as_str) == Some("model_not_found")
                });
            (
                match status {
                    401 | 403 => "refused_key",
                    404 => "model_missing",
                    429 => "rate_limited",
                    _ if missing => "model_missing",
                    _ => "probe_failed",
                },
                Some(status),
            )
        }
        Err(ureq::Error::Transport(error)) => {
            let detail = error.to_string().to_ascii_lowercase();
            if detail.contains("certificate") || detail.contains("tls") {
                ("tls", None)
            } else {
                ("unreachable", None)
            }
        }
    };
    Response::ok(&json!({"state":state,"status":status,"latency_ms":start.elapsed().as_millis()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn probe_uses_only_local_endpoint_and_never_echoes_the_credential() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        fs::write(&path, "credential-for-local-test").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap();
                    if n == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8(bytes).unwrap());
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .unwrap();
            }
            requests
        });
        let input = json!({"base_url":format!("http://{addr}/v1"),"model":"test","key_file":path});
        let response = probe_request(&input.to_string(), "engine");
        let result: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(result["state"], "ok");
        assert!(!response.text_of().contains("credential-for-local-test"));
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /v1/models "));
        assert!(requests[1].starts_with("POST /v1/chat/completions "));
        assert!(requests[1].contains("\"max_tokens\":1"));
        assert!(
            requests
                .iter()
                .all(|request| request.contains("credential-for-local-test"))
        );
    }
}
