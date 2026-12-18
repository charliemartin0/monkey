//! An issue: the unit of work a bot files. A title, a description, and where it stands.
//!
//! An issue is not a ticket and not a task. A bot files it, a bot works it, and
//! nothing here knows how it is stored, shown, or fetched from GitHub.

use crate::{DomainError, Id, Timestamp};

/// Where an issue stands. The small Jira-like set, no lanes and no estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueStatus {
    Todo,
    InProgress,
    InReview,
    Done,
    Canceled,
}

impl IssueStatus {
    /// The words a person reads.
    pub fn label(self) -> &'static str {
        match self {
            IssueStatus::Todo => "Todo",
            IssueStatus::InProgress => "In progress",
            IssueStatus::InReview => "In review",
            IssueStatus::Done => "Done",
            IssueStatus::Canceled => "Canceled",
        }
    }

    /// Reads a status. `cancelled` is the same state as `canceled`.
    pub fn parse(value: &str) -> Result<IssueStatus, DomainError> {
        match value {
            "todo" => Ok(IssueStatus::Todo),
            "in_progress" => Ok(IssueStatus::InProgress),
            "in_review" => Ok(IssueStatus::InReview),
            "done" => Ok(IssueStatus::Done),
            "canceled" | "cancelled" => Ok(IssueStatus::Canceled),
            other => Err(DomainError::invalid(format!(
                "{other:?} is not an issue status: todo, in_progress, in_review, done or canceled"
            ))),
        }
    }

    /// The status as the wire and the store write it.
    pub fn as_str(self) -> &'static str {
        match self {
            IssueStatus::Todo => "todo",
            IssueStatus::InProgress => "in_progress",
            IssueStatus::InReview => "in_review",
            IssueStatus::Done => "done",
            IssueStatus::Canceled => "canceled",
        }
    }

    /// Still work: not done, and not dropped.
    pub fn is_open(self) -> bool {
        !matches!(self, IssueStatus::Done | IssueStatus::Canceled)
    }
}

/// One comment a bot appended. There is no person comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    id: Id,
    bot: Id,
    at: Timestamp,
    body: String,
    dispatch: Option<Id>,
}

impl IssueComment {
    /// A bot saying what it did. The body is the comment; a blank one is noise.
    pub fn new(
        id: Id,
        bot: Id,
        at: Timestamp,
        body: impl Into<String>,
    ) -> Result<IssueComment, DomainError> {
        let body = body.into().trim().to_string();
        if body.is_empty() {
            return Err(DomainError::invalid("a comment needs a body"));
        }
        Ok(IssueComment {
            id,
            bot,
            at,
            body,
            dispatch: None,
        })
    }

    /// Marks the comment as the record of one dispatch, so a second settle does
    /// not append it again.
    pub fn for_dispatch(mut self, dispatch: Id) -> IssueComment {
        self.dispatch = Some(dispatch);
        self
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The bot that wrote it. Never a person.
    pub fn bot(&self) -> &Id {
        &self.bot
    }

    pub fn at(&self) -> Timestamp {
        self.at
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    /// The dispatch this comment records, when it was appended because that
    /// dispatch ended.
    pub fn dispatch(&self) -> Option<&Id> {
        self.dispatch.as_ref()
    }
}

/// A poll already asked about this check, comment, or unreadable repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollNotice {
    key: String,
    ask: Id,
}

impl PollNotice {
    pub fn new(key: impl Into<String>, ask: Id) -> Result<PollNotice, DomainError> {
        let key = key.into().trim().to_string();
        if key.is_empty() {
            return Err(DomainError::invalid("a poll notice needs a key"));
        }
        Ok(PollNotice { key, ask })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn ask(&self) -> &Id {
        &self.ask
    }
}

/// A GitHub pull request URL, normalised so a later poll can read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullUrl {
    owner: String,
    repo: String,
    number: u64,
    url: String,
}

impl PullUrl {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// `owner/repo`, the name `gh` is given.
    pub fn name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    /// The URL as it is stored: https, no query, no fragment.
    pub fn url(&self) -> &str {
        &self.url
    }
}

/// Reads a pull request URL. A query string is dropped, so a token riding on
/// one is never stored.
pub fn pull_url(value: &str) -> Result<PullUrl, DomainError> {
    let value = value.trim();
    let without_query = value.split(['?', '#']).next().unwrap_or(value);
    let trimmed = without_query.trim_end_matches('/');
    let rest = trimmed.strip_prefix("https://github.com/").ok_or_else(|| {
        DomainError::invalid(
            "a linked pull request is an https://github.com/<owner>/<repo>/pull/<number> url",
        )
    })?;
    let mut parts = rest.split('/');
    let owner = parts
        .next()
        .filter(|part| valid_name(part))
        .ok_or_else(|| DomainError::invalid("a pull request url needs an owner"))?;
    let repo = parts
        .next()
        .filter(|part| valid_name(part))
        .ok_or_else(|| DomainError::invalid("a pull request url needs a repo"))?;
    let pull = parts.next();
    let number = parts
        .next()
        .filter(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        .and_then(|part| part.parse::<u64>().ok())
        .filter(|number| *number > 0)
        .ok_or_else(|| DomainError::invalid("a pull request url needs a number"))?;
    if pull != Some("pull") || parts.next().is_some() {
        return Err(DomainError::invalid(
            "a linked pull request is an https://github.com/<owner>/<repo>/pull/<number> url",
        ));
    }
    Ok(PullUrl {
        owner: owner.to_string(),
        repo: repo.to_string(),
        number,
        url: format!("https://github.com/{owner}/{repo}/pull/{number}"),
    })
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(' ')
        && !value.contains('@')
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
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
    assignee: Option<Id>,
    /// Reserved for a future ticket. One field, read as `external` or
    /// `external_ticket`. Nothing here calls Jira.
    external: Option<String>,
    pull_request: Option<String>,
    /// When the issue moved to Done. Absent on legacy files and never set for
    /// an issue that did not complete.
    completed_at: Option<Timestamp>,
    comments: Vec<IssueComment>,
    notices: Vec<PollNotice>,
}

impl Issue {
    /// A new issue, filed by a bot, in Todo, with a title someone can read.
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
            assignee: None,
            external: None,
            pull_request: None,
            completed_at: None,
            comments: Vec::new(),
            notices: Vec::new(),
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
            assignee: None,
            external: None,
            pull_request: None,
            completed_at: None,
            comments: Vec::new(),
            notices: Vec::new(),
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The bot that filed it.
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

    /// The body, under the word the create path uses.
    pub fn description(&self) -> &str {
        &self.body
    }

    /// The bot working it, when one has been assigned. Never a person.
    pub fn assignee(&self) -> Option<&Id> {
        self.assignee.as_ref()
    }

    /// A future external ticket id. Always absent until a later slice fills it.
    pub fn external(&self) -> Option<&str> {
        self.external.as_deref()
    }

    /// The same reserved id, under the name the create path uses.
    pub fn external_ticket(&self) -> Option<&str> {
        self.external()
    }

    /// The linked pull request URL, when one has been stored. The dispatch's
    /// own draft lives on the dispatch, not here.
    pub fn pull_request(&self) -> Option<&str> {
        self.pull_request.as_deref()
    }

    /// When the issue moved to Done. A legacy Done issue, loaded without the
    /// field, has none.
    pub fn completed_at(&self) -> Option<Timestamp> {
        self.completed_at
    }

    pub fn comments(&self) -> &[IssueComment] {
        &self.comments
    }

    pub fn notices(&self) -> &[PollNotice] {
        &self.notices
    }

    /// Whether a poll already asked about this key.
    pub fn noticed(&self, key: &str) -> bool {
        self.notices.iter().any(|notice| notice.key() == key)
    }

    /// Rebuilds the reserved external id a file stored. Empty is the same as
    /// absent. This does not call anything.
    pub fn with_external(mut self, external: Option<String>) -> Issue {
        self.external = external
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        self
    }

    /// Rebuilds the completion time a file stored. Only a Done issue keeps one.
    pub fn with_completed_at(mut self, completed_at: Option<Timestamp>) -> Issue {
        self.completed_at = if self.status == IssueStatus::Done {
            completed_at
        } else {
            None
        };
        self
    }

    /// Moving an issue between the states is always allowed; there is no gate on
    /// it. Entering Done stamps the completion time; leaving Done clears it, and
    /// Canceled never carries one.
    pub fn set_status(&mut self, status: IssueStatus, at: Timestamp) {
        match status {
            IssueStatus::Done if self.status != IssueStatus::Done => {
                self.completed_at = Some(at);
            }
            IssueStatus::Done => {}
            _ => self.completed_at = None,
        }
        self.status = status;
    }

    /// Assigns the issue to the bot that is doing the work.
    pub fn assign(&mut self, bot: Id) {
        self.assignee = Some(bot);
    }

    /// Stores a ticket key. Empty clears it. This does not call anything.
    pub fn set_external_ticket(&mut self, ticket: Option<String>) {
        self.external = ticket
            .map(|ticket| ticket.trim().to_string())
            .filter(|ticket| !ticket.is_empty());
    }

    /// Stores the pull request this issue is linked to. The URL is normalised;
    /// a query string is dropped.
    pub fn link_pull_request(&mut self, url: &str) -> Result<(), DomainError> {
        self.pull_request = Some(pull_url(url)?.url);
        Ok(())
    }

    /// Appends a bot comment. The same comment id cannot be appended twice.
    pub fn comment(&mut self, comment: IssueComment) -> Result<(), DomainError> {
        if self.comments.iter().any(|known| known.id() == comment.id()) {
            return Err(DomainError::invalid("that comment is already on the issue"));
        }
        self.comments.push(comment);
        Ok(())
    }

    /// Records that a poll already asked about this key. A second notice for
    /// the same key is a no-op.
    pub fn notice(&mut self, key: impl Into<String>, ask: Id) -> Result<(), DomainError> {
        let notice = PollNotice::new(key, ask)?;
        if self.noticed(notice.key()) {
            return Ok(());
        }
        self.notices.push(notice);
        Ok(())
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

    fn id(value: &str) -> Id {
        Id::parse(value).unwrap()
    }

    fn at(millis: u64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    #[test]
    fn an_issue_starts_in_todo_and_moves_across_the_set() {
        let mut issue = Issue::new(id("i1"), id("c1"), "  Draw the parts  ", "the table").unwrap();
        assert_eq!(issue.captain(), &id("c1"), "the bot that filed it");
        assert_eq!(issue.title(), "Draw the parts");
        assert_eq!(issue.description(), "the table");
        assert_eq!(issue.status(), IssueStatus::Todo);
        assert!(issue.assignee().is_none());
        assert!(issue.external_ticket().is_none());
        assert!(issue.pull_request().is_none());
        assert_eq!(issue.external(), None, "an external ticket is not this slice");
        issue.set_status(IssueStatus::InProgress, at(10));
        assert_eq!(issue.status().label(), "In progress");
        issue.set_status(IssueStatus::InReview, at(20));
        assert_eq!(issue.status(), IssueStatus::InReview);
        issue.set_status(IssueStatus::Done, at(30));
        assert!(!issue.status().is_open());
        issue.set_status(IssueStatus::Canceled, at(40));
        assert_eq!(issue.status().as_str(), "canceled");
        assert!(!issue.status().is_open());
    }

    #[test]
    fn done_stamps_completion_and_leaving_done_clears_it() {
        let mut issue = Issue::new(id("i1"), id("c1"), "Ship it", "").unwrap();
        assert_eq!(issue.completed_at(), None);
        issue.set_status(IssueStatus::InProgress, at(10));
        assert_eq!(issue.completed_at(), None, "open states hold no completion time");
        issue.set_status(IssueStatus::Done, at(20));
        assert_eq!(issue.completed_at(), Some(at(20)));
        issue.set_status(IssueStatus::Done, at(30));
        assert_eq!(
            issue.completed_at(),
            Some(at(20)),
            "re-setting Done keeps the original completion time"
        );
        issue.set_status(IssueStatus::InReview, at(40));
        assert_eq!(issue.completed_at(), None, "moving away from Done clears it");
        issue.set_status(IssueStatus::Done, at(50));
        issue.set_status(IssueStatus::Canceled, at(60));
        assert_eq!(issue.completed_at(), None, "Canceled never carries one");
        assert_eq!(issue.status(), IssueStatus::Canceled);

        let canceled = Issue::restore(id("i2"), id("c1"), "Dropped", IssueStatus::Canceled, "")
            .unwrap()
            .with_completed_at(Some(at(70)));
        assert_eq!(canceled.completed_at(), None);
        let legacy = Issue::restore(id("i3"), id("c1"), "Old done", IssueStatus::Done, "").unwrap();
        assert_eq!(
            legacy.completed_at(),
            None,
            "a loaded Done issue without a time stays without one"
        );
        let restored = legacy.with_completed_at(Some(at(80)));
        assert_eq!(restored.completed_at(), Some(at(80)));
    }

    #[test]
    fn an_issue_without_a_title_is_refused() {
        assert!(Issue::new(id("i1"), id("c1"), "   ", "body").is_err());
        assert!(Issue::restore(id("i1"), id("c1"), "", IssueStatus::Done, "").is_err());
    }

    #[test]
    fn a_status_reads_back_as_the_word_it_was_written_as() {
        for status in [
            IssueStatus::Todo,
            IssueStatus::InProgress,
            IssueStatus::InReview,
            IssueStatus::Done,
            IssueStatus::Canceled,
        ] {
            assert_eq!(IssueStatus::parse(status.as_str()).unwrap(), status);
            assert!(!status.label().is_empty());
        }
        assert_eq!(
            IssueStatus::parse("cancelled").unwrap(),
            IssueStatus::Canceled
        );
        assert!(IssueStatus::parse("blocked").is_err());
    }

    #[test]
    fn a_bot_is_assigned_and_a_ticket_key_is_only_stored() {
        let mut issue = Issue::new(id("i1"), id("c1"), "Draw", "").unwrap();
        issue.assign(id("bot"));
        assert_eq!(issue.assignee(), Some(&id("bot")));
        issue.set_external_ticket(Some("  JIRA-1  ".into()));
        assert_eq!(issue.external_ticket(), Some("JIRA-1"));
        issue.set_external_ticket(Some("  ".into()));
        assert!(issue.external_ticket().is_none());
    }

    #[test]
    fn a_pull_url_is_normalised_and_a_query_is_dropped() {
        let mut issue = Issue::new(id("i1"), id("c1"), "Draw", "").unwrap();
        issue
            .link_pull_request("https://github.com/acme/demo/pull/12?token=ghp_secret")
            .unwrap();
        assert_eq!(
            issue.pull_request(),
            Some("https://github.com/acme/demo/pull/12")
        );
        assert!(
            issue
                .link_pull_request("https://example.com/acme/demo/pull/12")
                .is_err()
        );
        assert!(
            pull_url("https://github.com/acme/demo/pull/12")
                .unwrap()
                .number()
                == 12
        );
    }

    #[test]
    fn a_bot_appends_what_it_did_and_a_blank_comment_is_refused() {
        let mut issue = Issue::new(id("i1"), id("c1"), "Draw", "").unwrap();
        assert!(IssueComment::new(id("k1"), id("bot"), Timestamp::from_millis(1), "  ").is_err());
        let comment = IssueComment::new(id("k1"), id("bot"), Timestamp::from_millis(1), "drew it")
            .unwrap()
            .for_dispatch(id("d1"));
        issue.comment(comment).unwrap();
        assert_eq!(issue.comments()[0].bot(), &id("bot"));
        assert_eq!(issue.comments()[0].dispatch(), Some(&id("d1")));
        assert!(issue.comment(issue.comments()[0].clone()).is_err());
    }

    #[test]
    fn a_poll_notice_is_recorded_once() {
        let mut issue = Issue::new(id("i1"), id("c1"), "Draw", "").unwrap();
        issue.notice("check:build", id("a1")).unwrap();
        issue.notice("check:build", id("a2")).unwrap();
        assert!(issue.noticed("check:build"));
        assert_eq!(issue.notices().len(), 1);
        assert_eq!(issue.notices()[0].ask(), &id("a1"));
    }
}
