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
    /// When the provider last fetched this reading from its endpoint.
    pub fetched_at: Option<Timestamp>,
}

impl Budget {
    pub fn unknown(source: impl Into<String>) -> Budget {
        Budget {
            usage_pct: None,
            renews_at: None,
            limit: None,
            source: source.into(),
            fetched_at: None,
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

impl BudgetError {
    /// A stable, sanitized token for the wire. Never carries a key, URL or body.
    pub fn code(&self) -> &'static str {
        match self {
            BudgetError::Unreachable => "unreachable",
            BudgetError::Refused => "refused",
            BudgetError::Malformed => "malformed",
            BudgetError::KeyUnavailable(_) => "key_unavailable",
            BudgetError::Config(_) => "config",
        }
    }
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
    /// The thread's last recorded route on a session (re)open; None for a
    /// fresh decision such as a dispatch.
    pub previous: Option<&'a RouteRecord>,
}

/// One configured candidate as the rules saw it, with the notes explaining why
/// it was eligible, ineligible or chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateAssessment {
    pub model: String,
    pub strength: f64,
    pub burn: f64,
    pub subscription_eligible: bool,
    pub context_tokens: Option<u32>,
    pub eligible: bool,
    pub chosen: bool,
    pub notes: Vec<String>,
}

/// The rules decision together with the candidate list and per-candidate
/// notes that explain it.
#[derive(Debug, Clone, PartialEq)]
pub struct RulesEvaluation {
    pub decision: RouteDecision,
    pub candidates: Vec<CandidateAssessment>,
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
/// plans/jev-routing.md.
pub fn route_by_rules(request: &RouteRequest<'_>) -> RouteDecision {
    evaluate_rules(request).decision
}

/// Runs the rules and returns the decision with the candidate assessments that
/// explain it. Pure and offline: the only inputs are the request fields.
pub fn evaluate_rules(request: &RouteRequest<'_>) -> RulesEvaluation {
    let mut candidates = assess_candidates(request);
    if !capable(request) {
        return RulesEvaluation {
            decision: RouteDecision::leave_default(
                "no_eligible_candidate: the engine lacks the capability this work needs",
                "no_eligible_candidate",
            ),
            candidates,
        };
    }

    let eligible: Vec<&ModelCandidate> = request
        .models
        .iter()
        .zip(candidates.iter())
        .filter_map(|(candidate, row)| row.eligible.then_some(candidate))
        .collect();
    if eligible.is_empty() {
        return RulesEvaluation {
            decision: RouteDecision::leave_default(
                "no_eligible_candidate: no subscription-eligible model fits the engine and context",
                "no_eligible_candidate",
            ),
            candidates,
        };
    }

    let previous_model = request
        .previous
        .and_then(|previous| previous.model())
        .map(str::trim)
        .filter(|model| !model.is_empty());

    let leave = |reason: String, degraded: &str, candidates: &mut Vec<CandidateAssessment>| {
        mark_not_chosen(candidates, degraded);
        RulesEvaluation {
            decision: RouteDecision::leave_default(reason, degraded),
            candidates: candidates.clone(),
        }
    };

    if let Some(error) = request.budget_error {
        return leave(
            format!("quota_unavailable: {error}; left to the engine default"),
            "quota_unavailable",
            &mut candidates,
        );
    }
    let Some(budget) = request.budget else {
        return leave(
            "quota_unknown: no budget snapshot; left to the engine default".to_string(),
            "quota_unknown",
            &mut candidates,
        );
    };
    let Some(usage_pct) = budget.usage_pct.filter(|usage| usage.is_finite()) else {
        return leave(
            "quota_unknown: the quota payload carried no usable usage; left to the engine default"
                .to_string(),
            "quota_unknown",
            &mut candidates,
        );
    };
    let usage_pct = usage_pct.clamp(0.0, 100.0);
    let remaining = (100.0 - usage_pct).max(0.0);
    if remaining <= 0.0 {
        return leave(
            format!(
                "quota_exhausted: usage {usage_pct:.1}% has reached the subscription limit; no overage"
            ),
            "quota_exhausted",
            &mut candidates,
        );
    }

    if let Some(previous) = previous_model
        && let Some(index) = candidates
            .iter()
            .position(|row| row.eligible && row.model.trim() == previous)
    {
        let model = candidates[index].model.trim().to_string();
        let decision = RouteDecision::chosen(
            model.clone(),
            format!(
                "sticky_kept: kept previous model {model} while it remains eligible (usage {usage_pct:.1}%, remaining {remaining:.1}%)"
            ),
        );
        mark_chosen(&mut candidates, &model, &decision.reason);
        return RulesEvaluation {
            decision,
            candidates,
        };
    }

    let reroute_from = previous_model.map(str::to_string);
    let reserve = if request.reserve_pct.is_finite() {
        request.reserve_pct.clamp(0.0, 100.0)
    } else {
        DEFAULT_RESERVE_PCT
    };
    let (chosen_model, reason) = if remaining <= reserve {
        let chosen = cheapest(&eligible);
        (
            chosen.model.trim().to_string(),
            format!(
                "reserve_low_burn: remaining {remaining:.1}% is at or below the {reserve:.1}% reserve (usage {usage_pct:.1}%); chose the lowest-burn eligible model (burn {:.2})",
                chosen.burn
            ),
        )
    } else {
        let horizon_hours = if request.spend_down_hours.is_finite() {
            request.spend_down_hours.max(0.0)
        } else {
            DEFAULT_SPEND_DOWN_HOURS
        };
        let horizon_ms = (f64::from(horizon_hours) * 3_600_000.0) as u64;
        let near_renewal = budget.renews_at.is_some_and(|renews_at| {
            renews_at.millis().saturating_sub(request.now.millis()) <= horizon_ms
        });
        let chosen = strongest(&eligible);
        if near_renewal {
            (
                chosen.model.trim().to_string(),
                format!(
                    "spend_down_before_renewal: renewal is within {horizon_hours:.1}h; spend the remaining {remaining:.1}% allowance (usage {usage_pct:.1}%) on the strongest eligible model (burn {:.2})",
                    chosen.burn
                ),
            )
        } else {
            (
                chosen.model.trim().to_string(),
                format!(
                    "prefer_subscription: usage {usage_pct:.1}% leaves {remaining:.1}% above the {reserve:.1}% reserve; chose the strongest subscription-eligible model (burn {:.2})",
                    chosen.burn
                ),
            )
        }
    };
    let reason = match reroute_from {
        Some(previous) => format!(
            "reroute_previous_ineligible: previous model {previous} is no longer eligible; {reason}"
        ),
        None => reason,
    };
    let decision = RouteDecision::chosen(chosen_model.clone(), reason);
    mark_chosen(&mut candidates, &chosen_model, &decision.reason);
    RulesEvaluation {
        decision,
        candidates,
    }
}

/// Assesses every configured candidate without choosing one, so a preview can
/// explain eligibility even when the decision degrades or leaves the default.
pub fn assess_candidates(request: &RouteRequest<'_>) -> Vec<CandidateAssessment> {
    let capable = capable(request);
    request
        .models
        .iter()
        .map(|candidate| {
            let model = candidate.model.trim();
            let mut eligible = true;
            let mut notes = Vec::new();
            if model.is_empty() {
                eligible = false;
                notes.push("invalid_model: model is empty".to_string());
            }
            if !capable {
                eligible = false;
                notes.push(
                    "engine_lacks_capability: the engine lacks the capability this work needs"
                        .to_string(),
                );
            }
            if !candidate.subscription_eligible {
                eligible = false;
                notes.push(
                    "not_subscription_eligible: not included in the active subscription"
                        .to_string(),
                );
            }
            if !candidate.strength.is_finite() {
                eligible = false;
                notes.push("invalid_strength: strength is not a finite number".to_string());
            }
            if !candidate.burn.is_finite() || candidate.burn < 0.0 {
                eligible = false;
                notes.push("invalid_burn: burn must be finite and non-negative".to_string());
            }
            if let Some(tokens) = request.context_tokens {
                match candidate.context_tokens {
                    Some(limit) if tokens.saturating_add(OUTPUT_RESERVE_TOKENS) > limit => {
                        eligible = false;
                        notes.push(format!(
                            "context_too_large: {tokens} + {OUTPUT_RESERVE_TOKENS} > {limit}"
                        ));
                    }
                    None => {
                        if request.default_model.is_some_and(|default| default == model) {
                            notes.push(
                                "context_limit_unknown: kept because it is the configured default"
                                    .to_string(),
                            );
                        } else {
                            eligible = false;
                            notes.push(
                                "context_limit_unknown: no context limit is configured for this model"
                                    .to_string(),
                            );
                        }
                    }
                    Some(_) => {}
                }
            }
            if eligible {
                notes.push("eligible".to_string());
            }
            CandidateAssessment {
                model: candidate.model.clone(),
                strength: candidate.strength,
                burn: candidate.burn,
                subscription_eligible: candidate.subscription_eligible,
                context_tokens: candidate.context_tokens,
                eligible,
                chosen: false,
                notes,
            }
        })
        .collect()
}

fn capable(request: &RouteRequest<'_>) -> bool {
    match request.work {
        WorkClass::Dispatch => request.capabilities.tool_events,
        WorkClass::ConversationTurn => {
            request.capabilities.persistent_session || request.capabilities.tool_events
        }
    }
}

fn mark_chosen(candidates: &mut [CandidateAssessment], model: &str, reason: &str) {
    let code = reason.split(':').next().unwrap_or(reason).trim();
    if let Some(index) = candidates
        .iter()
        .position(|row| row.eligible && row.model.trim() == model)
    {
        candidates[index].chosen = true;
        candidates[index].notes.push(format!("chosen: {code}"));
    }
}

fn mark_not_chosen(candidates: &mut [CandidateAssessment], degraded: &str) {
    for candidate in candidates.iter_mut().filter(|row| row.eligible) {
        candidate.notes.push(format!("not_chosen: {degraded}"));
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
            fetched_at: None,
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
            previous: None,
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

    fn previous(model: Option<&str>) -> RouteRecord {
        RouteRecord::new(
            model.map(str::to_string),
            "previous decision",
            RouteBackend::Rules,
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_previous_model_sticks_while_it_remains_eligible() {
        let models = models();
        let quota = budget(20.0, None);
        let sticky = previous(Some("synthetic/cheap"));
        let mut input = request(Some(&quota), &models);
        input.work = WorkClass::ConversationTurn;
        input.previous = Some(&sticky);
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model.as_deref(), Some("synthetic/cheap"));
        assert!(
            evaluation.decision.reason.starts_with("sticky_kept:"),
            "{}",
            evaluation.decision.reason
        );
        assert_eq!(evaluation.decision.degraded, None);
        let chosen: Vec<&str> = evaluation
            .candidates
            .iter()
            .filter(|row| row.chosen)
            .map(|row| row.model.as_str())
            .collect();
        assert_eq!(chosen, vec!["synthetic/cheap"]);
        assert!(
            evaluation.candidates[1]
                .notes
                .iter()
                .any(|note| note == "chosen: sticky_kept")
        );
    }

    #[test]
    fn a_previous_model_that_is_no_longer_eligible_reroutes_with_a_reason() {
        let mut models = models();
        models[1].subscription_eligible = false;
        let quota = budget(20.0, None);
        let sticky = previous(Some("synthetic/cheap"));
        let mut input = request(Some(&quota), &models);
        input.work = WorkClass::ConversationTurn;
        input.previous = Some(&sticky);
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model.as_deref(), Some("synthetic/strong"));
        assert_eq!(evaluation.decision.degraded, None);
        assert!(
            evaluation
                .decision
                .reason
                .starts_with("reroute_previous_ineligible:"),
            "{}",
            evaluation.decision.reason
        );
        assert!(evaluation.decision.reason.contains("synthetic/cheap"));
        assert!(
            evaluation.decision.reason.contains("prefer_subscription:"),
            "{}",
            evaluation.decision.reason
        );
        assert_eq!(
            evaluation.candidates[1].notes,
            vec!["not_subscription_eligible: not included in the active subscription".to_string()]
        );
        assert!(
            evaluation.candidates[1]
                .notes
                .iter()
                .all(|note| !note.starts_with("chosen"))
        );
    }

    #[test]
    fn a_previous_model_is_dropped_when_quota_is_exhausted() {
        let models = models();
        let quota = budget(100.0, None);
        let sticky = previous(Some("synthetic/strong"));
        let mut input = request(Some(&quota), &models);
        input.work = WorkClass::ConversationTurn;
        input.previous = Some(&sticky);
        let decision = route_by_rules(&input);
        assert_eq!(decision.model, None);
        assert_eq!(decision.degraded.as_deref(), Some("quota_exhausted"));
        assert!(decision.reason.starts_with("quota_exhausted:"), "{}", decision.reason);
    }

    #[test]
    fn assessments_explain_eligibility_and_chosen_candidates() {
        let mut models = models();
        models[0].context_tokens = Some(4_000);
        let quota = budget(20.0, None);
        let input = request(Some(&quota), &models);
        let evaluation = evaluate_rules(&input);
        assert!(evaluation.candidates[0].notes.iter().any(|note| note.starts_with("context_too_large:")));
        assert!(!evaluation.candidates[0].eligible);
        assert!(evaluation.candidates[1].eligible);
        assert!(evaluation.candidates[1].chosen);
        assert!(evaluation.candidates[1].notes.iter().any(|note| note == "chosen: prefer_subscription"));
    }
}
