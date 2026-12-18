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
    resolution: AskResolution,
    answered_at: Option<Timestamp>,
    declined_at: Option<Timestamp>,
}

impl Ask {
    pub fn new(
        id: Id,
        at: Timestamp,
        title: impl Into<String>,
        detail: Option<String>,
        options: Vec<String>,
    ) -> Result<Ask, DomainError> {
        let title = title.into().trim().to_string();
        if title.is_empty() {
            return Err(DomainError::invalid("an ask needs a title"));
        }
        if options.iter().any(|option| option.trim().is_empty()) {
            return Err(DomainError::invalid("an ask's options cannot be empty"));
        }
        Ok(Ask {
            id,
            at,
            title,
            detail: detail.filter(|detail| !detail.trim().is_empty()),
            options,
            resolution: AskResolution::Open,
            answered_at: None,
            declined_at: None,
        })
    }

    /// Rebuilds an ask read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        at: Timestamp,
        title: impl Into<String>,
        detail: Option<String>,
        options: Vec<String>,
        resolution: AskResolution,
    ) -> Result<Ask, DomainError> {
        let mut ask = Ask::new(id, at, title, detail, options)?;
        ask.resolution = resolution;
        Ok(ask)
    }

    /// Carries decision times read from storage. An ask is answered or declined,
    /// never both; a time on the wrong resolution is dropped, and old rows with
    /// no recorded time keep `None`.
    pub fn with_decision(
        mut self,
        answered_at: Option<Timestamp>,
        declined_at: Option<Timestamp>,
    ) -> Ask {
        self.answered_at = match self.resolution {
            AskResolution::Answered(_) => answered_at,
            _ => None,
        };
        self.declined_at = match self.resolution {
            AskResolution::Declined => declined_at,
            _ => None,
        };
        self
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

    pub fn resolution(&self) -> &AskResolution {
        &self.resolution
    }

    /// When the person answered, if it was answered after Monkey recorded
    /// decision times. Old rows keep `None`.
    pub fn answered_at(&self) -> Option<Timestamp> {
        self.answered_at
    }

    /// When the person declined, if it was declined after Monkey recorded
    /// decision times. Old rows keep `None`.
    pub fn declined_at(&self) -> Option<Timestamp> {
        self.declined_at
    }

    /// Answers an open ask. An offer list makes its own options the only answers.
    pub fn answer(&mut self, value: impl Into<String>, at: Timestamp) -> Result<(), DomainError> {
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
        self.answered_at = Some(at);
        self.declined_at = None;
        Ok(())
    }

    /// Turns the ask down: the engine does not run what it asked about.
    pub fn decline(&mut self, at: Timestamp) -> Result<(), DomainError> {
        if !self.resolution.is_open() {
            return Err(DomainError::invalid(format!("ask {} is closed", self.id)));
        }
        self.resolution = AskResolution::Declined;
        self.declined_at = Some(at);
        self.answered_at = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> Id {
        Id::parse(value).unwrap()
    }

    fn question() -> Ask {
        Ask::new(
            id("a1"),
            Timestamp::from_millis(1),
            "Which branch?",
            Some("main or release".to_string()),
            vec!["main".into(), "release".into()],
        )
        .unwrap()
    }

    #[test]
    fn an_ask_starts_open_and_takes_only_what_it_offered() {
        let mut ask = question();
        assert!(ask.resolution().is_open());
        assert_eq!(ask.answered_at(), None);
        assert_eq!(ask.declined_at(), None);
        assert!(ask.answer("Maybe", Timestamp::from_millis(2)).is_err(), "not an offered answer");
        ask.answer("main", Timestamp::from_millis(6)).unwrap();
        assert_eq!(ask.resolution().answer(), Some("main"));
        assert_eq!(ask.answered_at(), Some(Timestamp::from_millis(6)));
        assert_eq!(ask.declined_at(), None);
        assert!(ask.answer("release", Timestamp::from_millis(7)).is_err(), "an answered ask is closed");
    }

    #[test]
    fn a_question_with_no_options_takes_free_text() {
        let mut ask = Ask::new(id("a3"), Timestamp::from_millis(1), "Name it", None, vec![])
            .unwrap();
        ask.answer("  anything  ", Timestamp::from_millis(2)).unwrap();
        assert_eq!(ask.resolution().answer(), Some("anything"));
        let mut closed = ask.clone();
        assert!(closed.answer(" ", Timestamp::from_millis(3)).is_err());
        assert!(
            Ask::new(id("a2"), Timestamp::from_millis(1), "  ", None, vec![]).is_err(),
            "an ask needs a title"
        );
    }

    #[test]
    fn an_ask_can_be_declined_once() {
        let mut ask = question();
        ask.decline(Timestamp::from_millis(9)).unwrap();
        assert_eq!(ask.resolution(), &AskResolution::Declined);
        assert_eq!(ask.declined_at(), Some(Timestamp::from_millis(9)));
        assert_eq!(ask.answered_at(), None);
        assert!(ask.decline(Timestamp::from_millis(10)).is_err());
    }

    #[test]
    fn restored_decision_times_only_attach_to_their_own_resolution() {
        let answered = Ask::restore(
            id("a4"),
            Timestamp::from_millis(1),
            "Which branch?",
            None,
            vec!["main".into()],
            AskResolution::Answered("main".into()),
        )
        .unwrap()
        .with_decision(Some(Timestamp::from_millis(5)), Some(Timestamp::from_millis(6)));
        assert_eq!(answered.answered_at(), Some(Timestamp::from_millis(5)));
        assert_eq!(answered.declined_at(), None);
        let declined = Ask::restore(
            id("a5"),
            Timestamp::from_millis(1),
            "Which branch?",
            None,
            vec!["main".into()],
            AskResolution::Declined,
        )
        .unwrap()
        .with_decision(Some(Timestamp::from_millis(5)), Some(Timestamp::from_millis(6)));
        assert_eq!(declined.answered_at(), None);
        assert_eq!(declined.declined_at(), Some(Timestamp::from_millis(6)));
    }
}
