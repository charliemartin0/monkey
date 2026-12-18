//! Budget and model routing ports and the deterministic rules backend.
//!
//! Routing is opt-in and model-only: the rules choose a model string for the
//! configured engine, or leave the engine default with a recorded reason. They
//! never invent quota percentages, ability or price values; every input is
//! either read from the quota provider or configured by the person.

use monkey_domain::{DomainError, RouteBackend, RouteRecord, Timestamp};

use crate::ports::EngineCapabilities;

/// Default tail reserve: below this percentage remaining, a dispatch prefers the
/// lowest-burn eligible model rather than draining the allowance.
pub const DEFAULT_RESERVE_PCT: f32 = 10.0;

/// Default spend-down horizon before the quota renewal.
pub const DEFAULT_SPEND_DOWN_HOURS: f32 = 24.0;

/// Tokens kept clear of a model's context limit when checking context fit.
pub const OUTPUT_RESERVE_TOKENS: u32 = 8_192;

/// The quota reading the rules route on. Unknown values stay `None`; a missing
/// or unusable payload never becomes 0%.
#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    pub usage_pct: Option<f32>,
    pub renews_at: Option<Timestamp>,
    pub limit: Option<f64>,
    pub source: String,
}

impl Budget {
    pub fn unknown(source: impl Into<String>) -> Budget {
        Budget {
            usage_pct: None,
            renews_at: None,
            limit: None,
            source: source.into(),
        }
    }

    /// Remaining allowance as a percentage, only when usage is known.
    pub fn remaining_pct(&self) -> Option<f32> {
        self.usage_pct
            .filter(|usage| usage.is_finite())
            .map(|usage| (100.0 - usage.clamp(0.0, 100.0)).max(0.0))
    }
}

/// What reading quotas can fail with. Every variant is a sanitized class: no
/// key, header, response body or URL ever reaches it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BudgetError {
    #[error("quota endpoint unreachable")]
    Unreachable,
    #[error("quota endpoint refused the request")]
    Refused,
    #[error("quota response was malformed")]
    Malformed,
    #[error("quota key unavailable ({0})")]
    KeyUnavailable(&'static str),
    #[error("quota configuration invalid ({0})")]
    Config(&'static str),
}

/// The quota provider port: one read of the active subscription allowance.
pub trait QuotaProvider: Send + Sync {
    fn read_quotas(&self) -> Result<Budget, BudgetError>;
}

/// What kind of work is being routed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkClass {
    ConversationTurn,
    Dispatch,
}

impl WorkClass {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkClass::ConversationTurn => "conversation_turn",
            WorkClass::Dispatch => "dispatch",
        }
    }
}

/// The active budget mode. Slice 1 implements subscription routing only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteMode {
    Subscription,
    Priced,
}

impl RouteMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RouteMode::Subscription => "subscription",
            RouteMode::Priced => "priced",
        }
    }

    pub fn parse(value: &str) -> Option<RouteMode> {
        match value.trim() {
            "subscription" => Some(RouteMode::Subscription),
            "priced" => Some(RouteMode::Priced),
            _ => None,
        }
    }
}

/// One model the person made available to routing, with the user-supplied
/// preference numbers the rules compare. Monkey ships no default ability or
/// burn numbers here; an absent model list produces no override.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelCandidate {
    /// The model string the engine takes (for omp, `provider/model-id`).
    pub model: String,
    /// Higher means more capable; used to spend an allowance down on the
    /// strongest eligible model.
    pub strength: f64,
    /// Subscription burn rate; lower draws less of the weekly allowance.
    pub burn: f64,
    /// Whether the model draws from the active subscription.
    pub subscription_eligible: bool,
    /// Context window when known.
    pub context_tokens: Option<u32>,
}

/// The `[route]` section as the use cases consume it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePolicy {
    pub enabled: bool,
    pub mode: RouteMode,
    pub backend: RouteBackend,
    pub reserve_pct: f32,
    pub spend_down_hours: f32,
    pub allow_overage: bool,
    pub models: Vec<ModelCandidate>,
    pub default_model: Option<String>,
}

impl Default for RoutePolicy {
    fn default() -> Self {
        RoutePolicy {
            enabled: false,
            mode: RouteMode::Subscription,
            backend: RouteBackend::Rules,
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            allow_overage: false,
            models: Vec::new(),
            default_model: None,
        }
    }
}

/// Everything the rules need to choose a model for one piece of work.
pub struct RouteRequest<'a> {
    pub work: WorkClass,
    /// A bounded excerpt of the instruction. Rules do not inspect it today, but
    /// the decision backend already receives the same shape Jev will.
    pub instruction: &'a str,
    /// Estimated context size when known.
    pub context_tokens: Option<u32>,
    pub capabilities: EngineCapabilities,
    pub models: &'a [ModelCandidate],
    pub budget: Option<&'a Budget>,
    /// Why reading the budget failed, when it did.
    pub budget_error: Option<&'a BudgetError>,
    pub reserve_pct: f32,
    pub spend_down_hours: f32,
    pub now: Timestamp,
    pub default_model: Option<&'a str>,
}

/// What routing decides for one request. `model: None` leaves the model to the
/// engine's configured default; the reason always says why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub model: Option<String>,
    pub reason: String,
    pub backend: RouteBackend,
    pub degraded: Option<String>,
}

impl RouteDecision {
    pub fn chosen(model: impl Into<String>, reason: impl Into<String>) -> RouteDecision {
        RouteDecision {
            model: Some(model.into()),
            reason: reason.into(),
            backend: RouteBackend::Rules,
            degraded: None,
        }
    }

    pub fn leave_default(
        reason: impl Into<String>,
        degraded: impl Into<String>,
    ) -> RouteDecision {
        RouteDecision {
            model: None,
            reason: reason.into(),
            backend: RouteBackend::Rules,
            degraded: Some(degraded.into()),
        }
    }

    pub fn into_record(self) -> Result<RouteRecord, DomainError> {
        RouteRecord::new(self.model, self.reason, self.backend, self.degraded)
    }
}

impl TryFrom<RouteDecision> for RouteRecord {
    type Error = DomainError;

    fn try_from(decision: RouteDecision) -> Result<RouteRecord, DomainError> {
        decision.into_record()
    }
}

/// The router port decision backend behind.
pub trait Router: Send + Sync {
    fn route(&self, request: &RouteRequest<'_>) -> RouteDecision;
}

/// The deterministic rules backend: pure, offline and always available.
#[derive(Debug, Clone, Copy, Default)]
pub struct RulesRouter;

impl Router for RulesRouter {
    fn route(&self, request: &RouteRequest<'_>) -> RouteDecision {
        route_by_rules(request)
    }
}

/// Applies the subscription-first deterministic rules from
/// `plans/jev-routing.md`.
pub fn route_by_rules(request: &RouteRequest<'_>) -> RouteDecision {
    let capable = match request.work {
        WorkClass::Dispatch => request.capabilities.tool_events,
        WorkClass::ConversationTurn => {
            request.capabilities.persistent_session || request.capabilities.tool_events
        }
    };
    if !capable {
        return RouteDecision::leave_default(
            "no_eligible_candidate: the engine lacks the capability this work needs",
            "no_eligible_candidate",
        );
    }

    let candidates: Vec<&ModelCandidate> = request
        .models
        .iter()
        .filter(|candidate| {
            !candidate.model.trim().is_empty()
                && candidate.subscription_eligible
                && candidate.strength.is_finite()
                && candidate.burn.is_finite()
                && candidate.burn >= 0.0
        })
        .filter(|candidate| match request.context_tokens {
            None => true,
            Some(tokens) => match candidate.context_tokens {
                Some(limit) => tokens.saturating_add(OUTPUT_RESERVE_TOKENS) <= limit,
                None => request
                    .default_model
                    .is_some_and(|model| model == candidate.model.trim()),
            },
        })
        .collect();
    if candidates.is_empty() {
        return RouteDecision::leave_default(
            "no_eligible_candidate: no subscription-eligible model fits the engine and context",
            "no_eligible_candidate",
        );
    }

    if let Some(error) = request.budget_error {
        return RouteDecision::leave_default(
            format!("quota_unavailable: {error}; left to the engine default"),
            "quota_unavailable",
        );
    }
    let Some(budget) = request.budget else {
        return RouteDecision::leave_default(
            "quota_unknown: no budget snapshot; left to the engine default",
            "quota_unknown",
        );
    };
    let Some(usage_pct) = budget.usage_pct.filter(|usage| usage.is_finite()) else {
        return RouteDecision::leave_default(
            "quota_unknown: the quota payload carried no usable usage; left to the engine default",
            "quota_unknown",
        );
    };
    let usage_pct = usage_pct.clamp(0.0, 100.0);
    let remaining = (100.0 - usage_pct).max(0.0);
    if remaining <= 0.0 {
        return RouteDecision::leave_default(
            format!(
                "quota_exhausted: usage {usage_pct:.1}% has reached the subscription limit; no overage"
            ),
            "quota_exhausted",
        );
    }

    let reserve = if request.reserve_pct.is_finite() {
        request.reserve_pct.clamp(0.0, 100.0)
    } else {
        DEFAULT_RESERVE_PCT
    };
    if remaining <= reserve {
        let chosen = cheapest(&candidates);
        return RouteDecision::chosen(
            chosen.model.clone(),
            format!(
                "reserve_low_burn: remaining {remaining:.1}% is at or below the {reserve:.1}% reserve (usage {usage_pct:.1}%); chose the lowest-burn eligible model (burn {:.2})",
                chosen.burn
            ),
        );
    }

    let horizon_hours = if request.spend_down_hours.is_finite() {
        request.spend_down_hours.max(0.0)
    } else {
        DEFAULT_SPEND_DOWN_HOURS
    };
    let horizon_ms = (f64::from(horizon_hours) * 3_600_000.0) as u64;
    let near_renewal = budget.renews_at.is_some_and(|renews_at| {
        renews_at.millis().saturating_sub(request.now.millis()) <= horizon_ms
    });
    let chosen = strongest(&candidates);
    if near_renewal {
        RouteDecision::chosen(
            chosen.model.clone(),
            format!(
                "spend_down_before_renewal: renewal is within {horizon_hours:.1}h; spend the remaining {remaining:.1}% allowance (usage {usage_pct:.1}%) on the strongest eligible model (burn {:.2})",
                chosen.burn
            ),
        )
    } else {
        RouteDecision::chosen(
            chosen.model.clone(),
            format!(
                "prefer_subscription: usage {usage_pct:.1}% leaves {remaining:.1}% above the {reserve:.1}% reserve; chose the strongest subscription-eligible model (burn {:.2})",
                chosen.burn
            ),
        )
    }
}

fn cheapest<'a>(candidates: &[&'a ModelCandidate]) -> &'a ModelCandidate {
    candidates
        .iter()
        .copied()
        .min_by(|a, b| {
            a.burn
                .total_cmp(&b.burn)
                .then_with(|| b.strength.total_cmp(&a.strength))
                .then_with(|| a.model.cmp(&b.model))
        })
        .expect("eligible candidates are non-empty")
}

fn strongest<'a>(candidates: &[&'a ModelCandidate]) -> &'a ModelCandidate {
    candidates
        .iter()
        .copied()
        .max_by(|a, b| {
            a.strength
                .total_cmp(&b.strength)
                .then_with(|| b.burn.total_cmp(&a.burn))
                .then_with(|| b.model.cmp(&a.model))
        })
        .expect("eligible candidates are non-empty")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(usage: f32, renews_at: Option<Timestamp>) -> Budget {
        Budget {
            usage_pct: Some(usage),
            renews_at,
            limit: Some(100.0),
            source: "synthetic".to_string(),
        }
    }

    fn models() -> Vec<ModelCandidate> {
        vec![
            ModelCandidate {
                model: "synthetic/strong".to_string(),
                strength: 10.0,
                burn: 2.0,
                subscription_eligible: true,
                context_tokens: Some(512_000),
            },
            ModelCandidate {
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
            },
        ]
    }

    fn request<'a>(
        budget: Option<&'a Budget>,
        models: &'a [ModelCandidate],
    ) -> RouteRequest<'a> {
        RouteRequest {
            work: WorkClass::Dispatch,
            instruction: "fix the test",
            context_tokens: Some(12_000),
            capabilities: EngineCapabilities::for_kind(crate::ports::EngineKind::Omp),
            models,
            budget,
            budget_error: None,
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            now: Timestamp::from_millis(1_000_000),
            default_model: Some("synthetic/cheap"),
        }
    }

    #[test]
    fn low_usage_prefers_the_strongest_eligible_model() {
        let models = models();
        let quota = budget(20.0, Some(Timestamp::from_millis(1_000_000 + 48 * 3_600_000)));
        let decision = route_by_rules(&request(Some(&quota), &models));
        assert_eq!(decision.model.as_deref(), Some("synthetic/strong"));
        assert_eq!(decision.backend, RouteBackend::Rules);
        assert!(decision.degraded.is_none());
        assert!(decision.reason.starts_with("prefer_subscription"), "{}", decision.reason);
    }

    #[test]
    fn near_renewal_spends_the_allowance_down_on_the_strongest_model() {
        let models = models();
        let quota = budget(20.0, Some(Timestamp::from_millis(1_000_000 + 2 * 3_600_000)));
        let decision = route_by_rules(&request(Some(&quota), &models));
        assert_eq!(decision.model.as_deref(), Some("synthetic/strong"));
        assert!(
            decision.reason.starts_with("spend_down_before_renewal"),
            "{}",
            decision.reason
        );
    }

    #[test]
    fn near_the_reserve_downgrades_to_the_lowest_burn_model() {
        let models = models();
        let quota = budget(95.0, None);
        let decision = route_by_rules(&request(Some(&quota), &models));
        assert_eq!(decision.model.as_deref(), Some("synthetic/cheap"));
        assert!(decision.reason.starts_with("reserve_low_burn"), "{}", decision.reason);
        assert!(decision.degraded.is_none());
    }

    #[test]
    fn at_the_limit_it_degrades_to_the_default_and_never_overdraws() {
        let models = models();
        let quota = budget(100.0, None);
        let decision = route_by_rules(&request(Some(&quota), &models));
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("quota_exhausted"));
        assert!(decision.reason.starts_with("quota_exhausted"), "{}", decision.reason);
    }

    #[test]
    fn unknown_quota_degrades_without_inventing_a_percentage() {
        let models = models();
        let unknown = Budget::unknown("synthetic");
        let decision = route_by_rules(&request(Some(&unknown), &models));
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("quota_unknown"));

        let decision = route_by_rules(&request(None, &models));
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("quota_unknown"));
    }

    #[test]
    fn a_quota_error_degrades_to_the_default_with_the_error_recorded() {
        let models = models();
        let error = BudgetError::Malformed;
        let mut input = request(None, &models);
        input.budget_error = Some(&error);
        let decision = route_by_rules(&input);
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("quota_unavailable"));
        assert!(decision.reason.contains("quota response was malformed"), "{}", decision.reason);
    }

    #[test]
    fn non_subscription_models_and_context_overflows_are_not_eligible() {
        let mut models = models();
        models[0].subscription_eligible = false;
        models[1].context_tokens = Some(4_000);
        let quota = budget(20.0, None);
        let decision = route_by_rules(&request(Some(&quota), &models));
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("no_eligible_candidate"));
    }

    #[test]
    fn an_engine_without_the_needed_capability_gets_no_candidate() {
        let models = models();
        let quota = budget(20.0, None);
        let mut input = request(Some(&quota), &models);
        input.capabilities = EngineCapabilities::default();
        let decision = route_by_rules(&input);
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("no_eligible_candidate"));
    }
}
