//! Pull request use cases over the GitHub port.
//!
//! Read an overview, checks and comments; open a draft, comment and edit the
//! title or body. There is no merge, no ready-for-review and no approve: those
//! stay the person's call.

use monkey_domain::{DomainError, Id, Issue, pull_url};

use crate::ports::{GitHub, ProjectStore, PullChecks, PullComments, PullOverview, UseCaseError};

fn invalid(message: impl Into<String>) -> UseCaseError {
    DomainError::Invalid(message.into()).into()
}

/// Which pull request a tool call names: a repo and number, or a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRef {
    pub repo: String,
    pub number: u64,
}

/// Resolves a pull request from either `owner/name` + number or a GitHub URL.
pub fn pull_ref(
    repo: Option<&str>,
    number: Option<u64>,
    url: Option<&str>,
) -> Result<PullRef, UseCaseError> {
    if let Some(url) = url.map(str::trim).filter(|value| !value.is_empty()) {
        let pull = pull_url(url)?;
        return Ok(PullRef {
            repo: pull.name(),
            number: pull.number(),
        });
    }
    let repo = repo
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("name a pull request by repo (owner/name) + number, or by url"))?;
    validate_repo(repo)?;
    let number = number
        .filter(|number| *number > 0)
        .ok_or_else(|| invalid("a pull request needs a positive number"))?;
    Ok(PullRef {
        repo: repo.to_string(),
        number,
    })
}

pub fn overview(github: &dyn GitHub, pull: &PullRef) -> Result<PullOverview, UseCaseError> {
    Ok(github.pull(&pull.repo, pull.number)?)
}

pub fn checks(github: &dyn GitHub, pull: &PullRef) -> Result<PullChecks, UseCaseError> {
    Ok(github.checks(&pull.repo, pull.number)?)
}

pub fn comments(github: &dyn GitHub, pull: &PullRef) -> Result<PullComments, UseCaseError> {
    Ok(github.comments(&pull.repo, pull.number)?)
}

/// An issue to link the new pull request to, after it opens.
pub struct IssueLink<'a> {
    pub store: &'a dyn ProjectStore,
    pub project: &'a str,
    pub issue: &'a str,
}

/// What opening a draft produced, plus the issue it was linked to when asked.
pub struct CreatedPull {
    pub pull: PullOverview,
    pub linked_issue: Option<Issue>,
}

/// Opens a draft pull request from a branch already on the remote. Always a
/// draft. With an issue link, the issue must exist before anything is opened,
/// and the pull request URL is stored on it afterwards.
pub fn create(
    github: &dyn GitHub,
    repo: &str,
    title: &str,
    body: &str,
    base: &str,
    head: &str,
    link: Option<IssueLink<'_>>,
) -> Result<CreatedPull, UseCaseError> {
    let repo = repo.trim();
    validate_repo(repo)?;
    let title = title.trim();
    if title.is_empty() {
        return Err(invalid("a pull request needs a title"));
    }
    validate_branch(base.trim(), "base")?;
    validate_branch(head.trim(), "head")?;
    let linked = match link {
        Some(link) => {
            let project = Id::parse(link.project)?;
            let issue = link.store.issue(&project, &Id::parse(link.issue)?)?;
            Some((link.store, project, issue))
        }
        None => None,
    };
    let pull = github.open_draft(repo, title, body, base.trim(), head.trim())?;
    let linked_issue = match linked {
        Some((store, project, mut issue)) => {
            issue.link_pull_request(&pull.url)?;
            store.save_issue(&project, &issue)?;
            Some(issue)
        }
        None => None,
    };
    Ok(CreatedPull { pull, linked_issue })
}

/// Comments on a pull request and returns the comment URL.
pub fn comment(github: &dyn GitHub, pull: &PullRef, body: &str) -> Result<String, UseCaseError> {
    if body.trim().is_empty() {
        return Err(invalid("a comment needs some text"));
    }
    Ok(github.comment(&pull.repo, pull.number, body)?)
}

/// Edits a pull request's title and/or body.
pub fn edit(
    github: &dyn GitHub,
    pull: &PullRef,
    title: Option<&str>,
    body: Option<&str>,
) -> Result<PullOverview, UseCaseError> {
    let title = title.map(str::trim).filter(|value| !value.is_empty());
    if title.is_none() && body.is_none() {
        return Err(invalid("an edit needs a title, a body, or both"));
    }
    Ok(github.edit(&pull.repo, pull.number, title, body)?)
}

fn validate_repo(repo: &str) -> Result<(), UseCaseError> {
    let parts: Vec<&str> = repo.split('/').collect();
    let valid = parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        });
    if !valid {
        return Err(invalid("repo must be owner/name"));
    }
    Ok(())
}

/// A branch or ref name that can be handed to `gh` as one value: no flag, no
/// refspec, no path escape, no whitespace.
fn validate_branch(branch: &str, label: &str) -> Result<(), UseCaseError> {
    let bad = branch.is_empty()
        || branch.starts_with('-')
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.contains("..")
        || branch.contains("//")
        || branch.contains('@')
        || branch.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, ':' | '~' | '^' | '\\' | '?' | '*' | '[' | '\0')
        });
    if bad {
        return Err(invalid(format!(
            "{branch:?} is not a branch name this tool can use as {label}"
        )));
    }
    Ok(())
}
