//! The engine session a thread is bound to.
//!
//! It is minted once, when the thread is created, and never changes: the engine
//! addresses its own history by this id, so a second one would be a second
//! conversation. Nothing a model says can reach it.

use std::fmt;

use crate::DomainError;

/// A lowercase UUID: `8-4-4-4-12` hex digits with hyphens.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(String);

impl SessionId {
    /// Accepts one lowercase UUID and nothing else, so no later layer has to
    /// remember what the engine will take.
    pub fn parse(value: impl Into<String>) -> Result<SessionId, DomainError> {
        let value = value.into();
        let bytes = value.as_bytes();
        let shape = [8, 4, 4, 4, 12];
        let expected: usize = shape.iter().sum::<usize>() + shape.len() - 1;
        if bytes.len() != expected {
            return Err(invalid(&value));
        }
        let mut index = 0;
        for (part, length) in shape.iter().enumerate() {
            if part > 0 {
                if bytes[index] != b'-' {
                    return Err(invalid(&value));
                }
                index += 1;
            }
            for _ in 0..*length {
                if !bytes[index].is_ascii_hexdigit() || bytes[index].is_ascii_uppercase() {
                    return Err(invalid(&value));
                }
                index += 1;
            }
        }
        Ok(SessionId(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn invalid(value: &str) -> DomainError {
    DomainError::invalid(format!(
        "{value:?} is not a session id: a lowercase UUID is required"
    ))
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_is_one_lowercase_uuid() {
        assert!(SessionId::parse("23557197-b940-4ce3-9c74-aa101cb9e432").is_ok());
        for bad in [
            "",
            "thread-1",
            "23557197-b940-4ce3-9c74-aa101cb9e43",
            "23557197B940-4ce3-9c74-aa101cb9e432",
            "23557197-b940-4ce3-9c74_aa101cb9e432",
            "23557197-b9404ce3-9c74-aa101cb9e432",
        ] {
            assert!(SessionId::parse(bad).is_err(), "{bad:?} must be refused");
        }
    }
}
