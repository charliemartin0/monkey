//! Budget and model routing ports and the deterministic rules backend.
//!
//! Routing is opt-in: the rules choose an engine kind and a model string among
//! the configured candidates, or leave the engine default with a recorded
//! reason. They never invent quota percentages, ability or price values; every
//! input is either read from the quota provider or configured by the person.

use monkey_domain::{DomainError, JevRecord, RouteBackend, RouteRecord, Timestamp};

use crate::data::{AbilityTable, PriceOverride, PriceRow, PriceTable};
use crate::jev::JevPolicy;
use crate::ports::{EngineCapabilities, EngineKind, EngineStatus};

/// Default tail reserve: below this percentage remaining, a dispatch prefers the
/// lowest-burn eligible model rather than draining the allowance.
pub const DEFAULT_RESERVE_PCT: f32 = 10.0;

/// Default spend-down horizon before the quota renewal.
pub const DEFAULT_SPEND_DOWN_HOURS: f32 = 24.0;

/// Tokens kept clear of a model's context limit when checking context fit.
pub const OUTPUT_RESERVE_TOKENS: u32 = 8_192;

/// Default ability floor for background dispatches when [route] configures none.
pub const DEFAULT_DISPATCH_ABILITY_FLOOR: f64 = 0.35;

/// Default ability floor for conversation turns when [route] configures none.
pub const DEFAULT_TURN_ABILITY_FLOOR: f64 = 0.45;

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

/// The active budget mode: subscription first, or per-harness priced routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteMode {
    Subscription,
    Priced,
    /// A mode string this build does not implement; routing degrades honestly
    /// instead of running a different mode.
    Unsupported,
}

impl RouteMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RouteMode::Subscription => "subscription",
            RouteMode::Priced => "priced",
            RouteMode::Unsupported => "unsupported",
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
    /// Which engine kind this model is routed on; `None` binds it to the
    /// configured engine kind.
    pub engine_kind: Option<EngineKind>,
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
    /// Optional user ability override for priced mode (Artificial Analysis
    /// index scale). When absent, only an embedded ability row counts.
    pub ability: Option<f64>,
}

/// One engine kind as the rules see it: its probed availability, declared
/// capabilities and the models the person configured for that kind.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineCandidate {
    pub kind: EngineKind,
    pub status: EngineStatus,
    pub capabilities: EngineCapabilities,
    pub configured_default: bool,
    pub default_model: Option<String>,
    pub models: Vec<ModelCandidate>,
}

/// Extra capabilities some work needs beyond the baseline of every work class.
/// Today's conversation turns and dispatches need none of these; a caller that
/// knows its work needs host tools, subagents or worktree fan-out sets them so
/// an engine kind without them is filtered out before scoring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkNeeds {
    pub host_tools: bool,
    pub subagents: bool,
    pub worktree_fan_out: bool,
}

/// Spreads the route policy's configured models across the probed engine kinds,
/// in deterministic [`EngineKind::ALL`] order. Untagged rows belong to the
/// configured kind; a row tagged with an engine kind belongs to that kind only.
/// Only a kind with at least one configured model can be a candidate.
pub fn build_engines(
    policy: &RoutePolicy,
    configured: EngineKind,
    status: impl Fn(EngineKind) -> EngineStatus,
) -> Vec<EngineCandidate> {
    EngineKind::ALL
        .into_iter()
        .map(|kind| {
            let configured_default = kind == configured;
            let models = policy
                .models
                .iter()
                .filter(|model| match model.engine_kind {
                    Some(target) => target == kind,
                    None => configured_default,
                })
                .cloned()
                .collect();
            EngineCandidate {
                kind,
                status: status(kind),
                capabilities: EngineCapabilities::for_kind(kind),
                configured_default,
                default_model: configured_default
                    .then(|| policy.default_model.clone())
                    .flatten(),
                models,
            }
        })
        .collect()
}

/// The `[route]` section as the use cases consume it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePolicy {
    pub enabled: bool,
    pub mode: RouteMode,
    pub backend: RouteBackend,
    /// False when `[route] backend` named a backend this build does not know;
    /// routing and preview then degrade with `backend_unavailable` instead of
    /// running a different backend.
    pub backend_valid: bool,
    pub jev: JevPolicy,
    pub reserve_pct: f32,
    pub spend_down_hours: f32,
    pub allow_overage: bool,
    pub models: Vec<ModelCandidate>,
    pub default_model: Option<String>,
    /// Ability floor override for priced mode; None uses the work-class default.
    pub ability_floor: Option<f64>,
    /// User price override rows; always win over embedded snapshot rows.
    pub price_overrides: Vec<PriceOverride>,
}

impl Default for RoutePolicy {
    fn default() -> Self {
        RoutePolicy {
            enabled: false,
            mode: RouteMode::Subscription,
            backend: RouteBackend::Rules,
            backend_valid: true,
            jev: JevPolicy::default(),
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            allow_overage: false,
            models: Vec::new(),
            default_model: None,
            ability_floor: None,
            price_overrides: Vec::new(),
        }
    }
}

/// Everything the rules need to choose an engine kind and model for one piece
/// of work.
pub struct RouteRequest<'a> {
    pub work: WorkClass,
    /// A bounded excerpt of the instruction. Rules do not inspect it today, but
    /// the decision backend already receives the same shape Jev will.
    pub instruction: &'a str,
    /// Estimated context size when known.
    pub context_tokens: Option<u32>,
    /// Extra capability needs beyond the work class baseline.
    pub needs: WorkNeeds,
    /// Every engine kind with its probed status, capabilities and configured
    /// models, in deterministic kind order.
    pub engines: Vec<EngineCandidate>,
    pub budget: Option<&'a Budget>,
    /// Why reading the budget failed, when it did.
    pub budget_error: Option<&'a BudgetError>,
    pub reserve_pct: f32,
    pub spend_down_hours: f32,
    pub now: Timestamp,
    /// The thread's last recorded route on a session (re)open; None for a
    /// fresh decision such as a dispatch.
    pub previous: Option<&'a RouteRecord>,
    /// The active budget mode; priced mode ignores quota.
    pub mode: RouteMode,
    /// Effective price table (embedded snapshot plus user overrides).
    pub prices: &'a PriceTable,
    /// Embedded ability table.
    pub abilities: &'a AbilityTable,
    /// Ability floor override for priced mode; None uses the work-class default.
    pub ability_floor: Option<f64>,
    /// When set, only this engine kind may be chosen: an existing thread is
    /// bound to the engine kind its session and native resume history live on.
    pub locked_engine: Option<EngineKind>,
}

/// One configured candidate as the rules saw it, with the notes explaining why
/// it was eligible, ineligible or chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateAssessment {
    pub engine_kind: EngineKind,
    pub model: String,
    pub strength: f64,
    pub burn: f64,
    pub subscription_eligible: bool,
    pub context_tokens: Option<u32>,
    pub eligible: bool,
    pub chosen: bool,
    pub notes: Vec<String>,
    /// Priced-mode columns; None in subscription mode or when data is missing.
    pub ability: Option<f64>,
    pub ability_source: Option<String>,
    pub wall_time_sec: Option<f64>,
    pub expected_cost_usd: Option<f64>,
    pub input_usd_per_mtok: Option<f64>,
    pub cached_input_usd_per_mtok: Option<f64>,
    pub output_usd_per_mtok: Option<f64>,
    pub price_source: Option<String>,
}

/// One engine kind as the rules assessed it for a preview: the probed status,
/// whether it is the configured default, how many models it carries and why it
/// can or cannot be chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineAssessment {
    pub kind: EngineKind,
    pub status: EngineStatus,
    pub configured_default: bool,
    pub models: usize,
    pub eligible: bool,
    pub notes: Vec<String>,
}

/// The rules decision together with the candidate list and per-candidate
/// notes that explain it.
#[derive(Debug, Clone, PartialEq)]
pub struct RulesEvaluation {
    pub decision: RouteDecision,
    pub candidates: Vec<CandidateAssessment>,
    pub engines: Vec<EngineAssessment>,
}

/// What routing decides for one request. `engine: None` and `model: None` leave
/// the configured engine kind and its default in place; the reason always says
/// why.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteDecision {
    pub engine: Option<EngineKind>,
    pub model: Option<String>,
    pub reason: String,
    pub backend: RouteBackend,
    pub degraded: Option<String>,
    /// Jev's top probability when a Choice answer was parsed.
    pub confidence: Option<f64>,
    /// Jev's typed answer evidence when a Choice answer was parsed.
    pub jev: Option<JevRecord>,
}

impl RouteDecision {
    pub fn chosen(
        engine: EngineKind,
        model: impl Into<String>,
        reason: impl Into<String>,
    ) -> RouteDecision {
        RouteDecision {
            engine: Some(engine),
            model: Some(model.into()),
            reason: reason.into(),
            backend: RouteBackend::Rules,
            degraded: None,
            confidence: None,
            jev: None,
        }
    }

    pub fn leave_default(
        reason: impl Into<String>,
        degraded: impl Into<String>,
    ) -> RouteDecision {
        RouteDecision {
            engine: None,
            model: None,
            reason: reason.into(),
            backend: RouteBackend::Rules,
            degraded: Some(degraded.into()),
            confidence: None,
            jev: None,
        }
    }

    pub fn into_record(self) -> Result<RouteRecord, DomainError> {
        let engine = self.engine;
        let record =
            RouteRecord::new(self.model, self.reason, self.backend, self.degraded)?;
        let record = record.with_jev(self.confidence, self.jev);
        Ok(match engine {
            Some(kind) => record.with_engine(kind.as_str()),
            None => record,
        })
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
    let RulesEvaluation {
        decision,
        candidates,
        mut engines,
    } = match request.mode {
        RouteMode::Subscription => evaluate_subscription(request),
        RouteMode::Priced => evaluate_priced(request),
        RouteMode::Unsupported => RulesEvaluation {
            decision: RouteDecision::leave_default(
                "mode_unavailable: [route] mode is not implemented in this build; left to the engine default",
                "mode_unavailable",
            ),
            candidates: assess_subscription_candidates(request),
            engines: assess_engines(request),
        },
    };
    fit_engine_assessments(&mut engines, &candidates);
    RulesEvaluation {
        decision,
        candidates,
        engines,
    }
}

fn engine_rank(kind: EngineKind) -> usize {
    EngineKind::ALL
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(usize::MAX)
}

fn capability_gap(engine: &EngineCandidate, request: &RouteRequest<'_>) -> Option<&'static str> {
    let caps = engine.capabilities;
    match request.work {
        WorkClass::Dispatch if !caps.tool_events => return Some("tool_events"),
        WorkClass::ConversationTurn if !(caps.persistent_session || caps.tool_events) => {
            return Some("persistent_session or tool_events");
        }
        _ => {}
    }
    if request.needs.host_tools && !caps.host_tools {
        return Some("host_tools");
    }
    if request.needs.subagents && !caps.subagents {
        return Some("subagents");
    }
    if request.needs.worktree_fan_out && !caps.worktree_fan_out {
        return Some("worktree_fan_out");
    }
    None
}

fn engine_blockers(engine: &EngineCandidate, request: &RouteRequest<'_>) -> Vec<String> {
    let mut notes = Vec::new();
    if engine.status != EngineStatus::Ok {
        notes.push(format!(
            "engine_unavailable: {} ({})",
            engine.status.as_str(),
            engine.kind.as_str()
        ));
    }
    if let Some(locked) = request.locked_engine
        && engine.kind != locked
    {
        notes.push(format!(
            "engine_locked: existing thread is bound to {}",
            locked.as_str()
        ));
    }
    if let Some(missing) = capability_gap(engine, request) {
        notes.push(format!(
            "engine_lacks_capability: the engine lacks the capability this work needs ({missing})"
        ));
    }
    notes
}

/// Assesses every engine kind without choosing one, so a preview can explain
/// why a kind is or is not a candidate.
pub fn assess_engines(request: &RouteRequest<'_>) -> Vec<EngineAssessment> {
    request
        .engines
        .iter()
        .map(|engine| {
            let mut notes = engine_blockers(engine, request);
            let mut eligible = notes.is_empty();
            if engine.models.is_empty() {
                eligible = false;
                notes.push(
                    "no_configured_models: no [[route.models]] entry targets this engine kind"
                        .to_string(),
                );
            }
            if eligible {
                notes.push("eligible".to_string());
            }
            EngineAssessment {
                kind: engine.kind,
                status: engine.status,
                configured_default: engine.configured_default,
                models: engine.models.len(),
                eligible,
                notes,
            }
        })
        .collect()
}

/// A kind the request cannot use (context too large, price or ability unknown,
/// quote or capability missing) is not an eligible kind candidate even when
/// its probe is ok and it carries configured models.
pub(crate) fn fit_engine_assessments(
    engines: &mut [EngineAssessment],
    candidates: &[CandidateAssessment],
) {
    for engine in engines.iter_mut() {
        if engine.eligible
            && !candidates
                .iter()
                .any(|row| row.engine_kind == engine.kind && row.eligible)
        {
            engine.eligible = false;
            engine.notes.push(
                "no_eligible_model: no configured model on this engine fits the request"
                    .to_string(),
            );
        }
    }
}

fn configured_kind(request: &RouteRequest<'_>) -> Option<EngineKind> {
    request
        .engines
        .iter()
        .find(|engine| engine.configured_default)
        .map(|engine| engine.kind)
}

fn previous_kind(request: &RouteRequest<'_>) -> Option<EngineKind> {
    match request.previous.and_then(|previous| previous.engine()) {
        Some(engine) => EngineKind::parse(engine),
        None => configured_kind(request),
    }
}

fn has_usable_engine(request: &RouteRequest<'_>) -> bool {
    request.engines.iter().any(|engine| {
        !engine.models.is_empty()
            && engine.status == EngineStatus::Ok
            && request.locked_engine.is_none_or(|locked| locked == engine.kind)
            && capability_gap(engine, request).is_none()
    })
}

fn evaluate_subscription(request: &RouteRequest<'_>) -> RulesEvaluation {
    let engines = assess_engines(request);
    let mut candidates = assess_subscription_candidates(request);
    if !candidates.iter().any(|row| row.eligible) {
        let reason = if !has_usable_engine(request)
            && request.engines.iter().any(|engine| {
                !engine.models.is_empty() && capability_gap(engine, request).is_some()
            })
        {
            "no_eligible_candidate: the engine lacks the capability this work needs"
        } else {
            "no_eligible_candidate: no subscription-eligible model fits the engine and context"
        };
        return RulesEvaluation {
            decision: RouteDecision::leave_default(reason, "no_eligible_candidate"),
            candidates,
            engines,
        };
    }

    let previous_model = request
        .previous
        .and_then(|previous| previous.model())
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let sticky_kind = previous_kind(request);

    let leave = |reason: String,
                 degraded: &str,
                 candidates: &mut Vec<CandidateAssessment>,
                 engines: Vec<EngineAssessment>| {
        mark_not_chosen(candidates, degraded);
        RulesEvaluation {
            decision: RouteDecision::leave_default(reason, degraded),
            candidates: candidates.clone(),
            engines,
        }
    };

    if let Some(error) = request.budget_error {
        return leave(
            format!("quota_unavailable: {error}; left to the engine default"),
            "quota_unavailable",
            &mut candidates,
            engines,
        );
    }
    let Some(budget) = request.budget else {
        return leave(
            "quota_unknown: no budget snapshot; left to the engine default".to_string(),
            "quota_unknown",
            &mut candidates,
            engines,
        );
    };
    let Some(usage_pct) = budget.usage_pct.filter(|usage| usage.is_finite()) else {
        return leave(
            "quota_unknown: the quota payload carried no usable usage; left to the engine default"
                .to_string(),
            "quota_unknown",
            &mut candidates,
            engines,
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
            engines,
        );
    }

    if let Some(previous) = previous_model
        && let Some(index) = candidates.iter().position(|row| {
            row.eligible && row.model.trim() == previous && Some(row.engine_kind) == sticky_kind
        })
    {
        let model = candidates[index].model.trim().to_string();
        let kind = candidates[index].engine_kind;
        let decision = RouteDecision::chosen(
            kind,
            model.clone(),
            format!(
                "sticky_kept: kept previous model {model} while it remains eligible (usage {usage_pct:.1}%, remaining {remaining:.1}%)"
            ),
        );
        mark_chosen(&mut candidates, kind, &model, &decision.reason);
        return RulesEvaluation {
            decision,
            candidates,
            engines,
        };
    }

    let reroute_from = previous_model.map(str::to_string);
    let reserve = if request.reserve_pct.is_finite() {
        request.reserve_pct.clamp(0.0, 100.0)
    } else {
        DEFAULT_RESERVE_PCT
    };
    let eligible: Vec<&CandidateAssessment> =
        candidates.iter().filter(|row| row.eligible).collect();
    let (chosen_model, chosen_kind, reason) = if remaining <= reserve {
        let chosen = cheapest(&eligible);
        (
            chosen.model.trim().to_string(),
            chosen.engine_kind,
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
        let kind = chosen.engine_kind;
        if near_renewal {
            (
                chosen.model.trim().to_string(),
                kind,
                format!(
                    "spend_down_before_renewal: renewal is within {horizon_hours:.1}h; spend the remaining {remaining:.1}% allowance (usage {usage_pct:.1}%) on the strongest eligible model (burn {:.2})",
                    chosen.burn
                ),
            )
        } else {
            (
                chosen.model.trim().to_string(),
                kind,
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
    let decision = RouteDecision::chosen(chosen_kind, chosen_model.clone(), reason);
    mark_chosen(&mut candidates, chosen_kind, &chosen_model, &decision.reason);
    RulesEvaluation {
        decision,
        candidates,
        engines,
    }
}

/// Assesses every configured candidate without choosing one, so a preview can
/// explain eligibility even when the decision degrades or leaves the default.
pub fn assess_candidates(request: &RouteRequest<'_>) -> Vec<CandidateAssessment> {
    match request.mode {
        RouteMode::Subscription | RouteMode::Unsupported => assess_subscription_candidates(request),
        RouteMode::Priced => assess_priced_candidates(request),
    }
}

/// The ability floor for the request's work class, or the configured override.
pub fn effective_ability_floor(request: &RouteRequest<'_>) -> f64 {
    match request.ability_floor.filter(|floor| floor.is_finite()) {
        Some(floor) => floor.max(0.0),
        None => match request.work {
            WorkClass::Dispatch => DEFAULT_DISPATCH_ABILITY_FLOOR,
            WorkClass::ConversationTurn => DEFAULT_TURN_ABILITY_FLOOR,
        },
    }
}

/// Expected cost in USD from a usage-basis price row and estimated context.
/// The cached fraction is assumed 0 unless known, and the output reserve is
/// priced at the output rate. With unknown context the comparison uses the
/// normalized per-Mtok rate (input + output) and records ContextUnknown.
pub fn expected_cost_usd(row: &PriceRow, context_tokens: Option<u32>) -> f64 {
    match context_tokens {
        Some(tokens) => {
            let input = f64::from(tokens) * row.rates.input / 1_000_000.0;
            let output = f64::from(OUTPUT_RESERVE_TOKENS) * row.rates.output / 1_000_000.0;
            input + output
        }
        None => row.rates.input + row.rates.output,
    }
}

fn assess_subscription_candidates(request: &RouteRequest<'_>) -> Vec<CandidateAssessment> {
    let mut rows = Vec::new();
    for engine in &request.engines {
        let blockers = engine_blockers(engine, request);
        for candidate in &engine.models {
            let model = candidate.model.trim();
            let mut eligible = true;
            let mut notes = Vec::new();
            if model.is_empty() {
                eligible = false;
                notes.push("invalid_model: model is empty".to_string());
            }
            for blocker in &blockers {
                eligible = false;
                notes.push(blocker.clone());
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
                        if engine.default_model.as_deref() == Some(model) {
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
            rows.push(CandidateAssessment {
                engine_kind: engine.kind,
                model: candidate.model.clone(),
                strength: candidate.strength,
                burn: candidate.burn,
                subscription_eligible: candidate.subscription_eligible,
                context_tokens: candidate.context_tokens,
                eligible,
                chosen: false,
                notes,
                ability: None,
                ability_source: None,
                wall_time_sec: None,
                expected_cost_usd: None,
                input_usd_per_mtok: None,
                cached_input_usd_per_mtok: None,
                output_usd_per_mtok: None,
                price_source: None,
            });
        }
    }
    rows
}

/// Assesses every configured candidate for priced mode: ability floor,
/// effective (model, engine kind) price, context fit and expected cost.
pub fn assess_priced_candidates(request: &RouteRequest<'_>) -> Vec<CandidateAssessment> {
    let floor = effective_ability_floor(request);
    let mut rows = Vec::new();
    for engine in &request.engines {
        let blockers = engine_blockers(engine, request);
        for candidate in &engine.models {
            let model = candidate.model.trim();
            let mut eligible = true;
            let mut notes = Vec::new();
            if model.is_empty() {
                eligible = false;
                notes.push("invalid_model: model is empty".to_string());
            }
            for blocker in &blockers {
                eligible = false;
                notes.push(blocker.clone());
            }
            let mut ability = None;
            let mut ability_source = None;
            let mut wall_time_sec = None;
            if let Some(value) = candidate.ability {
                if value.is_finite() && value >= 0.0 {
                    ability = Some(value);
                    ability_source = Some("override".to_string());
                } else {
                    ability_source = Some("override".to_string());
                    eligible = false;
                    notes.push(
                        "invalid_ability: ability override must be finite and non-negative"
                            .to_string(),
                    );
                }
            } else if !model.is_empty() {
                match request.abilities.lookup(engine.kind, model) {
                    Some(found) => {
                        ability = Some(found.ability);
                        wall_time_sec = found.wall_time_sec_per_task;
                        ability_source = Some(format!("snapshot:{}", found.harness_slug));
                    }
                    None => {
                        ability_source = Some("unknown".to_string());
                    }
                }
            }
            let invalid_ability = notes
                .iter()
                .any(|note| note.starts_with("invalid_ability"));
            if !model.is_empty() && ability.is_none() && !invalid_ability {
                eligible = false;
                notes.push(format!(
                    "ability_unknown: no ability snapshot row or override for {model} on engine {}; excluded",
                    engine.kind.as_str()
                ));
            } else if let Some(value) = ability
                && value < floor
            {
                eligible = false;
                notes.push(format!(
                    "ability_below_floor: {value:.4} is below the {floor:.4} ability floor"
                ));
            }
            let mut expected_cost = None;
            let mut input_rate = None;
            let mut cached_rate = None;
            let mut output_rate = None;
            let mut price_source = None;
            if !model.is_empty() {
                match request.prices.lookup(model, engine.kind) {
                    Some(found) => {
                        let row = found.row;
                        let rates_valid = row.rates.input.is_finite()
                            && row.rates.cached_input.is_finite()
                            && row.rates.output.is_finite()
                            && row.rates.input >= 0.0
                            && row.rates.cached_input >= 0.0
                            && row.rates.output >= 0.0;
                        if rates_valid {
                            input_rate = Some(row.rates.input);
                            cached_rate = Some(row.rates.cached_input);
                            output_rate = Some(row.rates.output);
                            price_source = Some(found.source.clone());
                            notes.push(format!("price_source: {}", found.source));
                            let context_limit = candidate.context_tokens.or(row.context_tokens);
                            if let Some(tokens) = request.context_tokens {
                                match context_limit {
                                    Some(limit)
                                        if tokens.saturating_add(OUTPUT_RESERVE_TOKENS) > limit =>
                                    {
                                        eligible = false;
                                        notes.push(format!(
                                            "context_too_large: {tokens} + {OUTPUT_RESERVE_TOKENS} > {limit}"
                                        ));
                                    }
                                    None => {
                                        if engine.default_model.as_deref() == Some(model) {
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
                            expected_cost = Some(expected_cost_usd(row, request.context_tokens));
                            if request.context_tokens.is_none() {
                                notes.push(
                                    "context_unknown: expected cost compared by normalized per-Mtok rate"
                                        .to_string(),
                                );
                            }
                        } else {
                            eligible = false;
                            notes.push(
                                "invalid_price: price row has non-finite or negative rates"
                                    .to_string(),
                            );
                        }
                    }
                    None => {
                        eligible = false;
                        notes.push(format!(
                            "price_unknown: no price override or snapshot row for {model} on engine {} or base; excluded",
                            engine.kind.as_str()
                        ));
                    }
                }
            }
            if eligible {
                notes.push("eligible".to_string());
            }
            rows.push(CandidateAssessment {
                engine_kind: engine.kind,
                model: candidate.model.clone(),
                strength: candidate.strength,
                burn: candidate.burn,
                subscription_eligible: candidate.subscription_eligible,
                context_tokens: candidate.context_tokens,
                eligible,
                chosen: false,
                notes,
                ability,
                ability_source,
                wall_time_sec,
                expected_cost_usd: expected_cost,
                input_usd_per_mtok: input_rate,
                cached_input_usd_per_mtok: cached_rate,
                output_usd_per_mtok: output_rate,
                price_source,
            });
        }
    }
    rows
}

fn evaluate_priced(request: &RouteRequest<'_>) -> RulesEvaluation {
    let engines = assess_engines(request);
    let mut candidates = assess_priced_candidates(request);
    if candidates.is_empty() {
        return RulesEvaluation {
            decision: RouteDecision::leave_default(
                "priced_without_models: priced mode needs at least one configured model; left to the engine default",
                "priced_without_models",
            ),
            candidates,
            engines,
        };
    }
    let any_capable = request
        .engines
        .iter()
        .any(|engine| !engine.models.is_empty() && capability_gap(engine, request).is_none());
    if !any_capable {
        return RulesEvaluation {
            decision: RouteDecision::leave_default(
                "no_eligible_candidate: the engine lacks the capability this work needs",
                "no_eligible_candidate",
            ),
            candidates,
            engines,
        };
    }
    let eligible: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, row)| row.eligible.then_some(index))
        .collect();
    if eligible.is_empty() {
        mark_not_chosen(&mut candidates, "no_priced_candidate");
        return RulesEvaluation {
            decision: RouteDecision::leave_default(
                "no_priced_candidate: no configured model has a known ability meeting the floor and a known price for this engine; left to the engine default",
                "no_priced_candidate",
            ),
            candidates,
            engines,
        };
    }
    let previous_model = request
        .previous
        .and_then(|previous| previous.model())
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let sticky_kind = previous_kind(request);
    if let Some(previous) = previous_model
        && let Some(&index) = eligible.iter().find(|&&index| {
            candidates[index].model.trim() == previous
                && Some(candidates[index].engine_kind) == sticky_kind
        })
    {
        let model = candidates[index].model.trim().to_string();
        let kind = candidates[index].engine_kind;
        let cost = candidates[index].expected_cost_usd.unwrap_or(0.0);
        let decision = RouteDecision::chosen(
            kind,
            model.clone(),
            format!(
                "sticky_kept: kept previous model {model} while it remains eligible in priced mode (expected ${cost:.6})"
            ),
        );
        mark_chosen(&mut candidates, kind, &model, &decision.reason);
        return RulesEvaluation {
            decision,
            candidates,
            engines,
        };
    }
    let reroute_from = previous_model.map(str::to_string);
    let best = *eligible
        .iter()
        .min_by(|&&a, &&b| compare_priced(&candidates[a], &candidates[b]))
        .expect("eligible priced candidates are non-empty");
    let chosen = &candidates[best];
    let model = chosen.model.trim().to_string();
    let kind = chosen.engine_kind;
    let cost = chosen.expected_cost_usd.unwrap_or(f64::INFINITY);
    let ability = chosen.ability.unwrap_or(0.0);
    let floor = effective_ability_floor(request);
    let source = chosen.price_source.as_deref().unwrap_or("unknown");
    let base = format!(
        "priced_lowest_cost: chose {model} at expected ${cost:.6} (ability {ability:.4} meets floor {floor:.4}, {source} price input ${:.4}/cached ${:.4}/output ${:.4} per Mtok on engine {})",
        chosen.input_usd_per_mtok.unwrap_or(0.0),
        chosen.cached_input_usd_per_mtok.unwrap_or(0.0),
        chosen.output_usd_per_mtok.unwrap_or(0.0),
        kind.as_str()
    );
    let reason = match reroute_from {
        Some(previous) => format!(
            "reroute_previous_ineligible: previous model {previous} is no longer eligible; {base}"
        ),
        None => base,
    };
    let decision = RouteDecision::chosen(kind, model.clone(), reason);
    mark_chosen(&mut candidates, kind, &model, &decision.reason);
    RulesEvaluation {
        decision,
        candidates,
        engines,
    }
}

fn compare_priced(a: &CandidateAssessment, b: &CandidateAssessment) -> std::cmp::Ordering {
    let cost_a = a.expected_cost_usd.unwrap_or(f64::INFINITY);
    let cost_b = b.expected_cost_usd.unwrap_or(f64::INFINITY);
    cost_a
        .total_cmp(&cost_b)
        .then_with(|| {
            b.ability
                .unwrap_or(0.0)
                .total_cmp(&a.ability.unwrap_or(0.0))
        })
        .then_with(|| match (a.wall_time_sec, b.wall_time_sec) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
        .then_with(|| engine_rank(a.engine_kind).cmp(&engine_rank(b.engine_kind)))
        .then_with(|| a.model.cmp(&b.model))
}

fn mark_chosen(
    candidates: &mut [CandidateAssessment],
    engine_kind: EngineKind,
    model: &str,
    reason: &str,
) {
    let code = reason.split(':').next().unwrap_or(reason).trim();
    if let Some(index) = candidates.iter().position(|row| {
        row.eligible && row.engine_kind == engine_kind && row.model.trim() == model
    }) {
        candidates[index].chosen = true;
        candidates[index].notes.push(format!("chosen: {code}"));
    }
}

fn mark_not_chosen(candidates: &mut [CandidateAssessment], degraded: &str) {
    for candidate in candidates.iter_mut().filter(|row| row.eligible) {
        candidate.notes.push(format!("not_chosen: {degraded}"));
    }
}

fn cheapest<'a>(candidates: &[&'a CandidateAssessment]) -> &'a CandidateAssessment {
    candidates
        .iter()
        .copied()
        .min_by(|a, b| {
            a.burn
                .total_cmp(&b.burn)
                .then_with(|| b.strength.total_cmp(&a.strength))
                .then_with(|| engine_rank(a.engine_kind).cmp(&engine_rank(b.engine_kind)))
                .then_with(|| a.model.cmp(&b.model))
        })
        .expect("eligible candidates are non-empty")
}

fn strongest<'a>(candidates: &[&'a CandidateAssessment]) -> &'a CandidateAssessment {
    candidates
        .iter()
        .copied()
        .max_by(|a, b| {
            a.strength
                .total_cmp(&b.strength)
                .then_with(|| b.burn.total_cmp(&a.burn))
                .then_with(|| engine_rank(b.engine_kind).cmp(&engine_rank(a.engine_kind)))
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
                engine_kind: None,
                model: "synthetic/strong".to_string(),
                strength: 10.0,
                burn: 2.0,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
            ModelCandidate {
                engine_kind: None,
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
        ]
    }

    fn engine_ok(
        kind: EngineKind,
        models: &[ModelCandidate],
        default_model: Option<&str>,
    ) -> EngineCandidate {
        EngineCandidate {
            kind,
            status: EngineStatus::Ok,
            capabilities: EngineCapabilities::for_kind(kind),
            configured_default: true,
            default_model: default_model.map(str::to_string),
            models: models.to_vec(),
        }
    }

    fn request<'a>(
        budget: Option<&'a Budget>,
        models: &[ModelCandidate],
    ) -> RouteRequest<'a> {
        let data = crate::data::snapshots();
        RouteRequest {
            work: WorkClass::Dispatch,
            instruction: "fix the test",
            context_tokens: Some(12_000),
            needs: WorkNeeds::default(),
            engines: vec![engine_ok(EngineKind::Omp, models, Some("synthetic/cheap"))],
            budget,
            budget_error: None,
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            now: Timestamp::from_millis(1_000_000),
            previous: None,
            mode: RouteMode::Subscription,
            prices: &data.prices,
            abilities: &data.abilities,
            ability_floor: None,
            locked_engine: None,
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
        input.engines[0].capabilities = EngineCapabilities::default();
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

    fn priced_model(model: &str, ability: Option<f64>) -> ModelCandidate {
        ModelCandidate {
            engine_kind: None,
            model: model.to_string(),
            strength: 1.0,
            burn: 1.0,
            subscription_eligible: false,
            context_tokens: None,
            ability,
        }
    }

    fn price_override(
        model: &str,
        engine_kind: Option<EngineKind>,
        input: f64,
        cached: f64,
        output: f64,
    ) -> PriceOverride {
        PriceOverride {
            model: model.to_string(),
            engine_kind,
            input_usd_per_mtok: input,
            cached_input_usd_per_mtok: cached,
            output_usd_per_mtok: output,
            context_tokens: Some(512_000),
            currency: "USD".to_string(),
            billing_route: "usage".to_string(),
        }
    }

    fn priced_request<'a>(
        models: &[ModelCandidate],
        prices: &'a PriceTable,
        abilities: &'a AbilityTable,
        engine_kind: EngineKind,
        context_tokens: Option<u32>,
    ) -> RouteRequest<'a> {
        let mut engine = engine_ok(engine_kind, models, None);
        engine.configured_default = true;
        RouteRequest {
            work: WorkClass::Dispatch,
            instruction: "fix the test",
            context_tokens,
            needs: WorkNeeds::default(),
            engines: vec![engine],
            budget: None,
            budget_error: None,
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            now: Timestamp::from_millis(1_000_000),
            previous: None,
            mode: RouteMode::Priced,
            prices,
            abilities,
            ability_floor: None,
            locked_engine: None,
        }
    }

    #[test]
    fn priced_mode_picks_lowest_expected_cost_above_the_ability_floor() {
        let data = crate::data::snapshots();
        let models = vec![
            priced_model("cheap/toosmall", Some(0.20)),
            priced_model("mid/working", Some(0.60)),
            priced_model("high/strong", Some(0.90)),
        ];
        let overrides = vec![
            price_override("cheap/toosmall", None, 0.01, 0.001, 0.01),
            price_override("mid/working", None, 1.0, 0.1, 2.0),
            price_override("high/strong", None, 5.0, 0.5, 10.0),
        ];
        let table = data.prices.with_overrides(&overrides);
        let input = priced_request(
            &models,
            &table,
            &data.abilities,
            EngineKind::Omp,
            Some(100_000),
        );
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model.as_deref(), Some("mid/working"));
        assert_eq!(evaluation.decision.degraded, None);
        assert!(
            evaluation.decision.reason.starts_with("priced_lowest_cost:"),
            "{}",
            evaluation.decision.reason
        );
        let cheap = &evaluation.candidates[0];
        assert!(!cheap.eligible);
        assert!(
            cheap
                .notes
                .iter()
                .any(|note| note.starts_with("ability_below_floor:"))
        );
        let mid = &evaluation.candidates[1];
        assert!(mid.eligible && mid.chosen);
        let expected = 100_000.0 * 1.0 / 1_000_000.0 + f64::from(OUTPUT_RESERVE_TOKENS) * 2.0 / 1_000_000.0;
        assert!((mid.expected_cost_usd.unwrap() - expected).abs() < 1e-12);
        assert_eq!(mid.input_usd_per_mtok, Some(1.0));
        assert_eq!(mid.cached_input_usd_per_mtok, Some(0.1));
        assert_eq!(mid.output_usd_per_mtok, Some(2.0));
        assert_eq!(mid.price_source.as_deref(), Some("override:base"));
        assert_eq!(mid.ability_source.as_deref(), Some("override"));
        assert!(!evaluation.candidates[2].chosen);
    }

    #[test]
    fn harness_specific_price_rows_win_over_base_rows_for_that_engine() {
        let data = crate::data::snapshots();
        let models = vec![
            priced_model("anthropic/claude-sonnet-5.5", Some(0.56)),
            priced_model("other/model", Some(0.60)),
        ];
        let overrides = vec![
            price_override("anthropic/claude-sonnet-5.5", None, 6.0, 0.6, 20.0),
            price_override(
                "anthropic/claude-sonnet-5.5",
                Some(EngineKind::ClaudeCode),
                3.0,
                0.3,
                10.0,
            ),
            price_override("other/model", None, 4.0, 0.4, 12.0),
        ];
        let table = data.prices.with_overrides(&overrides);

        let on_omp = evaluate_rules(&priced_request(
            &models,
            &table,
            &data.abilities,
            EngineKind::Omp,
            Some(100_000),
        ));
        assert_eq!(on_omp.decision.model.as_deref(), Some("other/model"));
        assert_eq!(
            on_omp.candidates[0].price_source.as_deref(),
            Some("override:base")
        );

        let on_claude = evaluate_rules(&priced_request(
            &models,
            &table,
            &data.abilities,
            EngineKind::ClaudeCode,
            Some(100_000),
        ));
        assert_eq!(
            on_claude.decision.model.as_deref(),
            Some("anthropic/claude-sonnet-5.5"),
            "the cheaper claude-code harness row should win on that engine"
        );
        assert_eq!(
            on_claude.candidates[0].price_source.as_deref(),
            Some("override:claude-code")
        );
        assert!((on_claude.candidates[0].expected_cost_usd.unwrap() - (0.3 + 8192.0 * 10.0 / 1_000_000.0)).abs() < 1e-12);
    }

    #[test]
    fn user_price_overrides_win_over_snapshot_rows() {
        let data = crate::data::snapshots();
        let models = vec![
            priced_model("synthetic/hf:zai-org/GLM-5.3-Flash", None),
            priced_model("competitor/model", Some(0.50)),
        ];
        let overrides = vec![
            price_override(
                "hf:zai-org/GLM-5.3-Flash",
                None,
                2.0,
                0.2,
                5.0,
            ),
            price_override("competitor/model", None, 0.5, 0.05, 1.0),
        ];
        let table = data.prices.with_overrides(&overrides);
        let input = priced_request(
            &models,
            &table,
            &data.abilities,
            EngineKind::ClaudeCode,
            Some(100_000),
        );
        let evaluation = evaluate_rules(&input);
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("competitor/model"),
            "the GLM snapshot row was overridden by the expensive user row"
        );
        let glm = &evaluation.candidates[0];
        assert_eq!(glm.price_source.as_deref(), Some("override:base"));
        assert_eq!(glm.input_usd_per_mtok, Some(2.0));
        assert_eq!(glm.output_usd_per_mtok, Some(5.0));
        assert_eq!(glm.ability_source.as_deref(), Some("snapshot:claude-code"));
        assert!(glm.eligible);
    }

    #[test]
    fn missing_ability_or_price_excludes_a_candidate_unless_an_override_supplies_it() {
        let data = crate::data::snapshots();
        let models = vec![
            priced_model("synthetic/hf:zai-org/GLM-5.3-Flash", None),
            priced_model("ghost/no-price", Some(0.90)),
            priced_model("ghost/neither", None),
            priced_model("override/supplied", Some(0.55)),
        ];
        let overrides = vec![price_override("override/supplied", None, 1.0, 0.1, 2.0)];
        let table = data.prices.with_overrides(&overrides);
        let input = priced_request(
            &models,
            &table,
            &data.abilities,
            EngineKind::Omp,
            Some(100_000),
        );
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model.as_deref(), Some("override/supplied"));
        let no_ability = &evaluation.candidates[0];
        assert!(!no_ability.eligible);
        assert!(no_ability.ability.is_none());
        assert!(no_ability.ability_source.as_deref() == Some("unknown"));
        assert!(
            no_ability
                .notes
                .iter()
                .any(|note| note.starts_with("ability_unknown:"))
        );
        let no_price = &evaluation.candidates[1];
        assert!(!no_price.eligible);
        assert!(no_price.expected_cost_usd.is_none());
        assert!(no_price.input_usd_per_mtok.is_none());
        assert!(
            no_price
                .notes
                .iter()
                .any(|note| note.starts_with("price_unknown:"))
        );
        let neither = &evaluation.candidates[2];
        assert!(!neither.eligible);
        assert!(neither.notes.iter().any(|note| note.starts_with("ability_unknown:")));
        assert!(neither.notes.iter().any(|note| note.starts_with("price_unknown:")));
        let supplied = &evaluation.candidates[3];
        assert!(supplied.eligible && supplied.chosen);
        assert_eq!(supplied.ability, Some(0.55));
        assert_eq!(supplied.ability_source.as_deref(), Some("override"));
        assert!(supplied.expected_cost_usd.is_some());
    }

    #[test]
    fn priced_mode_without_models_returns_priced_without_models() {
        let data = crate::data::snapshots();
        let models: Vec<ModelCandidate> = Vec::new();
        let mut input = priced_request(
            &models,
            &data.prices,
            &data.abilities,
            EngineKind::Omp,
            Some(1_000),
        );
        let error = BudgetError::Malformed;
        input.budget_error = Some(&error);
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model, None);
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("priced_without_models")
        );
        assert!(
            evaluation
                .decision
                .reason
                .starts_with("priced_without_models:")
        );
    }

    #[test]
    fn priced_mode_keeps_a_sticky_previous_model_while_eligible_and_reroutes_otherwise() {
        let data = crate::data::snapshots();
        let models = vec![
            priced_model("mid/working", Some(0.60)),
            priced_model("high/strong", Some(0.90)),
        ];
        let overrides = vec![
            price_override("mid/working", None, 1.0, 0.1, 2.0),
            price_override("high/strong", None, 5.0, 0.5, 10.0),
        ];
        let table = data.prices.with_overrides(&overrides);
        let sticky = previous(Some("high/strong"));
        let mut input = priced_request(
            &models,
            &table,
            &data.abilities,
            EngineKind::Omp,
            Some(100_000),
        );
        input.work = WorkClass::ConversationTurn;
        input.previous = Some(&sticky);
        let kept = evaluate_rules(&input);
        assert_eq!(kept.decision.model.as_deref(), Some("high/strong"));
        assert!(kept.decision.reason.starts_with("sticky_kept:"));
        assert!(kept.candidates[1].chosen);

        let missing = previous(Some("gone/model"));
        input.previous = Some(&missing);
        let rerouted = evaluate_rules(&input);
        assert_eq!(rerouted.decision.model.as_deref(), Some("mid/working"));
        assert!(
            rerouted
                .decision
                .reason
                .starts_with("reroute_previous_ineligible:")
        );
    }

    #[test]
    fn an_unsupported_mode_degrades_instead_of_running_another_mode() {
        let models = models();
        let quota = budget(20.0, None);
        let mut input = request(Some(&quota), &models);
        input.mode = RouteMode::Unsupported;
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model, None);
        assert_eq!(evaluation.decision.degraded.as_deref(), Some("mode_unavailable"));
        assert!(
            evaluation
                .decision
                .reason
                .starts_with("mode_unavailable:")
        );
    }

    #[test]
    fn priced_mode_with_unknown_context_uses_normalized_rate_and_records_it() {
        let data = crate::data::snapshots();
        let models = vec![
            priced_model("a/model", Some(0.5)),
            priced_model("b/model", Some(0.5)),
        ];
        let overrides = vec![
            price_override("a/model", None, 1.0, 0.1, 5.0),
            price_override("b/model", None, 2.0, 0.2, 5.0),
        ];
        let table = data.prices.with_overrides(&overrides);
        let input = priced_request(&models, &table, &data.abilities, EngineKind::Omp, None);
        let evaluation = evaluate_rules(&input);
        assert_eq!(evaluation.decision.model.as_deref(), Some("a/model"));
        assert!(
            evaluation.candidates[0]
                .notes
                .iter()
                .any(|note| note.starts_with("context_unknown:"))
        );
        assert_eq!(evaluation.candidates[0].expected_cost_usd, Some(6.0));
    }

    fn model_on(kind: EngineKind, model: &str, strength: f64, burn: f64) -> ModelCandidate {
        ModelCandidate {
            engine_kind: Some(kind),
            model: model.to_string(),
            strength,
            burn,
            subscription_eligible: true,
            context_tokens: Some(512_000),
            ability: None,
        }
    }

    fn multi_request<'a>(
        engines: Vec<EngineCandidate>,
        budget: Option<&'a Budget>,
    ) -> RouteRequest<'a> {
        let data = crate::data::snapshots();
        RouteRequest {
            work: WorkClass::Dispatch,
            instruction: "fix the test",
            context_tokens: Some(12_000),
            needs: WorkNeeds::default(),
            engines,
            budget,
            budget_error: None,
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            now: Timestamp::from_millis(1_000_000),
            previous: None,
            mode: RouteMode::Subscription,
            prices: &data.prices,
            abilities: &data.abilities,
            ability_floor: None,
            locked_engine: None,
        }
    }

    fn cross_policy(models: Vec<ModelCandidate>) -> RoutePolicy {
        RoutePolicy {
            models,
            default_model: Some("synthetic/cheap".to_string()),
            ..RoutePolicy::default()
        }
    }

    #[test]
    fn cross_kind_candidates_require_ok_status_and_configured_models() {
        let policy = cross_policy(vec![
            ModelCandidate {
                engine_kind: None,
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
            model_on(EngineKind::ClaudeCode, "claude/strong", 10.0, 1.0),
        ]);
        let quota = budget(20.0, None);

        let missing = build_engines(&policy, EngineKind::Omp, |kind| {
            if kind == EngineKind::ClaudeCode {
                EngineStatus::MissingBinary
            } else {
                EngineStatus::Ok
            }
        });
        let evaluation = evaluate_rules(&multi_request(missing, Some(&quota)));
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert_eq!(evaluation.decision.model.as_deref(), Some("synthetic/cheap"));
        let claude = &evaluation.candidates[1];
        assert_eq!(claude.engine_kind, EngineKind::ClaudeCode);
        assert!(!claude.eligible);
        assert!(claude.notes.iter().any(|note| note.starts_with("engine_unavailable: missing_binary")));
        let claude_kind = evaluation
            .engines
            .iter()
            .find(|engine| engine.kind == EngineKind::ClaudeCode)
            .unwrap();
        assert!(!claude_kind.eligible);
        assert!(claude_kind.notes.iter().any(|note| note.starts_with("engine_unavailable:")));

        let logged_out = build_engines(&policy, EngineKind::Omp, |kind| {
            if kind == EngineKind::ClaudeCode {
                EngineStatus::LoggedOut
            } else {
                EngineStatus::Ok
            }
        });
        let evaluation = evaluate_rules(&multi_request(logged_out, Some(&quota)));
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert!(
            evaluation.candidates[1]
                .notes
                .iter()
                .any(|note| note.starts_with("engine_unavailable: logged_out"))
        );

        let ok = build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok);
        let evaluation = evaluate_rules(&multi_request(ok, Some(&quota)));
        assert_eq!(evaluation.decision.engine, Some(EngineKind::ClaudeCode));
        assert_eq!(evaluation.decision.model.as_deref(), Some("claude/strong"));
        assert!(evaluation.candidates[1].chosen);

        // A kind with no configured models is never a candidate, even when ready.
        let no_claude_models = cross_policy(vec![ModelCandidate {
            engine_kind: None,
            model: "synthetic/cheap".to_string(),
            strength: 1.0,
            burn: 0.5,
            subscription_eligible: true,
            context_tokens: Some(512_000),
            ability: None,
        }]);
        let engines = build_engines(&no_claude_models, EngineKind::Omp, |_| EngineStatus::Ok);
        let evaluation = evaluate_rules(&multi_request(engines, Some(&quota)));
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        let claude_kind = evaluation
            .engines
            .iter()
            .find(|engine| engine.kind == EngineKind::ClaudeCode)
            .unwrap();
        assert_eq!(claude_kind.models, 0);
        assert!(!claude_kind.eligible);
        assert!(
            claude_kind
                .notes
                .iter()
                .any(|note| note.starts_with("no_configured_models:"))
        );
    }

    #[test]
    fn work_needing_host_tools_or_subagents_skips_cli_engines() {
        let policy = cross_policy(vec![
            ModelCandidate {
                engine_kind: None,
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
            model_on(EngineKind::ClaudeCode, "claude/strong", 10.0, 1.0),
        ]);
        let quota = budget(20.0, None);

        let engines = build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok);
        let mut request = multi_request(engines.clone(), Some(&quota));
        request.needs.host_tools = true;
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert_eq!(evaluation.decision.model.as_deref(), Some("synthetic/cheap"));
        assert!(!evaluation.candidates[1].eligible);
        assert!(
            evaluation.candidates[1]
                .notes
                .iter()
                .any(|note| note.starts_with("engine_lacks_capability:") && note.contains("host_tools"))
        );
        assert!(!evaluation.engines[1].eligible);

        let mut request = multi_request(engines.clone(), Some(&quota));
        request.needs.subagents = true;
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert!(
            evaluation.candidates[1]
                .notes
                .iter()
                .any(|note| note.starts_with("engine_lacks_capability:") && note.contains("subagents"))
        );

        let mut request = multi_request(engines, Some(&quota));
        request.needs.worktree_fan_out = true;
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));

        let evaluation = evaluate_rules(&multi_request(
            build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok),
            Some(&quota),
        ));
        assert_eq!(evaluation.decision.engine, Some(EngineKind::ClaudeCode));
    }

    #[test]
    fn new_sessions_can_choose_kind_and_existing_threads_are_locked_to_their_kind() {
        let policy = cross_policy(vec![
            ModelCandidate {
                engine_kind: None,
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
            model_on(EngineKind::ClaudeCode, "claude/strong", 10.0, 1.0),
        ]);
        let quota = budget(20.0, None);

        let fresh = build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok);
        let evaluation = evaluate_rules(&multi_request(fresh.clone(), Some(&quota)));
        assert_eq!(evaluation.decision.engine, Some(EngineKind::ClaudeCode));
        assert_eq!(evaluation.decision.model.as_deref(), Some("claude/strong"));

        let mut locked = multi_request(fresh, Some(&quota));
        locked.work = WorkClass::ConversationTurn;
        locked.locked_engine = Some(EngineKind::Omp);
        let evaluation = evaluate_rules(&locked);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert_eq!(evaluation.decision.model.as_deref(), Some("synthetic/cheap"));
        assert!(!evaluation.candidates[1].eligible);
        assert!(
            evaluation.candidates[1]
                .notes
                .iter()
                .any(|note| note.starts_with("engine_locked:") && note.contains("omp"))
        );
    }

    #[test]
    fn priced_mode_compares_harness_costs_across_kinds() {
        let data = crate::data::snapshots();
        let policy = RoutePolicy {
            mode: RouteMode::Priced,
            models: vec![
                ModelCandidate {
                    engine_kind: None,
                    model: "other/model".to_string(),
                    strength: 1.0,
                    burn: 1.0,
                    subscription_eligible: false,
                    context_tokens: Some(200_000),
                    ability: Some(0.60),
                },
                ModelCandidate {
                    engine_kind: Some(EngineKind::ClaudeCode),
                    model: "anthropic/claude-sonnet-5.5".to_string(),
                    strength: 1.0,
                    burn: 1.0,
                    subscription_eligible: false,
                    context_tokens: Some(200_000),
                    ability: Some(0.56),
                },
            ],
            ..RoutePolicy::default()
        };
        let overrides = vec![
            price_override("other/model", None, 4.0, 0.4, 8.0),
            price_override("anthropic/claude-sonnet-5.5", None, 6.0, 0.6, 20.0),
            price_override(
                "anthropic/claude-sonnet-5.5",
                Some(EngineKind::ClaudeCode),
                0.5,
                0.05,
                1.0,
            ),
        ];
        let table = data.prices.with_overrides(&overrides);
        let engines = build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok);
        let request = RouteRequest {
            work: WorkClass::Dispatch,
            instruction: "fix the test",
            context_tokens: Some(100_000),
            needs: WorkNeeds::default(),
            engines,
            budget: None,
            budget_error: None,
            reserve_pct: DEFAULT_RESERVE_PCT,
            spend_down_hours: DEFAULT_SPEND_DOWN_HOURS,
            now: Timestamp::from_millis(1_000_000),
            previous: None,
            mode: RouteMode::Priced,
            prices: &table,
            abilities: &data.abilities,
            ability_floor: None,
            locked_engine: None,
        };
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::ClaudeCode));
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("anthropic/claude-sonnet-5.5")
        );
        assert!(evaluation.decision.reason.contains("on engine claude-code"));
        assert!(evaluation.candidates[1].chosen);
        assert_eq!(
            evaluation.candidates[1].price_source.as_deref(),
            Some("override:claude-code")
        );
    }

    #[test]
    fn leave_to_engine_default_when_no_cross_kind_candidate_clears_the_bar() {
        let policy = cross_policy(vec![
            ModelCandidate {
                engine_kind: None,
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
            model_on(EngineKind::ClaudeCode, "claude/strong", 10.0, 1.0),
        ]);
        let quota = budget(20.0, None);
        let missing = build_engines(&policy, EngineKind::Omp, |kind| {
            if kind == EngineKind::ClaudeCode {
                EngineStatus::MissingBinary
            } else {
                EngineStatus::Ok
            }
        });
        let mut request = multi_request(missing, Some(&quota));
        request.locked_engine = Some(EngineKind::ClaudeCode);
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, None);
        assert_eq!(evaluation.decision.model, None);
        assert_eq!(evaluation.decision.degraded.as_deref(), Some("no_eligible_candidate"));
        assert!(evaluation.decision.reason.starts_with("no_eligible_candidate:"));

        // Only a kind with configured models can be chosen: no models at all
        // leaves the configured engine and model untouched.
        let empty = build_engines(&cross_policy(Vec::new()), EngineKind::Omp, |_| EngineStatus::Ok);
        let evaluation = evaluate_rules(&multi_request(empty, Some(&quota)));
        assert_eq!(evaluation.decision.engine, None);
        assert_eq!(evaluation.decision.model, None);
        assert_eq!(evaluation.decision.degraded.as_deref(), Some("no_eligible_candidate"));
    }

    #[test]
    fn sticky_previous_model_matches_within_its_engine_kind() {
        let policy = cross_policy(vec![
            ModelCandidate {
                engine_kind: None,
                model: "shared/model".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
            model_on(EngineKind::ClaudeCode, "shared/model", 10.0, 1.0),
        ]);
        let quota = budget(20.0, None);
        let engines = build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok);
        let previous_omp = RouteRecord::new(
            Some("shared/model".to_string()),
            "previous decision",
            RouteBackend::Rules,
            None,
        )
        .unwrap()
        .with_engine("omp");
        let mut request = multi_request(engines.clone(), Some(&quota));
        request.work = WorkClass::ConversationTurn;
        request.previous = Some(&previous_omp);
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert_eq!(evaluation.decision.model.as_deref(), Some("shared/model"));
        assert!(evaluation.decision.reason.starts_with("sticky_kept:"));
        assert!(evaluation.candidates[0].chosen);
        assert!(!evaluation.candidates[1].chosen);

        let previous_claude = RouteRecord::new(
            Some("shared/model".to_string()),
            "previous decision",
            RouteBackend::Rules,
            None,
        )
        .unwrap()
        .with_engine("claude-code");
        request.previous = Some(&previous_claude);
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::ClaudeCode));
        assert!(evaluation.candidates[1].chosen);
    }

    #[test]
    fn a_kind_whose_models_do_not_fit_the_context_is_not_an_eligible_kind() {
        let policy = cross_policy(vec![
            ModelCandidate {
                engine_kind: None,
                model: "synthetic/cheap".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(4_000),
                ability: None,
            },
            ModelCandidate {
                engine_kind: Some(EngineKind::ClaudeCode),
                model: "claude/huge".to_string(),
                strength: 10.0,
                burn: 1.0,
                subscription_eligible: true,
                context_tokens: Some(1_000_000),
                ability: None,
            },
        ]);
        let quota = budget(20.0, None);
        let engines = build_engines(&policy, EngineKind::Omp, |_| EngineStatus::Ok);
        let mut request = multi_request(engines, Some(&quota));
        request.context_tokens = Some(100_000);
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::ClaudeCode));
        let omp = evaluation
            .engines
            .iter()
            .find(|engine| engine.kind == EngineKind::Omp)
            .unwrap();
        assert!(!omp.eligible);
        assert!(omp.notes.iter().any(|note| note.starts_with("no_eligible_model:")));

        request.context_tokens = Some(2_000_000);
        let evaluation = evaluate_rules(&request);
        assert_eq!(evaluation.decision.engine, None);
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("no_eligible_candidate")
        );
        assert!(
            evaluation
                .engines
                .iter()
                .all(|engine| !engine.eligible),
            "no kind fits a context larger than every model"
        );
    }
}
