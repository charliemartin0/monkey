//! The window's typed reading of the daemon's engine choice.
//!
//! The daemon owns probing, selection and the binding. The window parses what `GET /config`
//! says about each engine and gates the controls it can honestly offer on the declared
//! capabilities. A missing or null capabilities object is a legacy reply (no `[engine]`
//! kind), so those installs keep the window's existing behaviour.

use serde_json::Value;

/// The typed availability state the daemon reports for an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineStatus {
    Ok,
    MissingBinary,
    LoggedOut,
    NotSupported,
    Incompatible,
    Timeout,
    Error,
    Unchecked,
    Unconfigured,
    Unknown,
}

impl EngineStatus {
    pub fn from_wire(value: &str) -> Self {
        match value.trim() {
            "ok" => Self::Ok,
            "missing_binary" => Self::MissingBinary,
            "logged_out" => Self::LoggedOut,
            "not_supported" => Self::NotSupported,
            "incompatible" => Self::Incompatible,
            "timeout" => Self::Timeout,
            "error" => Self::Error,
            "unchecked" => Self::Unchecked,
            "unconfigured" => Self::Unconfigured,
            _ => Self::Unknown,
        }
    }

    pub fn is_ok(self) -> bool {
        self == Self::Ok
    }

    /// The quiet status word the picker uses; detail and hints carry the rest.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "Ready",
            Self::MissingBinary => "Not installed",
            Self::LoggedOut => "Signed out",
            Self::NotSupported => "Not supported yet",
            Self::Incompatible => "Incompatible version",
            Self::Timeout => "Check timed out",
            Self::Error => "Check failed",
            Self::Unchecked => "Not checked",
            Self::Unconfigured => "Not configured",
            Self::Unknown => "Unknown state",
        }
    }
}

/// What the selected engine can honestly do, as `GET /config` declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineCapabilities {
    pub persistent_session: bool,
    pub resume_by_id: bool,
    pub mid_turn_steering: bool,
    pub thinking_stream: bool,
    pub tool_events: bool,
    pub ask_person: bool,
    pub subagents: bool,
    pub worktree_fan_out: bool,
    pub host_tools: bool,
}

impl EngineCapabilities {
    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let flag = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        Some(Self {
            persistent_session: flag("persistent_session"),
            resume_by_id: flag("resume_by_id"),
            mid_turn_steering: flag("mid_turn_steering"),
            thinking_stream: flag("thinking_stream"),
            tool_events: flag("tool_events"),
            ask_person: flag("ask_person"),
            subagents: flag("subagents"),
            worktree_fan_out: flag("worktree_fan_out"),
            host_tools: flag("host_tools"),
        })
    }
}

/// The key file's safe status as `engine.engines[].settings` reports it: whether the file is
/// present and whether its mode is exactly 0600. Never bytes, never a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineKeyState {
    pub present: bool,
    pub mode_ok: bool,
}

/// One engine kind's settings as `engine.engines[].settings` carries them. Only the fields
/// the kind takes are kept: omp owns the model, overlay, agent directory and key state; a
/// CLI takes the overlay only. A stray field for a kind that does not take it is dropped so
/// it can never become a ghost input or a ghost payload field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineSettings {
    pub kind: String,
    pub label: String,
    pub bin: Option<String>,
    pub model: Option<String>,
    pub overlay: Option<String>,
    pub agent_dir: Option<String>,
    pub key: Option<EngineKeyState>,
}

impl EngineSettings {
    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let kind = object.get("kind")?.as_str()?.trim();
        if kind.is_empty() {
            return None;
        }
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let omp = kind == "omp";
        let key = omp
            .then(|| {
                Some(EngineKeyState {
                    present: object.get("key_present")?.as_bool()?,
                    mode_ok: object.get("key_mode_ok")?.as_bool()?,
                })
            })
            .flatten();
        Some(Self {
            kind: kind.to_string(),
            label: text("label").unwrap_or_else(|| kind.to_string()),
            bin: text("bin"),
            model: if omp { text("model") } else { None },
            overlay: text("overlay"),
            agent_dir: if omp { text("agent_dir") } else { None },
            key,
        })
    }

    pub fn takes_model(&self) -> bool {
        self.kind == "omp"
    }

    pub fn takes_overlay(&self) -> bool {
        true
    }

    pub fn takes_agent_dir(&self) -> bool {
        self.kind == "omp"
    }

    /// The plain key state omp's settings page shows. A missing file has no mode problem to
    /// report; a present file says whether its mode is already 0600 or needs fixing.
    pub fn key_status(&self) -> Option<&'static str> {
        let key = self.key?;
        Some(match (key.present, key.mode_ok) {
            (false, _) => "missing",
            (true, true) => "present · mode ok",
            (true, false) => "present · needs 0600",
        })
    }
}

/// One settings save for `POST /config/engine/settings`. Each field is what the request says:
/// `None` omits the field (the daemon keeps its stored value), `Some(None)` sends `null`
/// (the daemon clears it back to its default), `Some(Some(value))` sets it. A kind's payload
/// only ever names the fields that kind takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSave {
    pub kind: String,
    pub model: Option<Option<String>>,
    pub overlay: Option<Option<String>>,
    pub agent_dir: Option<Option<String>>,
}

impl SettingsSave {
    pub fn from_edits(settings: &EngineSettings, model: &str, overlay: &str, agent_dir: &str) -> Self {
        fn change(stored: Option<&str>, edited: &str) -> Option<Option<String>> {
            let edited = edited.trim();
            let stored = stored.map(str::trim).filter(|stored| !stored.is_empty());
            match stored {
                Some(stored) if stored == edited => None,
                Some(_) if edited.is_empty() => Some(None),
                _ if edited.is_empty() => None,
                _ => Some(Some(edited.to_string())),
            }
        }
        Self {
            kind: settings.kind.clone(),
            model: if settings.takes_model() {
                change(settings.model.as_deref(), model)
            } else {
                None
            },
            overlay: if settings.takes_overlay() {
                change(settings.overlay.as_deref(), overlay)
            } else {
                None
            },
            agent_dir: if settings.takes_agent_dir() {
                change(settings.agent_dir.as_deref(), agent_dir)
            } else {
                None
            },
        }
    }

    pub fn body(&self) -> Value {
        let mut body = serde_json::Map::new();
        body.insert("kind".into(), Value::String(self.kind.clone()));
        for (name, field) in [
            ("model", &self.model),
            ("overlay", &self.overlay),
            ("agent_dir", &self.agent_dir),
        ] {
            if let Some(value) = field {
                body.insert(
                    name.into(),
                    match value {
                        Some(text) => Value::String(text.clone()),
                        None => Value::Null,
                    },
                );
            }
        }
        Value::Object(body)
    }
}

/// One engine option as `engine.engines` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineOption {
    pub kind: String,
    pub label: String,
    pub bin: Option<String>,
    pub status: EngineStatus,
    pub detail: Option<String>,
    pub version: Option<String>,
    pub install_hint: Option<String>,
    pub sign_in_hint: Option<String>,
    pub model_required: bool,
    pub capabilities: Option<EngineCapabilities>,
    pub settings: Option<EngineSettings>,
}

impl EngineOption {
    fn from_json(value: &Value) -> Option<Self> {
        let kind = value["kind"].as_str()?.trim();
        if kind.is_empty() {
            return None;
        }
        let text = |key: &str| {
            value[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let label = text("label").unwrap_or_else(|| kind.to_string());
        let status = value["status"]
            .as_str()
            .map(EngineStatus::from_wire)
            .unwrap_or(EngineStatus::Unchecked);
        Some(Self {
            kind: kind.to_string(),
            label,
            bin: text("bin"),
            status,
            detail: text("detail"),
            version: text("version"),
            install_hint: text("install_hint"),
            sign_in_hint: text("sign_in_hint"),
            model_required: value["model_required"].as_bool().unwrap_or(false),
            capabilities: EngineCapabilities::from_json(&value["capabilities"]),
            settings: EngineSettings::from_json(&value["settings"]),
        })
    }

    /// The guidance lines a row shows under its label, with the field each one came from:
    /// the daemon's detail plus the hints that fit the typed state. Nothing is invented for
    /// states the daemon did not describe.
    pub fn guidance(&self) -> Vec<(&'static str, String)> {
        let mut lines = Vec::new();
        if let Some(detail) = &self.detail {
            lines.push(("detail", detail.clone()));
        }
        match self.status {
            EngineStatus::MissingBinary | EngineStatus::NotSupported => {
                if let Some(hint) = &self.install_hint {
                    lines.push(("install-hint", hint.clone()));
                }
                if let Some(hint) = &self.sign_in_hint {
                    lines.push(("sign-in-hint", hint.clone()));
                }
            }
            EngineStatus::LoggedOut => {
                if let Some(hint) = &self.sign_in_hint {
                    lines.push(("sign-in-hint", hint.clone()));
                }
            }
            EngineStatus::Incompatible => {
                if let Some(hint) = &self.install_hint {
                    lines.push(("install-hint", hint.clone()));
                }
            }
            _ => {}
        }
        if let Some(version) = &self.version {
            lines.push(("version", version.clone()));
        }
        lines
    }
}

/// The engine part of `GET /config`, typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    pub kind: Option<String>,
    pub label: Option<String>,
    pub status: EngineStatus,
    pub detail: Option<String>,
    pub version: Option<String>,
    pub capabilities: Option<EngineCapabilities>,
    pub engines: Vec<EngineOption>,
    pub model: Option<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            kind: None,
            label: None,
            status: EngineStatus::Unconfigured,
            detail: None,
            version: None,
            capabilities: None,
            engines: Vec::new(),
            model: None,
        }
    }
}

impl EngineConfig {
    pub fn from_config(engine: &Value) -> Self {
        if !engine.is_object() {
            return Self::default();
        }
        let text = |key: &str| {
            engine[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let engines = engine["engines"]
            .as_array()
            .map(|entries| entries.iter().filter_map(EngineOption::from_json).collect())
            .unwrap_or_default();
        Self {
            kind: text("kind"),
            label: text("label"),
            status: engine["status"]
                .as_str()
                .map(EngineStatus::from_wire)
                .unwrap_or(EngineStatus::Unconfigured),
            detail: text("detail"),
            version: text("version"),
            capabilities: EngineCapabilities::from_json(&engine["capabilities"]),
            engines,
            model: text("model"),
        }
    }

    pub fn selected(&self) -> Option<&EngineOption> {
        let kind = self.kind.as_deref()?;
        self.engines.iter().find(|entry| entry.kind == kind)
    }

    /// The selected engine's editable settings, when the daemon sends them. A legacy reply
    /// without a settings object simply has no settings page.
    pub fn selected_settings(&self) -> Option<&EngineSettings> {
        self.selected()?.settings.as_ref()
    }

    /// The selected engine's declared capabilities; absent on legacy model-endpoint installs.
    pub fn capabilities(&self) -> Option<EngineCapabilities> {
        self.capabilities
            .or_else(|| self.selected().and_then(|entry| entry.capabilities))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capabilities() -> Value {
        json!({
            "persistent_session": true,
            "resume_by_id": true,
            "mid_turn_steering": true,
            "thinking_stream": true,
            "tool_events": true,
            "ask_person": false,
            "subagents": false,
            "worktree_fan_out": false,
            "host_tools": false
        })
    }

    #[test]
    fn statuses_are_typed_and_unknown_wire_words_stay_unready() {
        for (wire, expected) in [
            ("ok", EngineStatus::Ok),
            ("missing_binary", EngineStatus::MissingBinary),
            ("logged_out", EngineStatus::LoggedOut),
            ("not_supported", EngineStatus::NotSupported),
            ("incompatible", EngineStatus::Incompatible),
            ("timeout", EngineStatus::Timeout),
            ("error", EngineStatus::Error),
            ("unchecked", EngineStatus::Unchecked),
            ("unconfigured", EngineStatus::Unconfigured),
            ("future_state", EngineStatus::Unknown),
        ] {
            assert_eq!(EngineStatus::from_wire(wire), expected);
        }
        assert!(!EngineStatus::Unknown.is_ok());
        assert!(!EngineStatus::LoggedOut.is_ok());
        assert!(EngineStatus::Ok.is_ok());
    }

    #[test]
    fn options_carry_typed_state_capabilities_and_guidance() {
        let config = EngineConfig::from_config(&json!({
            "kind": "claude-code",
            "label": "Claude Code",
            "status": "missing_binary",
            "detail": "claude was not found on PATH",
            "version": null,
            "capabilities": capabilities(),
            "engines": [
                {
                    "kind": "omp",
                    "label": "omp",
                    "bin": "/opt/omp",
                    "status": "ok",
                    "detail": null,
                    "version": "omp/19.6.1",
                    "install_hint": "Install omp 19.6.1",
                    "sign_in_hint": "Configure a model key",
                    "model_required": true,
                    "capabilities": {
                        "persistent_session": true, "resume_by_id": true,
                        "mid_turn_steering": true, "thinking_stream": true,
                        "tool_events": true, "ask_person": true,
                        "subagents": true, "worktree_fan_out": true, "host_tools": true
                    }
                },
                {
                    "kind": "claude-code",
                    "label": "Claude Code",
                    "bin": "/usr/bin/claude",
                    "status": "missing_binary",
                    "detail": "claude was not found on PATH",
                    "version": null,
                    "install_hint": "Install Claude Code so `claude` is on PATH",
                    "sign_in_hint": "Run `claude auth login`",
                    "model_required": false,
                    "capabilities": capabilities()
                }
            ],
            "model": null
        }));
        assert_eq!(config.kind.as_deref(), Some("claude-code"));
        assert_eq!(config.status, EngineStatus::MissingBinary);
        assert_eq!(config.engines.len(), 2);
        assert_eq!(config.selected().unwrap().label, "Claude Code");
        assert_eq!(config.engines[0].status, EngineStatus::Ok);
        assert!(config.engines[0].model_required);
        let caps = config.capabilities().unwrap();
        assert!(caps.mid_turn_steering);
        assert!(!caps.ask_person);
        assert!(!caps.host_tools);
        assert_eq!(
            config.selected().unwrap().guidance(),
            vec![
                ("detail", "claude was not found on PATH".to_string()),
                ("install-hint", "Install Claude Code so `claude` is on PATH".to_string()),
                ("sign-in-hint", "Run `claude auth login`".to_string()),
            ]
        );
        assert_eq!(
            config.engines[0].guidance(),
            vec![("version", "omp/19.6.1".to_string())]
        );
    }

    #[test]
    fn not_supported_engine_keeps_both_install_and_sign_in_hints() {
        let config = EngineConfig::from_config(&json!({
            "engines": [{
                "kind": "codex",
                "label": "Codex CLI",
                "status": "not_supported",
                "detail": "Monkey's Codex CLI adapter has not shipped yet.",
                "install_hint": "Install the Codex CLI so `codex` is on PATH",
                "sign_in_hint": "Run `codex login`",
                "model_required": false,
                "capabilities": capabilities()
            }]
        }));
        assert_eq!(
            config.engines[0].guidance(),
            vec![
                (
                    "detail",
                    "Monkey's Codex CLI adapter has not shipped yet.".to_string()
                ),
                (
                    "install-hint",
                    "Install the Codex CLI so `codex` is on PATH".to_string()
                ),
                ("sign-in-hint", "Run `codex login`".to_string()),
            ]
        );
    }

    fn omp_settings() -> Value {
        json!({
            "kind": "omp",
            "label": "omp",
            "bin": "/home/you/.bun/bin/omp",
            "model": "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
            "overlay": "/home/you/.local/share/monkey/engine/extra-overlay.yml",
            "agent_dir": "/home/you/.local/share/monkey/engine/managed/provider-x1y2",
            "key_present": true,
            "key_mode_ok": true
        })
    }

    fn cli_settings(kind: &str) -> Value {
        json!({
            "kind": kind,
            "label": "Claude Code",
            "bin": "/home/you/.local/bin/claude",
            "model": null,
            "overlay": "/home/you/.local/share/monkey/engine/overlay.yml"
        })
    }

    #[test]
    fn settings_parse_per_kind_and_drop_fields_a_kind_does_not_take() {
        let omp = EngineSettings::from_json(&omp_settings()).unwrap();
        assert_eq!(omp.kind, "omp");
        assert_eq!(omp.label, "omp");
        assert_eq!(omp.bin.as_deref(), Some("/home/you/.bun/bin/omp"));
        assert_eq!(omp.model.as_deref(), Some("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"));
        assert_eq!(omp.overlay.as_deref(), Some("/home/you/.local/share/monkey/engine/extra-overlay.yml"));
        assert_eq!(omp.agent_dir.as_deref(), Some("/home/you/.local/share/monkey/engine/managed/provider-x1y2"));
        assert_eq!(omp.key, Some(EngineKeyState { present: true, mode_ok: true }));
        assert_eq!(omp.key_status(), Some("present · mode ok"));
        assert!(omp.takes_model() && omp.takes_overlay() && omp.takes_agent_dir());

        for kind in ["claude-code", "codex", "grok-build"] {
            let cli = EngineSettings::from_json(&cli_settings(kind)).unwrap();
            assert_eq!(cli.kind, kind);
            assert_eq!(cli.bin.as_deref(), Some("/home/you/.local/bin/claude"));
            assert_eq!(cli.overlay.as_deref(), Some("/home/you/.local/share/monkey/engine/overlay.yml"));
            assert_eq!(cli.model, None, "{kind} never takes a model");
            assert_eq!(cli.agent_dir, None, "{kind} never takes an agent_dir");
            assert_eq!(cli.key, None, "{kind} never carries key state");
            assert_eq!(cli.key_status(), None);
            assert!(!cli.takes_model() && cli.takes_overlay() && !cli.takes_agent_dir());
        }

        let mut stray = cli_settings("codex");
        stray["model"] = json!("provider/model");
        stray["agent_dir"] = json!("/state/engine/codex");
        stray["key_present"] = json!(true);
        stray["key_mode_ok"] = json!(true);
        let cli = EngineSettings::from_json(&stray).unwrap();
        assert_eq!(cli.model, None, "a stray model on a CLI is dropped");
        assert_eq!(cli.agent_dir, None, "a stray agent_dir on a CLI is dropped");
        assert_eq!(cli.key, None, "stray key flags on a CLI are dropped");
        assert_eq!(EngineSettings::from_json(&json!({ "kind": "" })), None);
        assert_eq!(EngineSettings::from_json(&Value::Null), None);
    }

    #[test]
    fn omp_key_state_reports_present_missing_and_mode_without_a_path() {
        let mut missing = omp_settings();
        missing["key_present"] = json!(false);
        missing["key_mode_ok"] = json!(false);
        assert_eq!(EngineSettings::from_json(&missing).unwrap().key_status(), Some("missing"));
        let mut mode = omp_settings();
        mode["key_mode_ok"] = json!(false);
        assert_eq!(EngineSettings::from_json(&mode).unwrap().key_status(), Some("present · needs 0600"));
        let mut absent = omp_settings();
        absent.as_object_mut().unwrap().remove("key_mode_ok");
        assert_eq!(EngineSettings::from_json(&absent).unwrap().key, None);
        assert_eq!(EngineSettings::from_json(&absent).unwrap().key_status(), None);
        let text = EngineSettings::from_json(&omp_settings()).unwrap();
        assert!(!format!("{text:?}").contains("key_file"), "no key path is ever parsed from settings");
    }

    #[test]
    fn selected_settings_follow_the_selected_kind() {
        let config = EngineConfig::from_config(&json!({
            "kind": "claude-code",
            "engines": [
                { "kind": "omp", "label": "omp", "status": "ok", "settings": omp_settings() },
                { "kind": "claude-code", "label": "Claude Code", "status": "missing_binary",
                  "settings": cli_settings("claude-code") }
            ]
        }));
        assert_eq!(config.selected_settings().unwrap().kind, "claude-code");
        assert!(config.selected_settings().unwrap().takes_overlay());
        assert!(!config.selected_settings().unwrap().takes_model());
        let legacy = EngineConfig::from_config(&json!({
            "kind": "omp", "engines": [{ "kind": "omp", "label": "omp", "status": "ok" }]
        }));
        assert_eq!(legacy.selected_settings(), None, "an older daemon has no settings page");
    }

    #[test]
    fn settings_save_omits_unchanged_fields_and_null_clears() {
        let omp = EngineSettings::from_json(&omp_settings()).unwrap();
        let unchanged = SettingsSave::from_edits(
            &omp,
            "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
            "/home/you/.local/share/monkey/engine/extra-overlay.yml",
            "/home/you/.local/share/monkey/engine/managed/provider-x1y2",
        );
        assert_eq!(unchanged.model, None);
        assert_eq!(unchanged.overlay, None);
        assert_eq!(unchanged.agent_dir, None);
        assert_eq!(unchanged.body(), json!({ "kind": "omp" }));

        let changed = SettingsSave::from_edits(
            &omp,
            " synthetic/hf:other ",
            "",
            "/home/you/.local/share/monkey/engine/managed/other",
        );
        assert_eq!(changed.model, Some(Some("synthetic/hf:other".into())));
        assert_eq!(changed.overlay, Some(None), "empty clears back to the default");
        assert_eq!(changed.agent_dir, Some(Some("/home/you/.local/share/monkey/engine/managed/other".into())));
        assert_eq!(
            changed.body(),
            json!({
                "kind": "omp",
                "model": "synthetic/hf:other",
                "overlay": null,
                "agent_dir": "/home/you/.local/share/monkey/engine/managed/other"
            })
        );

        let mut empty = omp.clone();
        empty.model = None;
        empty.overlay = None;
        empty.agent_dir = None;
        let untouched = SettingsSave::from_edits(&empty, "", "", "");
        assert_eq!(untouched.body(), json!({ "kind": "omp" }), "clearing an unset field omits it");
        let overlay = omp.overlay.clone().unwrap();
        let agent_dir = omp.agent_dir.clone().unwrap();
        let cleared_model = SettingsSave::from_edits(&omp, "", &overlay, &agent_dir);
        assert_eq!(
            cleared_model.body(),
            json!({ "kind": "omp", "model": null }),
            "an explicit null asks the daemon for its model_required refusal"
        );
    }

    #[test]
    fn cli_settings_save_never_sends_model_or_agent_dir() {
        for kind in ["claude-code", "codex", "grok-build"] {
            let cli = EngineSettings::from_json(&cli_settings(kind)).unwrap();
            let same = SettingsSave::from_edits(
                &cli,
                "ghost/model",
                "/home/you/.local/share/monkey/engine/overlay.yml",
                "/state/ghost",
            );
            assert_eq!(same.model, None);
            assert_eq!(same.agent_dir, None);
            assert_eq!(same.overlay, None);
            assert_eq!(same.body(), json!({ "kind": kind }), "{kind} sends only its kind when unchanged");

            let cleared = SettingsSave::from_edits(&cli, "ghost/model", "", "/state/ghost");
            assert_eq!(
                cleared.body(),
                json!({ "kind": kind, "overlay": null }),
                "{kind} clears its overlay and never mentions model or agent_dir"
            );
            let set = SettingsSave::from_edits(&cli, "ghost/model", "/state/new-overlay.yml", "");
            assert_eq!(
                set.body(),
                json!({ "kind": kind, "overlay": "/state/new-overlay.yml" })
            );
        }
    }

    #[test]
    fn legacy_config_without_engine_or_capabilities_stays_permissive() {
        let legacy = EngineConfig::from_config(&json!({
            "base_url": "http://localhost/v1",
            "model": "monkey/text"
        }));
        assert_eq!(legacy.status, EngineStatus::Unconfigured);
        assert!(legacy.engines.is_empty());
        assert_eq!(legacy.capabilities(), None, "absent capabilities keep legacy behaviour");
        assert_eq!(EngineConfig::from_config(&Value::Null), EngineConfig::default());
        let missing_flag = EngineConfig::from_config(&json!({
            "kind": "codex",
            "status": "ok",
            "capabilities": {}
        }));
        let caps = missing_flag.capabilities().unwrap();
        assert!(!caps.mid_turn_steering, "a declared object defaults absent flags to false");
        assert!(!caps.ask_person);
    }
}
