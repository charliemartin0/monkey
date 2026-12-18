//! How routing chose a model for one piece of work.

use std::collections::BTreeMap;

use crate::DomainError;

/// Which backend made a route decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteBackend {
    Rules,
    Jev,
}

impl RouteBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            RouteBackend::Rules => "rules",
            RouteBackend::Jev => "jev",
        }
    }

    pub fn parse(value: &str) -> Option<RouteBackend> {
        match value.trim() {
            "rules" => Some(RouteBackend::Rules),
            "jev" => Some(RouteBackend::Jev),
            _ => None,
        }
    }
}

/// Evidence from one Jev System One answer attached to a route record: the
/// answered model, the suggested candidate, the probability summary and the
/// companion noul. These are the model's reported numbers, stored for
/// explanation only; the decision itself is already fixed on the record.
#[derive(Debug, Clone, PartialEq)]
pub struct JevRecord {
    model: Option<String>,
    choice: Option<String>,
    top_probability: Option<f64>,
    margin: Option<f64>,
    fits_noul: Option<f64>,
    reported_confidence: Option<f64>,
    probabilities: BTreeMap<String, f64>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

impl JevRecord {
    pub fn new(
        model: Option<String>,
        choice: Option<String>,
        probabilities: BTreeMap<String, f64>,
    ) -> Result<JevRecord, DomainError> {
        let model = model
            .map(|model| model.trim().to_string())
            .filter(|model| !model.is_empty());
        let choice = choice
            .map(|choice| choice.trim().to_string())
            .filter(|choice| !choice.is_empty());
        for (option, probability) in &probabilities {
            if option.trim().is_empty() || !valid_probability(*probability) {
                return Err(DomainError::invalid(
                    "Jev probabilities need named options and finite values in [0,1]",
                ));
            }
        }
        Ok(JevRecord {
            model,
            choice,
            top_probability: None,
            margin: None,
            fits_noul: None,
            reported_confidence: None,
            probabilities,
            input_tokens: None,
            output_tokens: None,
        })
    }

    pub fn with_scoring(
        mut self,
        top_probability: Option<f64>,
        margin: Option<f64>,
        fits_noul: Option<f64>,
        reported_confidence: Option<f64>,
    ) -> Result<JevRecord, DomainError> {
        let check = |value: Option<f64>, what: &str| match value {
            Some(value) if !valid_probability(value) => Err(DomainError::invalid(format!(
                "Jev {what} must be finite and in [0,1]"
            ))),
            other => Ok(other),
        };
        self.top_probability = check(top_probability, "top probability")?;
        self.margin = check(margin, "margin")?;
        self.fits_noul = check(fits_noul, "fits noul")?;
        self.reported_confidence = check(reported_confidence, "confidence")?;
        Ok(self)
    }

    pub fn with_usage(mut self, input_tokens: Option<u64>, output_tokens: Option<u64>) -> JevRecord {
        self.input_tokens = input_tokens;
        self.output_tokens = output_tokens;
        self
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn choice(&self) -> Option<&str> {
        self.choice.as_deref()
    }

    pub fn top_probability(&self) -> Option<f64> {
        self.top_probability
    }

    pub fn margin(&self) -> Option<f64> {
        self.margin
    }

    pub fn fits_noul(&self) -> Option<f64> {
        self.fits_noul
    }

    pub fn reported_confidence(&self) -> Option<f64> {
        self.reported_confidence
    }

    pub fn probabilities(&self) -> &BTreeMap<String, f64> {
        &self.probabilities
    }

    pub fn input_tokens(&self) -> Option<u64> {
        self.input_tokens
    }

    pub fn output_tokens(&self) -> Option<u64> {
        self.output_tokens
    }
}

/// What routing chose for a dispatch: the model (or none, leaving the engine's
/// configured default), why, which backend decided, and how it degraded when it
/// did not route.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteRecord {
    model: Option<String>,
    engine: Option<String>,
    reason: String,
    backend: RouteBackend,
    degraded: Option<String>,
    abilities_version: Option<String>,
    prices_version: Option<String>,
    confidence: Option<f64>,
    jev: Option<JevRecord>,
}

impl RouteRecord {
    pub fn new(
        model: Option<String>,
        reason: impl Into<String>,
        backend: RouteBackend,
        degraded: Option<String>,
    ) -> Result<RouteRecord, DomainError> {
        let model = match model {
            Some(model) => {
                let model = model.trim().to_string();
                if model.is_empty() {
                    return Err(DomainError::invalid("a routed model cannot be empty"));
                }
                Some(model)
            }
            None => None,
        };
        let reason = reason.into().trim().to_string();
        if reason.is_empty() {
            return Err(DomainError::invalid("a route decision needs a reason"));
        }
        let degraded = degraded
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        Ok(RouteRecord {
            model,
            engine: None,
            reason,
            backend,
            degraded,
            abilities_version: None,
            prices_version: None,
            confidence: None,
            jev: None,
        })
    }

    /// Records the engine kind the chosen model runs on; absent or blank leaves
    /// the configured engine kind in place.
    pub fn with_engine(mut self, engine: impl Into<String>) -> RouteRecord {
        let engine = engine.into().trim().to_string();
        if !engine.is_empty() {
            self.engine = Some(engine);
        }
        self
    }

    /// Records which embedded ability and price snapshots the decision used.
    pub fn with_snapshot_versions(
        mut self,
        abilities_version: impl Into<String>,
        prices_version: impl Into<String>,
    ) -> RouteRecord {
        let abilities = abilities_version.into().trim().to_string();
        let prices = prices_version.into().trim().to_string();
        if !abilities.is_empty() {
            self.abilities_version = Some(abilities);
        }
        if !prices.is_empty() {
            self.prices_version = Some(prices);
        }
        self
    }

    /// Records Jev's confidence and answer evidence when the Jev backend
    /// answered. Values outside [0,1] are dropped so a record never carries
    /// impossible probabilities.
    pub fn with_jev(mut self, confidence: Option<f64>, jev: Option<JevRecord>) -> RouteRecord {
        self.confidence = confidence.filter(|value| valid_probability(*value));
        self.jev = jev;
        self
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn engine(&self) -> Option<&str> {
        self.engine.as_deref()
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    pub fn backend(&self) -> RouteBackend {
        self.backend
    }

    pub fn degraded(&self) -> Option<&str> {
        self.degraded.as_deref()
    }

    pub fn abilities_version(&self) -> Option<&str> {
        self.abilities_version.as_deref()
    }

    pub fn prices_version(&self) -> Option<&str> {
        self.prices_version.as_deref()
    }

    pub fn confidence(&self) -> Option<f64> {
        self.confidence
    }

    pub fn jev(&self) -> Option<&JevRecord> {
        self.jev.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_record_needs_a_reason_and_a_nonempty_model_when_chosen() {
        assert!(RouteRecord::new(None, "  ", RouteBackend::Rules, None).is_err());
        assert!(RouteRecord::new(Some("  ".into()), "why", RouteBackend::Rules, None).is_err());
        let record = RouteRecord::new(
            Some(" synthetic/strong ".into()),
            " prefer_subscription ",
            RouteBackend::Rules,
            Some("  ".into()),
        )
        .unwrap();
        assert_eq!(record.model(), Some("synthetic/strong"));
        assert_eq!(record.engine(), None);
        let with_engine = record.clone().with_engine(" claude-code ");
        assert_eq!(with_engine.engine(), Some("claude-code"));
        assert_eq!(record.clone().with_engine("  ").engine(), None);
        assert_eq!(record.reason(), "prefer_subscription");
        assert_eq!(record.backend().as_str(), "rules");
        assert_eq!(record.degraded(), None);
        assert_eq!(record.abilities_version(), None);
        assert_eq!(record.prices_version(), None);
        let with_snapshots = record.with_snapshot_versions(
            " aa-coding-agents-2026-12-18 ",
            " synthetic-prices-2026-12-18 ",
        );
        assert_eq!(
            with_snapshots.abilities_version(),
            Some("aa-coding-agents-2026-12-18")
        );
        assert_eq!(
            with_snapshots.prices_version(),
            Some("synthetic-prices-2026-12-18")
        );
        assert_eq!(RouteBackend::parse("rules"), Some(RouteBackend::Rules));
        assert_eq!(RouteBackend::parse("nope"), None);
    }

    #[test]
    fn jev_records_validate_probabilities_and_attach_to_route_records() {
        let mut probabilities = BTreeMap::new();
        probabilities.insert("omp:a".to_string(), 0.8);
        probabilities.insert("omp:b".to_string(), 0.2);
        let jev = JevRecord::new(
            Some("jev-1.16.0".into()),
            Some("omp:a".into()),
            probabilities.clone(),
        )
        .unwrap();
        assert_eq!(jev.model(), Some("jev-1.16.0"));
        assert_eq!(jev.choice(), Some("omp:a"));
        assert_eq!(jev.probabilities().len(), 2);
        let scored = jev
            .with_scoring(Some(0.8), Some(0.6), Some(0.95), Some(0.75))
            .unwrap()
            .with_usage(Some(10), Some(2));
        assert_eq!(scored.top_probability(), Some(0.8));
        assert_eq!(scored.margin(), Some(0.6));
        assert_eq!(scored.fits_noul(), Some(0.95));
        assert_eq!(scored.reported_confidence(), Some(0.75));
        assert_eq!(scored.input_tokens(), Some(10));
        assert_eq!(scored.output_tokens(), Some(2));
        assert!(
            JevRecord::new(
                None,
                None,
                BTreeMap::from([("omp:a".to_string(), 1.5)])
            )
            .is_err()
        );
        assert!(
            scored
                .clone()
                .with_scoring(Some(f64::NAN), None, None, None)
                .is_err()
        );
        let record = RouteRecord::new(
            Some("omp:a".into()),
            "jev_choice",
            RouteBackend::Jev,
            None,
        )
        .unwrap()
        .with_jev(Some(0.8), Some(scored));
        assert_eq!(record.confidence(), Some(0.8));
        assert_eq!(record.jev().unwrap().choice(), Some("omp:a"));
        let invalid = record.clone().with_jev(Some(2.0), None);
        assert_eq!(invalid.confidence(), None);
        assert!(invalid.jev().is_none());
    }
}
