//! An issue: the unit of work a captain files. A title, a body, and where it stands.
//!
//! An issue is not a ticket and not a task. A captain files it, it has three states, and
//! nothing here knows how it is stored or shown.

use crate::{DomainError, Id};

/// Where an issue stands. Three states, no lanes, no estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueStatus {
    Todo,
    InProgress,
    Done,
}

impl IssueStatus {
    /// The words the window shows.
    pub fn label(self) -> &'static str {
        match self {
            IssueStatus::Todo => "Todo",
            IssueStatus::InProgress => "In progress",
            IssueStatus::Done => "Done",
        }
    }

    /// Reads a status. Only the three there are.
    pub fn parse(value: &str) -> Result<IssueStatus, DomainError> {
        match value {
            "todo" => Ok(IssueStatus::Todo),
            "in_progress" => Ok(IssueStatus::InProgress),
            "done" => Ok(IssueStatus::Done),
            other => Err(DomainError::invalid(format!(
                "{other:?} is not an issue status: todo, in_progress or done"
            ))),
        }
    }

    /// The status as the wire and the store write it.
    pub fn as_str(self) -> &'static str {
        match self {
            IssueStatus::Todo => "todo",
            IssueStatus::InProgress => "in_progress",
            IssueStatus::Done => "done",
        }
    }
}

/// One issue: its identity, its title, where it stands, and its body.
///
/// `external` is reserved for a future ticket in some other tracker. Nothing
/// in this crate writes it, and it is not a Jira integration.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    id: Id,
    captain: Id,
    title: String,
    status: IssueStatus,
    body: String,
    external: Option<String>,
}

impl Issue {
    /// A new issue, filed by a captain, in Todo, with a title someone can read.
    pub fn new(
        id: Id,
        captain: Id,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Result<Issue, DomainError> {
        let title = checked(title.into())?;
        Ok(Issue {
            id,
            captain,
            title,
            status: IssueStatus::Todo,
            body: body.into(),
            external: None,
        })
    }

    /// Rebuilds an issue read from storage, in whatever state it was left.
    pub fn restore(
        id: Id,
        captain: Id,
        title: impl Into<String>,
        status: IssueStatus,
        body: impl Into<String>,
    ) -> Result<Issue, DomainError> {
        let title = checked(title.into())?;
        Ok(Issue {
            id,
            captain,
            title,
            status,
            body: body.into(),
            external: None,
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The captain that filed it.
    pub fn captain(&self) -> &Id {
        &self.captain
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> IssueStatus {
        self.status
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    /// A future external ticket id. Always absent until a later slice fills it.
    pub fn external(&self) -> Option<&str> {
        self.external.as_deref()
    }

    /// Rebuilds the reserved external id a file stored. Empty is the same as
    /// absent. This slice never calls it with a value.
    pub fn with_external(mut self, external: Option<String>) -> Issue {
        self.external = external
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        self
    }

    /// Moving an issue between the three states is always allowed; there is no gate on it.
    pub fn set_status(&mut self, status: IssueStatus) {
        self.status = status;
    }
}

fn checked(title: String) -> Result<String, DomainError> {
    let title = title.trim().to_string();
    if title.is_empty() {
        return Err(DomainError::invalid("an issue needs a title"));
    }
    Ok(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_issue_starts_in_todo_and_moves_between_three_states() {
        let mut issue =
            Issue::new(Id::parse("i1").unwrap(), Id::parse("c1").unwrap(), "  Draw the parts  ", "")
                .unwrap();
        assert_eq!(issue.captain(), &Id::parse("c1").unwrap(), "the captain that filed it");
        assert_eq!(issue.title(), "Draw the parts");
        assert_eq!(issue.status(), IssueStatus::Todo);
        assert_eq!(issue.external(), None, "an external ticket is not this slice");
        issue.set_status(IssueStatus::InProgress);
        assert_eq!(issue.status(), IssueStatus::InProgress);
        assert_eq!(issue.status().label(), "In progress");
        issue.set_status(IssueStatus::Done);
        assert_eq!(issue.status(), IssueStatus::Done);
    }

    #[test]
    fn an_issue_without_a_title_is_refused() {
        assert!(
            Issue::new(Id::parse("i1").unwrap(), Id::parse("c1").unwrap(), "   ", "body").is_err()
        );
        assert!(
            Issue::restore(Id::parse("i1").unwrap(), Id::parse("c1").unwrap(), "", IssueStatus::Done, "")
                .is_err()
        );
    }

    #[test]
    fn a_status_reads_back_as_the_word_it_was_written_as() {
        for status in [IssueStatus::Todo, IssueStatus::InProgress, IssueStatus::Done] {
            assert_eq!(IssueStatus::parse(status.as_str()).unwrap(), status);
            assert!(!status.label().is_empty());
        }
        assert!(IssueStatus::parse("blocked").is_err());
    }
}
