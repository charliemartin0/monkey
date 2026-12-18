//! Synthetic's subscription quota adapter.
//!
//! `GET <quota_base_url>/v2/quotas` with the engine key in an `Authorization:
//! Bearer` header. The key is read from the existing 0600 key file, never put
//! in argv, never logged and never included in an error. Reads are cached for
//! `[route.subscription] refresh_secs` so dispatch storms do not hammer the
//! endpoint; failures degrade to a typed error and a no-budget dispatch.

use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use monkey_app::{Budget, BudgetError, Clock, QuotaProvider};
use monkey_domain::Timestamp;
use serde_json::{Map, Value};

use crate::config::{KeyProblem, RouteConfig, read_key_at};

/// Cap on the quota response body; a normal payload is a few hundred bytes.
pub const MAX_RESPONSE: usize = 1024 * 1024;

/// Default outbound timeout for one quota read.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

struct Cached {
    at: Timestamp,
    base_url: String,
    key_file: PathBuf,
    result: Result<Budget, BudgetError>,
}

pub struct SyntheticQuota {
    state_root: PathBuf,
    clock: Arc<dyn Clock>,
    timeout: Duration,
    cache: Mutex<Option<Cached>>,
}

impl std::fmt::Debug for SyntheticQuota {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyntheticQuota")
            .field("state_root", &self.state_root)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl SyntheticQuota {
    pub fn new(state_root: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> SyntheticQuota {
        SyntheticQuota::with_timeout(state_root, clock, DEFAULT_TIMEOUT)
    }

    pub fn with_timeout(
        state_root: impl Into<PathBuf>,
        clock: Arc<dyn Clock>,
        timeout: Duration,
    ) -> SyntheticQuota {
        SyntheticQuota {
            state_root: state_root.into(),
            clock,
            timeout,
            cache: Mutex::new(None),
        }
    }

    /// The last successful reading, when one was cached.
    pub fn cached(&self) -> Option<Budget> {
        self.cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok().cloned())
    }

    fn settings(&self) -> Result<(String, PathBuf, u64), BudgetError> {
        let route = RouteConfig::load(&self.state_root)
            .map_err(|_| BudgetError::Config("cannot read route config"))?;
        let subscription = route.subscription;
        if subscription.provider.trim() != "synthetic" {
            return Err(BudgetError::Config("unsupported quota provider"));
        }
        Ok((
            subscription.quota_base_url,
            subscription.key_file,
            subscription.refresh_secs,
        ))
    }
}

impl QuotaProvider for SyntheticQuota {
    fn read_quotas(&self) -> Result<Budget, BudgetError> {
        let (base_url, key_file, refresh_secs) = self.settings()?;
        let ttl_ms = refresh_secs.saturating_mul(1000);
        let now = self.clock.now();
        if ttl_ms > 0 {
            let cache = self
                .cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(cached) = cache.as_ref()
                && cached.base_url == base_url
                && cached.key_file == key_file
                && now.millis().saturating_sub(cached.at.millis()) < ttl_ms
            {
                return cached.result.clone();
            }
        }

        let key = read_key_at(&key_file).map_err(|problem| match problem {
            KeyProblem::Missing => BudgetError::KeyUnavailable("missing"),
            KeyProblem::Insecure(_) => BudgetError::KeyUnavailable("insecure"),
            KeyProblem::Empty => BudgetError::KeyUnavailable("empty"),
            KeyProblem::Io(_) => BudgetError::KeyUnavailable("unreadable"),
        })?;

        let url = format!("{}/v2/quotas", base_url.trim_end_matches('/'));
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(self.timeout)
            .timeout(self.timeout)
            .build();
        let response = agent
            .get(&url)
            .set("accept", "application/json")
            .set("authorization", &format!("Bearer {key}"))
            .call();
        let mut result = match response {
            Ok(response) => {
                let mut body = String::new();
                let taken = response
                    .into_reader()
                    .take(MAX_RESPONSE as u64 + 1)
                    .read_to_string(&mut body);
                match taken {
                    Ok(_) if body.len() <= MAX_RESPONSE => parse_budget(&body, "synthetic"),
                    _ => Err(BudgetError::Malformed),
                }
            }
            Err(ureq::Error::Status(_, _)) => Err(BudgetError::Refused),
            Err(ureq::Error::Transport(_)) => Err(BudgetError::Unreachable),
        };
        if let Ok(budget) = &mut result {
            budget.fetched_at = Some(now);
        }

        if let Ok(budget) = &result
            && ttl_ms > 0
        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *cache = Some(Cached {
                at: now,
                base_url,
                key_file,
                result: Ok(budget.clone()),
            });
        }
        result
    }
}

/// Parses a Synthetic `/v2/quotas` payload tolerantly.
///
/// Baseline shape: `{"subscription": {"limit", "requests", "renewsAt"}}`.
/// Newer payloads may carry a weekly lane (`planWeeklyLimit` / `weeklyTokenLimit`
/// with `percentRemaining`, `nextRegenAt`, ...) at the root or under `data`;
/// the legacy subscription counter is ignored when the weekly lane is present.
/// Unknown fields are ignored, never an error; invalid JSON or a non-object root
/// is `Malformed`. Missing usable numbers stay `None`, never 0%.
pub fn parse_budget(body: &str, source: &str) -> Result<Budget, BudgetError> {
    let value: Value = serde_json::from_str(body).map_err(|_| BudgetError::Malformed)?;
    let root = value.as_object().ok_or(BudgetError::Malformed)?;
    let data = root.get("data").and_then(Value::as_object);
    if has_weekly(root) {
        return Ok(parse_weekly(root, source));
    }
    if let Some(weekly) = data.filter(|object| has_weekly(object)) {
        return Ok(parse_weekly(weekly, source));
    }
    let subscription = root
        .get("subscription")
        .and_then(Value::as_object)
        .or_else(|| {
            data.and_then(|data| data.get("subscription"))
                .and_then(Value::as_object)
        });
    if let Some(subscription) = subscription {
        return Ok(parse_subscription(subscription, source));
    }
    Ok(Budget {
        usage_pct: None,
        renews_at: None,
        limit: None,
        source: source.to_string(),
        fetched_at: None,
    })
}

fn has_weekly(object: &Map<String, Value>) -> bool {
    [
        "planWeeklyLimit",
        "weeklyTokenLimit",
        "percentRemaining",
        "nextRegenAt",
        "nextRegenPercent",
    ]
    .iter()
    .any(|key| object.contains_key(*key))
}

fn parse_weekly(object: &Map<String, Value>, source: &str) -> Budget {
    let limit = number_at(object, &["planWeeklyLimit", "weeklyTokenLimit"])
        .filter(|limit| *limit >= 0.0);
    let percent_remaining =
        number_at(object, &["percentRemaining"]).filter(|value| (0.0..=100.0).contains(value));
    let used = number_at(object, &["requests", "used"]);
    let usage_pct = percent_remaining
        .map(|remaining| (100.0 - remaining) as f32)
        .or_else(|| ratio(limit, used));
    Budget {
        usage_pct,
        renews_at: timestamp_at(object, &["renewsAt", "nextRegenAt"]),
        limit,
        source: source.to_string(),
        fetched_at: None,
    }
}

fn parse_subscription(object: &Map<String, Value>, source: &str) -> Budget {
    let limit =
        number_at(object, &["limit"]).filter(|limit| *limit >= 0.0);
    let used = number_at(object, &["requests", "used"]);
    let percent_remaining =
        number_at(object, &["percentRemaining"]).filter(|value| (0.0..=100.0).contains(value));
    let usage_pct = percent_remaining
        .map(|remaining| (100.0 - remaining) as f32)
        .or_else(|| ratio(limit, used));
    Budget {
        usage_pct,
        renews_at: timestamp_at(object, &["renewsAt", "renews_at", "nextRegenAt"]),
        limit,
        source: source.to_string(),
        fetched_at: None,
    }
}

fn ratio(limit: Option<f64>, used: Option<f64>) -> Option<f32> {
    match (limit, used) {
        (Some(limit), Some(used)) if limit > 0.0 && used >= 0.0 => {
            Some(((used / limit) * 100.0) as f32)
        }
        _ => None,
    }
}

fn number_at(object: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        let value = object.get(*key)?;
        let number = match value {
            Value::Number(number) => number.as_f64(),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        }?;
        number.is_finite().then_some(number)
    })
}

fn timestamp_at(object: &Map<String, Value>, keys: &[&str]) -> Option<Timestamp> {
    keys.iter().find_map(|key| {
        let value = object.get(*key)?;
        parse_timestamp(value)
    })
}

fn parse_timestamp(value: &Value) -> Option<Timestamp> {
    match value {
        Value::String(text) => {
            let parsed = chrono::DateTime::parse_from_rfc3339(text.trim()).ok()?;
            Some(Timestamp::from_millis(
                parsed.timestamp_millis().max(0) as u64,
            ))
        }
        Value::Number(number) => {
            let number = number.as_f64()?;
            if !number.is_finite() || number < 0.0 {
                return None;
            }
            if number > 1_000_000_000_000.0 {
                Some(Timestamp::from_millis(number as u64))
            } else {
                Some(Timestamp::from_millis((number * 1000.0) as u64))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_subscription_shape_is_parsed() {
        let budget = parse_budget(
            r#"{"subscription":{"limit":135,"requests":16,"renewsAt":"2025-09-21T14:36:14.288Z"}}"#,
            "synthetic",
        )
        .unwrap();
        assert_eq!(budget.limit, Some(135.0));
        let usage = budget.usage_pct.unwrap();
        assert!((usage - 11.851852).abs() < 0.001, "{usage}");
        assert_eq!(budget.renews_at, Some(Timestamp::from_millis(1_758_465_374_288)));
        assert_eq!(budget.source, "synthetic");
    }

    #[test]
    fn weekly_shape_is_preferred_over_the_legacy_counter_and_ignores_unknowns() {
        let budget = parse_budget(
            r#"{
                "planWeeklyLimit": 200,
                "percentRemaining": 35.5,
                "nextRegenAt": "2026-12-20T14:36:14.288Z",
                "nextRegenPercent": 2,
                "search": {"hourly": {"limit": 5}},
                "newFieldNobodyKnows": {"nested": [1, 2, 3]},
                "subscription": {"limit": 135, "requests": 100, "renewsAt": "2025-09-21T14:36:14.288Z"}
            }"#,
            "synthetic",
        )
        .unwrap();
        assert_eq!(budget.limit, Some(200.0));
        let usage = budget.usage_pct.unwrap();
        assert!((usage - 64.5).abs() < 0.001, "{usage}");
        assert_eq!(budget.renews_at, Some(Timestamp::from_millis(1_797_777_374_288)));
    }

    #[test]
    fn weekly_shape_under_data_is_parsed() {
        let budget = parse_budget(
            r#"{"data":{"weeklyTokenLimit": 1000, "percentRemaining": 80}}"#,
            "synthetic",
        )
        .unwrap();
        assert_eq!(budget.limit, Some(1000.0));
        assert!((budget.usage_pct.unwrap() - 20.0).abs() < 0.001);
    }

    #[test]
    fn documented_shape_under_data_is_parsed() {
        let budget = parse_budget(
            r#"{"data":{"subscription":{"limit":10,"requests":5}}}"#,
            "synthetic",
        )
        .unwrap();
        assert_eq!(budget.limit, Some(10.0));
        assert!((budget.usage_pct.unwrap() - 50.0).abs() < 0.001);
    }

    #[test]
    fn missing_or_unusable_numbers_stay_unknown_not_zero() {
        let budget = parse_budget(r#"{"subscription":{"limit":135}}"#, "synthetic").unwrap();
        assert_eq!(budget.usage_pct, None);
        assert_eq!(budget.limit, Some(135.0));

        let budget = parse_budget(r#"{"somethingElse": true}"#, "synthetic").unwrap();
        assert_eq!(budget.usage_pct, None);
        assert_eq!(budget.limit, None);

        let budget = parse_budget(r#"{"subscription":{"limit":0,"requests":5}}"#, "synthetic").unwrap();
        assert_eq!(budget.usage_pct, None);

        let budget = parse_budget(r#"{"subscription": "not-an-object"}"#, "synthetic").unwrap();
        assert_eq!(budget.usage_pct, None);
    }

    #[test]
    fn invalid_json_and_non_object_roots_are_malformed() {
        assert_eq!(parse_budget("not json", "synthetic"), Err(BudgetError::Malformed));
        assert_eq!(parse_budget("[1,2,3]", "synthetic"), Err(BudgetError::Malformed));
        assert_eq!(parse_budget("\"hello\"", "synthetic"), Err(BudgetError::Malformed));
    }

    #[test]
    fn errors_never_include_the_key() {
        let secret = "synthetic-secret-value-12345";
        for error in [
            BudgetError::Unreachable,
            BudgetError::Refused,
            BudgetError::Malformed,
            BudgetError::KeyUnavailable("missing"),
            BudgetError::Config("unsupported quota provider"),
        ] {
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains(secret), "{shown}");
        }
    }
}
