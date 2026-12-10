//! Identity. An id is opaque to the model, a single path-safe component to the
//! store, and never invented by the model.

use std::fmt;

use crate::DomainError;

/// A project, thread, plan, annotation or entry id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(String);

impl Id {
    /// Accepts lowercase letters, digits, `-` and `_`, up to 64 characters.
    ///
    /// Anything that could escape a directory or read as two ids is refused here,
    /// so no later layer has to remember to check.
    pub fn parse(value: impl Into<String>) -> Result<Id, DomainError> {
        let value = value.into();
        if value.is_empty() {
            return Err(DomainError::invalid("an id cannot be empty"));
        }
        if value.len() > 64 {
            return Err(DomainError::invalid("an id cannot be longer than 64 bytes"));
        }
        if !value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(DomainError::invalid(format!(
                "{value:?} is not an id: lowercase letters, digits, - and _ only"
            )));
        }
        Ok(Id(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_accept_one_path_component_and_nothing_clever() {
        for good in ["a", "01j9x", "plan-2", "with_underscore"] {
            assert!(Id::parse(good).is_ok(), "{good}");
        }
        for bad in ["", "..", "../x", "A", "a/b", "a.b", "a b", &"x".repeat(65)] {
            assert!(Id::parse(bad).is_err(), "{bad:?} must be refused");
        }
    }
}
