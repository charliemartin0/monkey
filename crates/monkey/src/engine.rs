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
