//! The Jev (TypeSafe System One) decision backend: typed questions built from
//! the deterministic rules' eligible shortlist, typed answer parsing and the
//! degradation matrix. Pure: HTTP lives behind the [`SystemOne`] port.
//!
//! Jev never invents a candidate. It receives only candidates the rules already
//! declared eligible, in a bounded state, and either refines the rules'
//! shortlist or leaves the rules decision in place with a recorded reason.

use std::collections::{BTreeMap, BTreeSet};

use monkey_domain::{JevRecord, RouteBackend};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ports::EngineKind;
use crate::route::{
    CandidateAssessment, RouteDecision, RouteMode, RouteRequest, RulesEvaluation, evaluate_rules,
};

/// The pinned production Jev model (LTSafe); aliases move, so pin and record
/// the answered model.
pub const DEFAULT_JEV_MODEL: &str = "jev-1.16.0";
/// TypeSafe's System One endpoint host.
pub const DEFAULT_JEV_BASE_URL: &str = "https://api.typesafe.ai";
/// Minimum probability for the chosen option to be accepted as the route.
pub const DEFAULT_JEV_MIN_PROBABILITY: f64 = 0.65;
/// Minimum gap between the chosen option and the runner-up.
pub const DEFAULT_JEV_MIN_MARGIN: f64 = 0.10;
/// The companion Noul must be at least this sure that some candidate fits.
pub const DEFAULT_JEV_MIN_FITS_NOUL: f64 = 0.70;
/// Default routing timeout: routing must never hold a dispatch or turn.
pub const DEFAULT_JEV_TIMEOUT_MS: u64 = 2000;
/// Bound on the instruction excerpt sent as state.
pub const DEFAULT_JEV_MAX_INSTRUCTION_CHARS: usize = 2000;
/// Cap on how many eligible candidates are offered to one Choice question.
pub const JEV_MAX_CANDIDATES: usize = 8;
/// Tolerance for probability distributions that should sum to 1.
pub const PROBABILITY_SUM_TOLERANCE: f64 = 1e-3;

/// The Jev settings the decision logic consumes.
#[derive(Debug, Clone, PartialEq)]
pub struct JevPolicy {
    pub model: String,
    pub min_probability: f64,
    pub min_margin: f64,
    pub min_fits_noul: f64,
    pub max_instruction_chars: usize,
}

impl Default for JevPolicy {
    fn default() -> JevPolicy {
        JevPolicy {
            model: DEFAULT_JEV_MODEL.to_string(),
            min_probability: DEFAULT_JEV_MIN_PROBABILITY,
            min_margin: DEFAULT_JEV_MIN_MARGIN,
            min_fits_noul: DEFAULT_JEV_MIN_FITS_NOUL,
            max_instruction_chars: DEFAULT_JEV_MAX_INSTRUCTION_CHARS,
        }
    }
}

/// A typed System One question. Choice, Noul and Score are the contract's
/// question types; routing asks one Choice and one companion Noul.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum JevQuestion {
    Choice {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        instructions: String,
        criteria: BTreeMap<String, String>,
    },
    Noul {
        instructions: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        criteria: Option<BTreeMap<String, String>>,
    },
    Score {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        instructions: String,
        criteria: Vec<String>,
    },
}

/// The System One request body: a pinned model, a state and typed questions.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SystemOneRequest {
    pub model: String,
    pub state: Value,
    pub questions: BTreeMap<String, JevQuestion>,
}

/// Usage reported by System One. Output tokens are free, input tokens are
/// recorded for visibility only.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct JevUsage {
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
}

/// One typed System One answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum JevAnswer {
    Choice {
        choice: String,
        #[serde(default)]
        confidence: Option<f64>,
        probabilities: BTreeMap<String, f64>,
    },
    Noul {
        #[serde(default)]
        noul: Option<f64>,
    },
    Score {
        #[serde(default)]
        score: Option<f64>,
        #[serde(default)]
        confidence: Option<f64>,
        #[serde(default)]
        probabilities: BTreeMap<String, f64>,
    },
}

/// The System One response body. `model` is the versioned model that answered.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SystemOneResponse {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub answers: BTreeMap<String, JevAnswer>,
    #[serde(default)]
    pub usage: Option<JevUsage>,
}

/// Typed failures from the System One adapter. Every variant is a sanitized
/// class: no key, header, URL or response body ever reaches it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JevError {
    #[error("Jev is not configured (missing [route.jev] endpoint or key file)")]
    NotConfigured,
    #[error("Jev key unavailable ({0})")]
    KeyRejected(&'static str),
    #[error("Jev endpoint unreachable")]
    Unreachable,
    #[error("Jev request timed out")]
    Timeout,
    #[error("Jev rejected the credentials")]
    AuthRejected,
    #[error("Jev rejected the request")]
    RequestRejected,
    #[error("Jev rate limited the request")]
    RateLimited,
    #[error("Jev is temporarily overloaded")]
    Overloaded,
    #[error("Jev upstream error")]
    UpstreamError,
    #[error("Jev response was malformed")]
    Malformed,
}

impl JevError {
    /// The degraded reason code recorded on the route decision.
    pub fn code(&self) -> &'static str {
        match self {
            JevError::NotConfigured => "jev_not_configured",
            JevError::KeyRejected(_) => "jev_key_rejected",
            JevError::Unreachable | JevError::Timeout => "jev_unreachable",
            JevError::AuthRejected => "jev_auth_rejected",
            JevError::RequestRejected => "jev_request_rejected",
            JevError::RateLimited => "jev_rate_limited",
            JevError::Overloaded => "jev_overloaded",
            JevError::UpstreamError => "jev_upstream_error",
            JevError::Malformed => "jev_invalid_response",
        }
    }

    /// A short, sanitized explanation for the reason and preview notes.
    pub fn detail(&self) -> &'static str {
        match self {
            JevError::NotConfigured => {
                "no [route.jev] endpoint/key is configured; left to the rules decision"
            }
            JevError::KeyRejected("insecure") => {
                "the Jev key file is readable by other users (chmod 600 it); left to the rules decision"
            }
            JevError::KeyRejected("empty") => {
                "the Jev key file is empty; left to the rules decision"
            }
            JevError::KeyRejected(_) => {
                "the Jev key file could not be read; left to the rules decision"
            }
            JevError::Unreachable => "the Jev endpoint is unreachable; left to the rules decision",
            JevError::Timeout => {
                "the Jev request timed out before the routing timeout; left to the rules decision"
            }
            JevError::AuthRejected => {
                "the Jev endpoint rejected the key (HTTP 401/403); left to the rules decision"
            }
            JevError::RequestRejected => {
                "the Jev endpoint rejected the request (HTTP 4xx); left to the rules decision"
            }
            JevError::RateLimited => {
                "the Jev endpoint rate limited the request (HTTP 429); left to the rules decision"
            }
            JevError::Overloaded => {
                "the Jev endpoint is overloaded (HTTP 529); left to the rules decision"
            }
            JevError::UpstreamError => {
                "the Jev endpoint returned a server error (HTTP 5xx); left to the rules decision"
            }
            JevError::Malformed => {
                "the Jev response was not valid JSON; left to the rules decision"
            }
        }
    }
}

/// The Jev HTTP adapter port: one typed System One call.
pub trait SystemOne: Send + Sync {
    fn system_one(&self, request: &SystemOneRequest) -> Result<SystemOneResponse, JevError>;
}

/// How one Jev refinement ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JevStatus {
    Refined,
    Degraded,
    Skipped,
}

impl JevStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JevStatus::Refined => "refined",
            JevStatus::Degraded => "degraded",
            JevStatus::Skipped => "skipped",
        }
    }
}

/// What the Jev backend did for one request, in enough detail for a preview to
/// explain both the rules result and the Jev refinement or degradation.
#[derive(Debug, Clone, PartialEq)]
pub struct JevTrace {
    pub status: JevStatus,
    pub called: bool,
    pub model: Option<String>,
    pub answered_model: Option<String>,
    pub choice: Option<String>,
    pub engine: Option<EngineKind>,
    pub chosen_model: Option<String>,
    pub confidence: Option<f64>,
    pub top_probability: Option<f64>,
    pub margin: Option<f64>,
    pub fits_noul: Option<f64>,
    pub probabilities: BTreeMap<String, f64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub degraded: Option<String>,
    pub notes: Vec<String>,
}

impl JevTrace {
    fn skipped(model: String) -> JevTrace {
        JevTrace {
            status: JevStatus::Skipped,
            called: false,
            model: Some(model),
            answered_model: None,
            choice: None,
            engine: None,
            chosen_model: None,
            confidence: None,
            top_probability: None,
            margin: None,
            fits_noul: None,
            probabilities: BTreeMap::new(),
            input_tokens: None,
            output_tokens: None,
            degraded: None,
            notes: Vec::new(),
        }
    }

    /// The record written on a route when a valid Choice answer was parsed.
    pub fn record(&self) -> Option<JevRecord> {
        let choice = self.choice.clone()?;
        let probabilities = self.probabilities.clone();
        JevRecord::new(self.answered_model.clone(), Some(choice), probabilities)
            .and_then(|record| {
                record.with_scoring(
                    self.top_probability,
                    self.margin,
                    self.fits_noul,
                    self.confidence,
                )
            })
            .map(|record| record.with_usage(self.input_tokens, self.output_tokens))
            .ok()
    }
}

/// The rules evaluation plus the final decision and Jev trace.
#[derive(Debug, Clone, PartialEq)]
pub struct JevEvaluation {
    pub rules: RulesEvaluation,
    pub decision: RouteDecision,
    pub trace: JevTrace,
}

/// A built question plan: the request body and the candidate id lookup it was
/// built from.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionPlan {
    pub request: SystemOneRequest,
    pub candidates: BTreeMap<String, (EngineKind, String)>,
}

fn criterion_id(row: &CandidateAssessment) -> String {
    format!("{}:{}", row.engine_kind.as_str(), row.model.trim())
}

fn engine_rank(kind: EngineKind) -> usize {
    EngineKind::ALL
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(usize::MAX)
}

fn compare_shortlist(
    request: &RouteRequest<'_>,
    a: &CandidateAssessment,
    b: &CandidateAssessment,
) -> std::cmp::Ordering {
    let primary = match request.mode {
        RouteMode::Priced => a
            .expected_cost_usd
            .unwrap_or(f64::INFINITY)
            .total_cmp(&b.expected_cost_usd.unwrap_or(f64::INFINITY))
            .then_with(|| {
                b.ability
                    .unwrap_or(0.0)
                    .total_cmp(&a.ability.unwrap_or(0.0))
            }),
        RouteMode::Subscription | RouteMode::Unsupported => b
            .strength
            .total_cmp(&a.strength)
            .then_with(|| a.burn.total_cmp(&b.burn)),
    };
    primary
        .then_with(|| engine_rank(a.engine_kind).cmp(&engine_rank(b.engine_kind)))
        .then_with(|| a.model.cmp(&b.model))
}

/// The eligible rules candidates in ranked order, with the rules choice first,
/// capped to [`JEV_MAX_CANDIDATES`]. Ineligible candidates never appear, so Jev
/// can only ever choose from the rules' shortlist.
pub fn ranked_shortlist<'a>(
    request: &RouteRequest<'_>,
    rules: &'a RulesEvaluation,
) -> Vec<&'a CandidateAssessment> {
    let mut eligible: Vec<&CandidateAssessment> = rules
        .candidates
        .iter()
        .filter(|row| row.eligible && !row.model.trim().is_empty())
        .collect();
    eligible.sort_by(|a, b| compare_shortlist(request, a, b));
    if let (Some(engine), Some(model)) = (rules.decision.engine, rules.decision.model.as_deref()) {
        let model = model.trim();
        if let Some(index) = eligible
            .iter()
            .position(|row| row.engine_kind == engine && row.model.trim() == model)
        {
            let chosen = eligible.remove(index);
            eligible.insert(0, chosen);
        }
    }
    eligible.truncate(JEV_MAX_CANDIDATES);
    eligible
}

fn effective_ability(
    request: &RouteRequest<'_>,
    row: &CandidateAssessment,
) -> Option<(f64, String)> {
    if let Some(value) = row.ability {
        return Some((
            value,
            row.ability_source
                .clone()
                .unwrap_or_else(|| "override".to_string()),
        ));
    }
    request
        .abilities
        .lookup(row.engine_kind, row.model.trim())
        .map(|found| (found.ability, format!("snapshot:{}", found.harness_slug)))
}

fn quota_headroom(request: &RouteRequest<'_>) -> Option<f32> {
    request
        .budget
        .and_then(|budget| budget.usage_pct)
        .filter(|usage| usage.is_finite())
        .map(|usage| (100.0 - usage.clamp(0.0, 100.0)).max(0.0))
}

fn criterion_description(
    request: &RouteRequest<'_>,
    row: &CandidateAssessment,
    rules_chosen: bool,
) -> String {
    let model = row.model.trim();
    let mut parts = vec![
        format!("engine {}", row.engine_kind.as_str()),
        format!("model {model}"),
    ];
    match effective_ability(request, row) {
        Some((ability, source)) => {
            parts.push(format!("ability {ability:.4} ({source})"));
        }
        None => parts.push("ability unknown".to_string()),
    }
    match request.mode {
        RouteMode::Priced => {
            if let Some(cost) = row.expected_cost_usd {
                parts.push(format!("expected cost ${cost:.6}"));
            }
            if let Some(input) = row.input_usd_per_mtok {
                parts.push(format!(
                    "usage input ${input:.4}/cached ${:.4}/output ${:.4} per Mtok",
                    row.cached_input_usd_per_mtok.unwrap_or(0.0),
                    row.output_usd_per_mtok.unwrap_or(0.0)
                ));
            }
        }
        RouteMode::Subscription | RouteMode::Unsupported => {
            parts.push(format!(
                "subscription eligible: {}",
                row.subscription_eligible
            ));
            parts.push(format!("subscription burn {:.4}", row.burn));
            parts.push(format!("strength {:.4}", row.strength));
        }
    }
    match row.context_tokens {
        Some(tokens) => parts.push(format!("context limit {tokens} tokens")),
        None => parts.push("context limit unknown".to_string()),
    }
    match quota_headroom(request) {
        Some(remaining) => parts.push(format!("quota headroom {remaining:.1}% remaining")),
        None if request.mode == RouteMode::Subscription => {
            parts.push("quota headroom unknown".to_string());
        }
        None => {}
    }
    if rules_chosen {
        parts.push("preferred by the deterministic rules".to_string());
    }
    parts.join("; ")
}

/// Builds the one System One request for the ranked shortlist: one Choice over
/// the candidate ids plus the companion Noul guard, with a bounded instruction
/// excerpt and routing features as state.
pub fn build_jev_request(
    request: &RouteRequest<'_>,
    shortlist: &[&CandidateAssessment],
    rules_chosen: Option<(EngineKind, &str)>,
    policy: &JevPolicy,
) -> QuestionPlan {
    let max_chars = policy.max_instruction_chars.max(1);
    let total_chars = request.instruction.chars().count();
    let excerpt: String = request.instruction.chars().take(max_chars).collect();
    let truncated = total_chars > max_chars;
    let rules_chosen = rules_chosen.map(|(engine, model)| (engine, model.trim().to_string()));

    let mut criteria = BTreeMap::new();
    let mut candidates_lookup = BTreeMap::new();
    let mut state_candidates = Vec::new();
    for row in shortlist {
        let id = criterion_id(row);
        let chosen_by_rules = rules_chosen.as_ref().is_some_and(|(engine, model)| {
            *engine == row.engine_kind && *model == row.model.trim()
        });
        criteria.insert(
            id.clone(),
            criterion_description(request, row, chosen_by_rules),
        );
        candidates_lookup.insert(id.clone(), (row.engine_kind, row.model.trim().to_string()));
        let ability = effective_ability(request, row);
        state_candidates.push(json!({
            "id": id,
            "engine": row.engine_kind.as_str(),
            "model": row.model.trim(),
            "ability": ability.as_ref().map(|(value, _)| *value),
            "ability_source": ability.as_ref().map(|(_, source)| source.clone()),
            "strength": row.strength,
            "burn": row.burn,
            "subscription_eligible": row.subscription_eligible,
            "expected_cost_usd": row.expected_cost_usd,
            "input_usd_per_mtok": row.input_usd_per_mtok,
            "cached_input_usd_per_mtok": row.cached_input_usd_per_mtok,
            "output_usd_per_mtok": row.output_usd_per_mtok,
            "context_tokens": row.context_tokens,
            "chosen_by_rules": chosen_by_rules,
        }));
    }

    let quota = match request.mode {
        RouteMode::Priced => Value::Null,
        _ => match (request.budget, request.budget_error) {
            (Some(budget), _) => json!({
                "usage_pct": budget.usage_pct,
                "remaining_pct": budget.remaining_pct(),
                "renews_at_ms": budget.renews_at.map(|at| at.millis()),
                "reserve_pct": request.reserve_pct,
                "source": budget.source,
            }),
            (None, Some(error)) => json!({
                "usage_pct": null,
                "remaining_pct": null,
                "renews_at_ms": null,
                "reserve_pct": request.reserve_pct,
                "source": null,
                "budget_error": error.code(),
            }),
            (None, None) => json!({
                "usage_pct": null,
                "remaining_pct": null,
                "renews_at_ms": null,
                "reserve_pct": request.reserve_pct,
                "source": null,
            }),
        },
    };

    let state = json!({
        "work_class": request.work.as_str(),
        "instruction": excerpt,
        "instruction_truncated": truncated,
        "context_tokens": request.context_tokens,
        "mode": request.mode.as_str(),
        "quota": quota,
        "candidates": state_candidates,
    });

    let mut questions = BTreeMap::new();
    let route_instructions = match request.mode {
        RouteMode::Priced => "Choose the single listed candidate that should handle this request. Compare ability, expected usage cost, context fit and engine kind; only the listed candidates are eligible and the active budget mode is priced.".to_string(),
        _ => "Choose the single listed candidate that should handle this request. Compare ability, subscription burn, context fit, engine kind and quota headroom; only the listed candidates are eligible and the active budget mode is subscription.".to_string(),
    };
    questions.insert(
        "route".to_string(),
        JevQuestion::Choice {
            instructions: route_instructions,
            criteria,
        },
    );
    let mut noul_criteria = BTreeMap::new();
    noul_criteria.insert(
        "true".to_string(),
        "At least one listed candidate satisfies the instruction, capability and context needs within the active budget constraints".to_string(),
    );
    noul_criteria.insert(
        "false".to_string(),
        "None of the listed candidates fits the instruction or active budget constraints"
            .to_string(),
    );
    questions.insert(
        "fits".to_string(),
        JevQuestion::Noul {
            instructions: "Does at least one of the listed candidates actually satisfy the instruction's capability and context needs under the active budget constraints?".to_string(),
            criteria: Some(noul_criteria),
        },
    );

    QuestionPlan {
        request: SystemOneRequest {
            model: policy.model.clone(),
            state,
            questions,
        },
        candidates: candidates_lookup,
    }
}

struct ParsedAnswer {
    choice: String,
    reported_confidence: f64,
    probabilities: BTreeMap<String, f64>,
    top_probability: f64,
    margin: f64,
    fits_noul: f64,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

fn parse_response(
    response: &SystemOneResponse,
    plan: &QuestionPlan,
) -> Result<ParsedAnswer, String> {
    let ids: BTreeSet<String> = plan.candidates.keys().cloned().collect();
    let route_answer = response
        .answers
        .get("route")
        .ok_or_else(|| "missing \"route\" answer".to_string())?;
    let (choice, confidence, probabilities) = match route_answer {
        JevAnswer::Choice {
            choice,
            confidence,
            probabilities,
        } => (choice, confidence, probabilities),
        _ => return Err("answer \"route\" was not a Choice answer".to_string()),
    };
    let confidence = confidence
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .ok_or_else(|| "Choice confidence was missing or not finite in [0,1]".to_string())?;
    if !ids.contains(choice) {
        return Err("Choice answer picked an option outside the requested candidates".to_string());
    }
    if probabilities.len() != ids.len() || probabilities.keys().any(|key| !ids.contains(key)) {
        return Err(
            "Choice probabilities did not cover exactly the requested candidates".to_string(),
        );
    }
    let mut sum = 0.0;
    for value in probabilities.values() {
        if !value.is_finite() || !(0.0..=1.0).contains(value) {
            return Err("Choice probabilities were not finite values in [0,1]".to_string());
        }
        sum += value;
    }
    if (sum - 1.0).abs() > PROBABILITY_SUM_TOLERANCE {
        return Err("Choice probabilities did not sum to 1".to_string());
    }
    let top_probability = *probabilities
        .get(choice)
        .expect("choice is in the requested ids and probabilities cover them");
    let second = probabilities
        .iter()
        .filter(|(option, _)| option.as_str() != choice.as_str())
        .map(|(_, value)| *value)
        .fold(0.0_f64, f64::max);
    let margin = ((top_probability - second) * 1_000_000.0).round() / 1_000_000.0;
    let fits_answer = response
        .answers
        .get("fits")
        .ok_or_else(|| "missing \"fits\" answer".to_string())?;
    let fits_noul = match fits_answer {
        JevAnswer::Noul { noul } => noul
            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
            .ok_or_else(|| "fits noul was missing or not finite in [0,1]".to_string())?,
        _ => return Err("answer \"fits\" was not a Noul answer".to_string()),
    };
    let usage = response.usage.as_ref();
    Ok(ParsedAnswer {
        choice: choice.clone(),
        reported_confidence: confidence,
        probabilities: probabilities.clone(),
        top_probability,
        margin,
        fits_noul,
        input_tokens: usage.and_then(|usage| usage.input_tokens),
        output_tokens: usage.and_then(|usage| usage.output_tokens),
    })
}

fn degrade_rules(
    rules: &RouteDecision,
    code: &str,
    detail: &str,
    confidence: Option<f64>,
    jev: Option<JevRecord>,
) -> RouteDecision {
    let mut decision = rules.clone();
    decision.backend = RouteBackend::Rules;
    decision.degraded = Some(code.to_string());
    decision.reason = format!("{}; {code}: {detail}", rules.reason.trim_end_matches('.'));
    decision.confidence = confidence;
    decision.jev = jev;
    decision
}

fn mark_jev_chosen(
    candidates: &mut [CandidateAssessment],
    engine: EngineKind,
    model: &str,
    probabilities: &BTreeMap<String, f64>,
) {
    for row in candidates.iter_mut() {
        row.chosen = false;
        row.notes.retain(|note| !note.starts_with("chosen:"));
        let id = criterion_id(row);
        if row.eligible
            && let Some(probability) = probabilities.get(&id)
        {
            row.notes
                .push(format!("jev_probability: {probability:.3} ({id})"));
        }
    }
    if let Some(row) = candidates
        .iter_mut()
        .find(|row| row.eligible && row.engine_kind == engine && row.model.trim() == model)
    {
        row.chosen = true;
        row.notes.push("chosen: jev_choice".to_string());
    }
}

fn annotate_jev_suggestion(
    candidates: &mut [CandidateAssessment],
    engine: EngineKind,
    model: &str,
    choice: &str,
    top_probability: f64,
) {
    if let Some(row) = candidates
        .iter_mut()
        .find(|row| row.eligible && row.engine_kind == engine && row.model.trim() == model)
    {
        row.notes.push(format!(
            "jev_suggested: {model} ({choice}) at probability {top_probability:.3}, below threshold; rules choice kept"
        ));
    }
}

/// Refines the deterministic rules decision with one Jev System One call.
///
/// The rules always run first and produce the eligible shortlist. If the rules
/// left the engine default, or fewer than two candidates are eligible, Jev is
/// not called and the rules decision stands. Every transport failure, invalid
/// response, low probability, low margin or uncertain companion Noul returns
/// the rules decision with a typed degraded reason recorded.
pub fn evaluate_with_jev(
    request: &RouteRequest<'_>,
    policy: &JevPolicy,
    client: &dyn SystemOne,
) -> JevEvaluation {
    let mut rules = evaluate_rules(request);
    let mut trace = JevTrace::skipped(policy.model.clone());
    if rules.decision.engine.is_none() || rules.decision.model.is_none() {
        trace.notes.push(
            "rules_left_default: the rules produced no eligible choice, so Jev was not asked"
                .to_string(),
        );
        return JevEvaluation {
            decision: rules.decision.clone(),
            rules,
            trace,
        };
    }
    let shortlist = ranked_shortlist(request, &rules);
    if shortlist.len() < 2 {
        trace.notes.push(
            "single_candidate: fewer than two eligible candidates, so Jev was not asked"
                .to_string(),
        );
        return JevEvaluation {
            decision: rules.decision.clone(),
            rules,
            trace,
        };
    }
    let rules_chosen = rules.decision.engine.zip(rules.decision.model.as_deref());
    let plan = build_jev_request(request, &shortlist, rules_chosen, policy);
    trace.called = true;
    trace.model = Some(plan.request.model.clone());

    let response = match client.system_one(&plan.request) {
        Ok(response) => response,
        Err(error) => {
            let code = error.code();
            let detail = error.detail();
            trace.status = JevStatus::Degraded;
            trace.degraded = Some(code.to_string());
            trace.notes.push(format!("{code}: {detail}"));
            let decision = degrade_rules(&rules.decision, code, detail, None, None);
            return JevEvaluation {
                decision,
                rules,
                trace,
            };
        }
    };

    let parsed = match parse_response(&response, &plan) {
        Ok(parsed) => parsed,
        Err(detail) => {
            let code = "jev_invalid_response";
            trace.status = JevStatus::Degraded;
            trace.degraded = Some(code.to_string());
            trace.notes.push(format!("{code}: {detail}"));
            let decision = degrade_rules(&rules.decision, code, &detail, None, None);
            return JevEvaluation {
                decision,
                rules,
                trace,
            };
        }
    };

    let probabilities: BTreeMap<String, f64> = parsed.probabilities.clone();
    let answered_model = response
        .model
        .clone()
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .unwrap_or_else(|| plan.request.model.clone());
    trace.answered_model = Some(answered_model.clone());
    trace.choice = Some(parsed.choice.clone());
    trace.confidence = Some(parsed.reported_confidence);
    trace.top_probability = Some(parsed.top_probability);
    trace.margin = Some(parsed.margin);
    trace.fits_noul = Some(parsed.fits_noul);
    trace.probabilities = probabilities.clone();
    trace.input_tokens = parsed.input_tokens;
    trace.output_tokens = parsed.output_tokens;
    let record = trace.record();
    let (engine, model) = plan
        .candidates
        .get(&parsed.choice)
        .cloned()
        .expect("validated choice is one of the requested candidates");
    trace.engine = Some(engine);
    trace.chosen_model = Some(model.clone());

    let fit_reason = (parsed.fits_noul < policy.min_fits_noul).then(|| {
        format!(
            "fits noul {:.2} is below {:.2}",
            parsed.fits_noul, policy.min_fits_noul
        )
    });
    let probability_reason = (parsed.top_probability < policy.min_probability).then(|| {
        format!(
            "top probability {:.2} for {model} is below {:.2}",
            parsed.top_probability, policy.min_probability
        )
    });
    let margin_reason = (parsed.margin < policy.min_margin).then(|| {
        format!(
            "probability margin {:.2} between {model} and the runner-up is below {:.2}",
            parsed.margin, policy.min_margin
        )
    });
    if let Some(why) = fit_reason.or(probability_reason).or(margin_reason) {
        let code = "jev_low_confidence";
        let detail = format!(
            "Jev suggested {model} ({}) at probability {:.2}: {why}; kept the rules decision",
            parsed.choice, parsed.top_probability
        );
        trace.status = JevStatus::Degraded;
        trace.degraded = Some(code.to_string());
        trace.notes.push(format!("{code}: {detail}"));
        annotate_jev_suggestion(
            &mut rules.candidates,
            engine,
            &model,
            &parsed.choice,
            parsed.top_probability,
        );
        let decision = degrade_rules(
            &rules.decision,
            code,
            &detail,
            Some(parsed.top_probability),
            record,
        );
        return JevEvaluation {
            decision,
            rules,
            trace,
        };
    }

    let reason = format!(
        "jev_choice: Jev ({answered_model}) chose {model} ({}) at probability {:.2} (margin {:.2}, fits noul {:.2}, confidence {:.2}) among {} eligible candidates",
        parsed.choice,
        parsed.top_probability,
        parsed.margin,
        parsed.fits_noul,
        parsed.reported_confidence,
        shortlist.len()
    );
    let mut decision = RouteDecision::chosen(engine, model.clone(), reason.clone());
    decision.backend = RouteBackend::Jev;
    decision.confidence = Some(parsed.top_probability);
    decision.jev = record;
    trace.status = JevStatus::Refined;
    trace.notes.push(reason);
    mark_jev_chosen(&mut rules.candidates, engine, &model, &probabilities);
    JevEvaluation {
        rules,
        decision,
        trace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::EngineCapabilities;
    use crate::route::{
        DEFAULT_RESERVE_PCT, DEFAULT_SPEND_DOWN_HOURS, EngineCandidate, ModelCandidate, WorkClass,
        WorkNeeds, route_by_rules,
    };
    use monkey_domain::Timestamp;

    fn answer(choice: &str, top: f64, other: f64, confidence: f64, noul: f64) -> SystemOneResponse {
        let other_choice = if choice == "omp:synthetic/other" {
            "omp:synthetic/strong"
        } else {
            "omp:synthetic/other"
        };
        let mut probabilities = BTreeMap::new();
        probabilities.insert(choice.to_string(), top);
        probabilities.insert(other_choice.to_string(), other);
        let mut answers = BTreeMap::new();
        answers.insert(
            "route".to_string(),
            JevAnswer::Choice {
                choice: choice.to_string(),
                confidence: Some(confidence),
                probabilities,
            },
        );
        answers.insert("fits".to_string(), JevAnswer::Noul { noul: Some(noul) });
        SystemOneResponse {
            model: Some("jev-1.16.0".to_string()),
            answers,
            usage: Some(JevUsage {
                input_tokens: Some(120),
                output_tokens: Some(4),
            }),
        }
    }

    struct Fixed {
        result: Result<SystemOneResponse, JevError>,
        seen: std::sync::Mutex<Vec<SystemOneRequest>>,
    }

    impl Fixed {
        fn ok(response: SystemOneResponse) -> Fixed {
            Fixed {
                result: Ok(response),
                seen: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn err(error: JevError) -> Fixed {
            Fixed {
                result: Err(error),
                seen: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl SystemOne for Fixed {
        fn system_one(&self, request: &SystemOneRequest) -> Result<SystemOneResponse, JevError> {
            self.seen.lock().unwrap().push(request.clone());
            self.result.clone()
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
                model: "synthetic/other".to_string(),
                strength: 1.0,
                burn: 0.5,
                subscription_eligible: true,
                context_tokens: Some(512_000),
                ability: None,
            },
        ]
    }

    fn request<'a>(budget: &'a crate::route::Budget) -> RouteRequest<'a> {
        let data = crate::data::snapshots();
        RouteRequest {
            work: WorkClass::Dispatch,
            instruction: "fix the failing test",
            context_tokens: Some(12_000),
            needs: WorkNeeds::default(),
            engines: vec![EngineCandidate {
                kind: EngineKind::Omp,
                status: crate::ports::EngineStatus::Ok,
                capabilities: EngineCapabilities::for_kind(EngineKind::Omp),
                configured_default: true,
                default_model: Some("synthetic/strong".to_string()),
                models: models(),
            }],
            budget: Some(budget),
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

    fn budget() -> crate::route::Budget {
        crate::route::Budget {
            usage_pct: Some(20.0),
            renews_at: None,
            limit: Some(100.0),
            source: "synthetic".to_string(),
            fetched_at: None,
        }
    }

    #[test]
    fn the_question_builder_sends_typed_choice_and_noul_with_bounded_state() {
        let quota = budget();
        let long = format!("{}SECRET_TAIL", "x".repeat(2100));
        let mut input = request(&quota);
        input.instruction = &long;
        let rules = evaluate_rules(&input);
        let shortlist = ranked_shortlist(&input, &rules);
        assert_eq!(shortlist.len(), 2);
        let plan = build_jev_request(
            &input,
            &shortlist,
            Some((EngineKind::Omp, "synthetic/strong")),
            &JevPolicy::default(),
        );
        assert_eq!(plan.request.model, "jev-1.16.0");
        let state = &plan.request.state;
        let instruction = state["instruction"].as_str().unwrap();
        assert_eq!(instruction.chars().count(), 2000);
        assert!(!instruction.contains("SECRET_TAIL"));
        assert_eq!(state["instruction_truncated"], true);
        assert_eq!(state["work_class"], "dispatch");
        assert_eq!(state["quota"]["usage_pct"], 20.0);
        assert_eq!(state["quota"]["remaining_pct"], 80.0);
        assert_eq!(state["candidates"].as_array().unwrap().len(), 2);
        let route = plan.request.questions.get("route").unwrap();
        match route {
            JevQuestion::Choice {
                criteria,
                instructions,
            } => {
                assert_eq!(criteria.len(), 2);
                assert!(criteria.contains_key("omp:synthetic/strong"));
                let description = criteria.get("omp:synthetic/strong").unwrap();
                assert!(description.contains("engine omp"), "{description}");
                assert!(description.contains("ability"), "{description}");
                assert!(description.contains("subscription burn"), "{description}");
                assert!(description.contains("quota headroom"), "{description}");
                assert!(instructions.contains("quota headroom"), "{instructions}");
            }
            other => panic!("not a choice: {other:?}"),
        }
        let fits = plan.request.questions.get("fits").unwrap();
        assert!(matches!(fits, JevQuestion::Noul { .. }));
    }

    #[test]
    fn a_confident_answer_refines_the_rules_shortlist_to_a_valid_jevs_choice() {
        let quota = budget();
        let input = request(&quota);
        let rules_decision = route_by_rules(&input);
        assert_eq!(rules_decision.model.as_deref(), Some("synthetic/strong"));
        let client = Fixed::ok(answer("omp:synthetic/other", 0.88, 0.12, 0.76, 0.95));
        let evaluation = evaluate_with_jev(&input, &JevPolicy::default(), &client);
        assert_eq!(evaluation.trace.status, JevStatus::Refined);
        assert!(evaluation.trace.called);
        assert_eq!(evaluation.decision.backend, RouteBackend::Jev);
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("synthetic/other")
        );
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert_eq!(evaluation.decision.degraded, None);
        assert_eq!(evaluation.decision.confidence, Some(0.88));
        assert!(
            evaluation.decision.reason.starts_with("jev_choice:"),
            "{}",
            evaluation.decision.reason
        );
        assert_eq!(
            evaluation.rules.decision.model.as_deref(),
            Some("synthetic/strong"),
            "the rules decision stays visible for the preview"
        );
        let chosen: Vec<&str> = evaluation
            .rules
            .candidates
            .iter()
            .filter(|row| row.chosen)
            .map(|row| row.model.as_str())
            .collect();
        assert_eq!(chosen, vec!["synthetic/other"]);
        let record = evaluation.trace.record().unwrap();
        assert_eq!(record.probabilities().len(), 2);
        assert_eq!(record.model(), Some("jev-1.16.0"));
        let sent = client.seen.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].model, "jev-1.16.0");
        assert_eq!(sent[0].questions.len(), 2);
    }

    #[test]
    fn low_top_probability_and_low_noul_degrade_to_the_rules_decision_with_a_reason() {
        let quota = budget();
        let input = request(&quota);
        let low = Fixed::ok(answer("omp:synthetic/other", 0.55, 0.45, 0.55, 0.95));
        let evaluation = evaluate_with_jev(&input, &JevPolicy::default(), &low);
        assert_eq!(evaluation.trace.status, JevStatus::Degraded);
        assert_eq!(evaluation.decision.backend, RouteBackend::Rules);
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("synthetic/strong")
        );
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_low_confidence")
        );
        assert!(
            evaluation
                .decision
                .reason
                .starts_with("prefer_subscription:")
                && evaluation.decision.reason.contains("jev_low_confidence")
                && evaluation.decision.reason.contains("synthetic/other"),
            "{}",
            evaluation.decision.reason
        );
        assert_eq!(evaluation.decision.confidence, Some(0.55));

        let no_fit = Fixed::ok(answer("omp:synthetic/other", 0.88, 0.12, 0.76, 0.40));
        let evaluation = evaluate_with_jev(&input, &JevPolicy::default(), &no_fit);
        assert_eq!(evaluation.decision.backend, RouteBackend::Rules);
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("synthetic/strong")
        );
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_low_confidence")
        );
        assert!(
            evaluation.decision.reason.contains("fits noul"),
            "{}",
            evaluation.decision.reason
        );
    }

    #[test]
    fn a_low_margin_degrades_even_above_a_lowered_probability_threshold() {
        let quota = budget();
        let mut input = request(&quota);
        input.engines[0].models.push(ModelCandidate {
            engine_kind: None,
            model: "third/model".to_string(),
            strength: 0.5,
            burn: 0.25,
            subscription_eligible: true,
            context_tokens: Some(512_000),
            ability: None,
        });
        let mut response = answer("omp:synthetic/other", 0.44, 0.40, 0.40, 0.95);
        if let JevAnswer::Choice { probabilities, .. } = response.answers.get_mut("route").unwrap()
        {
            probabilities.insert("omp:third/model".to_string(), 0.16);
        }
        let policy = JevPolicy {
            min_probability: 0.40,
            ..JevPolicy::default()
        };
        let evaluation = evaluate_with_jev(&input, &policy, &Fixed::ok(response));
        assert_eq!(evaluation.decision.backend, RouteBackend::Rules);
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_low_confidence")
        );
        assert!(
            evaluation.decision.reason.contains("margin"),
            "{}",
            evaluation.decision.reason
        );
    }

    #[test]
    fn malformed_answers_and_choices_outside_the_shortlist_degrade_without_inventing_a_route() {
        let quota = budget();
        let input = request(&quota);
        let policies = JevPolicy::default();

        let mut missing = answer("omp:synthetic/other", 0.9, 0.1, 0.8, 0.95);
        missing.answers.remove("fits");
        let evaluation = evaluate_with_jev(&input, &policies, &Fixed::ok(missing));
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_invalid_response")
        );
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("synthetic/strong")
        );

        let mut wrong_type = answer("omp:synthetic/other", 0.9, 0.1, 0.8, 0.95);
        wrong_type.answers.insert(
            "fits".to_string(),
            JevAnswer::Choice {
                choice: "x".to_string(),
                confidence: Some(0.9),
                probabilities: BTreeMap::new(),
            },
        );
        let evaluation = evaluate_with_jev(&input, &policies, &Fixed::ok(wrong_type));
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_invalid_response")
        );

        let mut outside = answer("omp:invented/model", 0.9, 0.1, 0.8, 0.95);
        if let JevAnswer::Choice { probabilities, .. } = outside.answers.get_mut("route").unwrap() {
            probabilities.clear();
            probabilities.insert("omp:invented/model".to_string(), 0.9);
            probabilities.insert("omp:synthetic/strong".to_string(), 0.1);
        }
        let evaluation = evaluate_with_jev(&input, &policies, &Fixed::ok(outside));
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_invalid_response")
        );
        assert_eq!(evaluation.decision.backend, RouteBackend::Rules);
        assert_eq!(evaluation.decision.engine, Some(EngineKind::Omp));
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("synthetic/strong")
        );

        let bad_sum = answer("omp:synthetic/other", 0.6, 0.3, 0.6, 0.9);
        let evaluation = evaluate_with_jev(&input, &policies, &Fixed::ok(bad_sum));
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("jev_invalid_response")
        );
    }

    #[test]
    fn every_adapter_error_maps_to_a_typed_degraded_reason() {
        let quota = budget();
        let input = request(&quota);
        let cases = [
            (JevError::NotConfigured, "jev_not_configured"),
            (JevError::KeyRejected("insecure"), "jev_key_rejected"),
            (JevError::Unreachable, "jev_unreachable"),
            (JevError::Timeout, "jev_unreachable"),
            (JevError::AuthRejected, "jev_auth_rejected"),
            (JevError::RequestRejected, "jev_request_rejected"),
            (JevError::RateLimited, "jev_rate_limited"),
            (JevError::Overloaded, "jev_overloaded"),
            (JevError::UpstreamError, "jev_upstream_error"),
            (JevError::Malformed, "jev_invalid_response"),
        ];
        for (error, code) in cases {
            let evaluation =
                evaluate_with_jev(&input, &JevPolicy::default(), &Fixed::err(error.clone()));
            assert_eq!(evaluation.decision.backend, RouteBackend::Rules);
            assert_eq!(
                evaluation.decision.model.as_deref(),
                Some("synthetic/strong")
            );
            assert_eq!(
                evaluation.decision.degraded.as_deref(),
                Some(code),
                "{error:?}"
            );
            assert!(
                evaluation.decision.reason.contains(code),
                "{error:?} -> {}",
                evaluation.decision.reason
            );
            assert_eq!(evaluation.trace.degraded.as_deref(), Some(code));
            assert_eq!(evaluation.trace.status, JevStatus::Degraded);
        }
    }

    #[test]
    fn a_single_eligible_candidate_skips_jev_and_keeps_the_rules_choice() {
        let quota = budget();
        let mut models = models();
        models[1].subscription_eligible = false;
        let data = crate::data::snapshots();
        let input = RouteRequest {
            engines: vec![EngineCandidate {
                kind: EngineKind::Omp,
                status: crate::ports::EngineStatus::Ok,
                capabilities: EngineCapabilities::for_kind(EngineKind::Omp),
                configured_default: true,
                default_model: Some("synthetic/strong".to_string()),
                models,
            }],
            work: WorkClass::Dispatch,
            instruction: "fix",
            context_tokens: Some(1_000),
            needs: WorkNeeds::default(),
            budget: Some(&quota),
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
        };
        let client = Fixed::ok(answer("omp:synthetic/other", 0.9, 0.1, 0.8, 0.95));
        let evaluation = evaluate_with_jev(&input, &JevPolicy::default(), &client);
        assert_eq!(evaluation.trace.status, JevStatus::Skipped);
        assert!(!evaluation.trace.called);
        assert!(client.seen.lock().unwrap().is_empty());
        assert_eq!(evaluation.decision.backend, RouteBackend::Rules);
        assert_eq!(
            evaluation.decision.model.as_deref(),
            Some("synthetic/strong")
        );
        assert_eq!(evaluation.decision.degraded, None);
    }

    #[test]
    fn when_the_rules_leave_the_default_jev_is_not_called() {
        let quota = crate::route::Budget {
            usage_pct: Some(100.0),
            renews_at: None,
            limit: Some(100.0),
            source: "synthetic".to_string(),
            fetched_at: None,
        };
        let input = request(&quota);
        let client = Fixed::ok(answer("omp:synthetic/other", 0.9, 0.1, 0.8, 0.95));
        let evaluation = evaluate_with_jev(&input, &JevPolicy::default(), &client);
        assert!(!evaluation.trace.called);
        assert!(client.seen.lock().unwrap().is_empty());
        assert_eq!(
            evaluation.decision.degraded.as_deref(),
            Some("quota_exhausted")
        );
        assert_eq!(evaluation.decision.model, None);
    }
}
