//! Routing shown to the reader: which model a piece of work ran on and why, and the read-only
//! route summary in Settings.
//!
//! The window copies the daemon's route record (`model`, `reason`, `backend`, `degraded`,
//! snapshot versions) and the `GET /config/route` reading as the wire carries them. It never
//! invents a model, shortens a reason, or writes a routing setting: Settings reads the current
//! `[route]` view and one quota reading once on open, and nothing polls it.

use rune::{El, col, text};
use serde_json::Value;

use crate::state::State;
use crate::theme;

/// The route decision recorded on a dispatch or a thread entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkRoute {
    /// The model chosen, or `None` when routing left the engine's configured default.
    pub model: Option<String>,
    /// The daemon's own explanation, kept whole.
    pub reason: String,
    pub backend: String,
    /// The daemon's degradation token when the decision did not route normally.
    pub degraded: Option<String>,
    pub abilities_version: Option<String>,
    pub prices_version: Option<String>,
}

impl WorkRoute {
    /// Parses one `route` object as the dispatch and entry reads carry it. A record without a
    /// route, or one whose required fields are missing or mistyped, draws nothing.
    pub fn from_json(value: &Value) -> Option<WorkRoute> {
        let object = value.as_object()?;
        let reason = object.get("reason")?.as_str()?.trim();
        if reason.is_empty() {
            return None;
        }
        let backend = object.get("backend")?.as_str()?.trim();
        if backend.is_empty() {
            return None;
        }
        let model = match object.get("model") {
            None | Some(Value::Null) => None,
            Some(Value::String(model)) => {
                let model = model.trim();
                if model.is_empty() {
                    return None;
                }
                Some(model.to_string())
            }
            Some(_) => return None,
        };
        let degraded = match object.get("degraded") {
            None | Some(Value::Null) => None,
            Some(Value::String(degraded)) => {
                let degraded = degraded.trim();
                (!degraded.is_empty()).then(|| degraded.to_string())
            }
            Some(_) => return None,
        };
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        Some(WorkRoute {
            model,
            reason: reason.to_string(),
            backend: backend.to_string(),
            degraded,
            abilities_version: text("abilities_version"),
            prices_version: text("prices_version"),
        })
    }

    /// The quiet line the reader sees: the model first when one was chosen, the daemon's
    /// reason whole, and the word `degraded` when the decision did not route normally. The
    /// daemon's own degradation token is kept too when the reason does not already name it.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(model) = &self.model {
            parts.push(model.clone());
        }
        parts.push(self.reason.clone());
        if let Some(degraded) = &self.degraded {
            if self.reason.contains(degraded.as_str()) {
                parts.push("degraded".to_string());
            } else {
                parts.push(format!("degraded ({degraded})"));
            }
        }
        parts.join(" · ")
    }
}

/// One quota reading as `GET /config/route` carries it: its typed state, the usage percentage
/// when the daemon returned a budget, and the daemon's reason when the read failed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuotaReading {
    pub state: String,
    pub usage_pct: Option<f64>,
    pub reason: Option<String>,
}

/// The read-only route view from `GET /config/route`: the `[route]` settings as the daemon
/// reports them and the quota state and reason. The route carries no "current model" field;
/// none is invented here.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteReading {
    pub enabled: bool,
    pub mode: String,
    pub backend: String,
    pub models: usize,
    pub provider: Option<String>,
    pub key: Option<String>,
    pub quota: QuotaReading,
}

impl RouteReading {
    /// Parses the `GET /config/route` shape strictly enough to say plainly when it is not the
    /// route view, while keeping fields that are optional on the wire optional.
    pub fn from_json(value: &Value) -> Result<RouteReading, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "The route read was not an object.".to_string())?;
        let route = object
            .get("route")
            .and_then(Value::as_object)
            .ok_or_else(|| "The route read has no route object.".to_string())?;
        let enabled = route
            .get("enabled")
            .and_then(Value::as_bool)
            .ok_or_else(|| "The route read has no enabled flag.".to_string())?;
        let word = |key: &str, missing: &str| -> Result<String, String> {
            let value = route
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| missing.to_string())?;
            Ok(value.to_string())
        };
        let mode = word("mode", "The route read has no mode.")?;
        let backend = word("backend", "The route read has no backend.")?;
        let models = route
            .get("models")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let subscription = route.get("subscription").and_then(Value::as_object);
        let provider = subscription
            .and_then(|subscription| subscription.get("provider"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
            .map(str::to_string);
        let key = subscription
            .and_then(|subscription| subscription.get("key"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string);
        let quota = object
            .get("quota")
            .and_then(Value::as_object)
            .ok_or_else(|| "The route read has no quota.".to_string())?;
        let state = quota
            .get("state")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|state| !state.is_empty())
            .ok_or_else(|| "The route read's quota has no state.".to_string())?;
        let usage_pct = quota
            .get("budget")
            .and_then(Value::as_object)
            .and_then(|budget| budget.get("usage_pct"))
            .and_then(Value::as_f64);
        let reason = quota
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(str::to_string);
        Ok(RouteReading {
            enabled,
            mode,
            backend,
            models,
            provider,
            key,
            quota: QuotaReading {
                state: state.to_string(),
                usage_pct,
                reason,
            },
        })
    }
}

/// What Settings knows about the route: the last read, whether one is in flight, and an
/// honest read or parse error.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub loading: bool,
    pub reading: Option<RouteReading>,
    pub error: Option<String>,
}

/// One muted, wrapped route line for a settled dispatch or entry. Whole, never abbreviated.
pub fn line(key: &str, route: &WorkRoute) -> El {
    text(route.line())
        .key(key.to_string())
        .font(theme::SMALL)
        .color(theme::muted())
        .w_full()
        .wrap()
}

/// Settings' small read-only Route section: the `[route]` state the daemon reports, its quota
/// state and reason, as quiet muted lines. No controls, no saves, no polling.
pub fn settings_section(state: &State) -> El {
    let model = &state.route;
    let mut section = col()
        .key("route-settings-section")
        .w_full()
        .gap(6.0)
        .pt(16.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(
            text("Route")
                .key("route-title")
                .font(theme::CAPTION)
                .color(theme::muted()),
        );
    if let Some(error) = &model.error {
        return section.child(
            text(error.clone())
                .key("route-error")
                .role("alert")
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        );
    }
    let Some(reading) = &model.reading else {
        if model.loading {
            section = section.child(
                text("Reading route…")
                    .key("route-loading")
                    .font(theme::SMALL)
                    .color(theme::muted()),
            );
        }
        return section;
    };
    let state_word = if reading.enabled {
        "Enabled"
    } else {
        "Disabled"
    };
    section = section.child(
        text(format!(
            "{state_word} · {} · {}",
            reading.mode, reading.backend
        ))
        .key("route-status")
        .font(theme::SMALL)
        .color(theme::muted())
        .w_full()
        .wrap(),
    );
    if let Some(provider) = &reading.provider {
        let line = match &reading.key {
            Some(key) => format!("Subscription · {provider} · key {key}"),
            None => format!("Subscription · {provider}"),
        };
        section = section.child(
            text(line)
                .key("route-subscription")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    let quota = &reading.quota;
    let quota_line = if quota.state == "ok" {
        match quota.usage_pct {
            Some(usage) => format!("Quota · ok · {usage:.1}% used"),
            None => "Quota · ok".to_string(),
        }
    } else {
        format!("Quota · {}", quota.state)
    };
    section = section.child(
        text(quota_line)
            .key("route-quota")
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .wrap(),
    );
    if let Some(reason) = &quota.reason {
        section = section.child(
            text(reason.clone())
                .key("route-quota-reason")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    section
}
