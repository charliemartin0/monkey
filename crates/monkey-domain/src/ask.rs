//! A captain asking the person to decide something mid-turn.
//!
//! The engine blocks until the ask is answered, so an ask is a record with a
//! resolution: open, answered with one of its options, or declined.

use crate::{DomainError, Id, Timestamp};

/// What became of an ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskResolution {
    /// Still waiting for the person.
    Open,
    /// Answered with the value the person chose.
    Answered(String),
    /// Turned down, so the engine does not run the thing it asked about.
    Declined,
}

impl AskResolution {
    pub fn is_open(&self) -> bool {
        matches!(self, AskResolution::Open)
    }

    pub fn answer(&self) -> Option<&str> {
        match self {
            AskResolution::Answered(answer) => Some(answer),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AskResolution::Open => "open",
            AskResolution::Answered(_) => "answered",
            AskResolution::Declined => "declined",
        }
    }
}

/// One question from the engine, awaiting the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    id: Id,
    at: Timestamp,
    title: String,
    detail: Option<String>,
    options: Vec<String>,
    approval: bool,
    resolution: AskResolution,
}

impl Ask {
    pub fn new(
        id: Id,
        at: Timestamp,
        title: impl Into<String>,
        detail: Option<String>,
        options: Vec<String>,
        approval: bool,
    ) -> Result<Ask, DomainError> {
        let title = title.into().trim().to_string();
        if title.is_empty() {
            return Err(DomainError::invalid("an ask needs a title"));
        }
        if options.iter().any(|option| option.trim().is_empty()) {
            return Err(DomainError::invalid("an ask's options cannot be empty"));
        }
        if approval && options.is_empty() {
            return Err(DomainError::invalid(
                "a permission ask needs at least one option",
            ));
        }
        Ok(Ask {
            id,
            at,
            title,
            detail: detail.filter(|detail| !detail.trim().is_empty()),
            options,
            approval,
            resolution: AskResolution::Open,
        })
    }

    /// Rebuilds an ask read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        at: Timestamp,
        title: impl Into<String>,
        detail: Option<String>,
        options: Vec<String>,
        approval: bool,
        resolution: AskResolution,
    ) -> Result<Ask, DomainError> {
        let mut ask = Ask::new(id, at, title, detail, options, approval)?;
        ask.resolution = resolution;
        Ok(ask)
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn at(&self) -> Timestamp {
        self.at
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    pub fn options(&self) -> &[String] {
        &self.options
    }

    /// Whether this is a permission request rather than a question.
    pub fn is_approval(&self) -> bool {
        self.approval
    }

    pub fn resolution(&self) -> &AskResolution {
        &self.resolution
    }

    /// Answers an open ask. An offer list makes its own options the only answers.
    pub fn answer(&mut self, value: impl Into<String>) -> Result<(), DomainError> {
        if !self.resolution.is_open() {
            return Err(DomainError::invalid(format!("ask {} is closed", self.id)));
        }
        let value = value.into();
        let value = value.trim().to_string();
        if value.is_empty() {
            return Err(DomainError::invalid("an answer cannot be empty"));
        }
        if !self.options.is_empty() && !self.options.iter().any(|option| option == &value) {
            return Err(DomainError::invalid(format!(
                "{value:?} is not one of the offered answers"
            )));
        }
        self.resolution = AskResolution::Answered(value);
        Ok(())
    }

    /// Turns the ask down: the engine does not run what it asked about.
    pub fn decline(&mut self) -> Result<(), DomainError> {
        if !self.resolution.is_open() {
            return Err(DomainError::invalid(format!("ask {} is closed", self.id)));
        }
        self.resolution = AskResolution::Declined;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> Id {
        Id::parse(value).unwrap()
    }

    fn approval() -> Ask {
        Ask::new(
            id("a1"),
            Timestamp::from_millis(1),
            "Allow tool: bash",
            Some("Command: echo hi".to_string()),
            vec!["Approve".into(), "Deny".into()],
            true,
        )
        .unwrap()
    }

    #[test]
    fn an_ask_starts_open_and_takes_only_what_it_offered() {
        let mut ask = approval();
        assert!(ask.resolution().is_open());
        assert!(ask.answer("Maybe").is_err(), "not an offered answer");
        ask.answer("Approve").unwrap();
        assert_eq!(ask.resolution().answer(), Some("Approve"));
        assert!(ask.answer("Deny").is_err(), "an answered ask is closed");
    }

    #[test]
    fn a_permission_ask_needs_options_and_a_question_needs_free_text() {
        assert!(
            Ask::new(
                id("a2"),
                Timestamp::from_millis(1),
                "Allow?",
                None,
                vec![],
                true
            )
            .is_err()
        );
        let mut ask = Ask::new(id("a3"), Timestamp::from_millis(1), "Name it", None, vec![], false)
            .unwrap();
        ask.answer("  anything  ").unwrap();
        assert_eq!(ask.resolution().answer(), Some("anything"));
        let mut closed = ask.clone();
        assert!(closed.answer(" ").is_err());
    }

    #[test]
    fn an_ask_can_be_declined_once() {
        let mut ask = approval();
        ask.decline().unwrap();
        assert_eq!(ask.resolution(), &AskResolution::Declined);
        assert!(ask.decline().is_err());
    }
}
