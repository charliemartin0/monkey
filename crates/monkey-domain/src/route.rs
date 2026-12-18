//! How routing chose a model for one piece of work.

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

/// What routing chose for a dispatch: the model (or none, leaving the engine's
/// configured default), why, which backend decided, and how it degraded when it
/// did not route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteRecord {
    model: Option<String>,
    reason: String,
    backend: RouteBackend,
    degraded: Option<String>,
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
            reason,
            backend,
            degraded,
        })
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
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
        assert_eq!(record.reason(), "prefer_subscription");
        assert_eq!(record.backend().as_str(), "rules");
        assert_eq!(record.degraded(), None);
        assert_eq!(RouteBackend::parse("rules"), Some(RouteBackend::Rules));
        assert_eq!(RouteBackend::parse("nope"), None);
    }
}
