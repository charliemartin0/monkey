//! The pull watch: open linked pull requests, polled, never acted on.
//!
//! A failing check or a new comment becomes an ask in the root thread. The
//! same check or comment does not become a second ask. A repo that cannot be
//! read is recorded and asked about once. Nothing here calls Jira, and nothing
//! here prints a token.

use monkey_domain::{Ask, Bot, Id, Issue};

use crate::ports::{
    Clock, ProjectStore, PullError, PullReader, PullView, StoreError, UseCaseError,
};
use crate::use_cases::{self, OpenAsk};

/// What one poll did. `asked` is how many new asks it filed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollReport {
    pub asked: usize,
    pub unchanged: usize,
}

/// Polls every open linked pull request. A second call with the same checks
/// and comments files nothing.
pub fn poll(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    reader: &dyn PullReader,
) -> Result<PollReport, UseCaseError> {
    let mut asked = 0;
    let mut unchanged = 0;
    let projects = store.projects()?;
    let dispatches = store.dispatches()?;
    for project in &projects {
        for mut issue in store.issues(project.id())? {
            let urls = linked_urls(&dispatches, project.id(), &issue);
            if urls.is_empty() {
                continue;
            }
            for url in urls {
                let view = match reader.read(&url) {
                    Ok(view) => view,
                    Err(error) => PullView::Unreadable {
                        repo: repo_of(&url),
                        reason: scrub(&error.to_string()),
                    },
                };
                let filed = match view {
                    PullView::Unreadable { repo, reason } => {
                        let key = format!("unreadable:{repo}");
                        let title = format!("Could not read {repo}");
                        let detail = format!("{}\n\nAction this?\nwatch:{key}", scrub(&reason));
                        file_once(
                            store,
                            clock,
                            project.id(),
                            &mut issue,
                            &key,
                            &title,
                            &detail,
                        )?
                    }
                    PullView::Read(snapshot) if !snapshot.open => {
                        unchanged += 1;
                        false
                    }
                    PullView::Read(snapshot) => {
                        let mut filed_any = false;
                        let name = repo_of(&url);
                        let number = number_of(&url);
                        for check in &snapshot.failing {
                            let key = format!("check:{}:{number}:{}", name, check.id);
                            let title =
                                cut(&format!("CI failed on {name}#{number}: {}", check.name));
                            let detail =
                                format!("{}\n\nAction this?\nwatch:{key}", scrub(&check.detail));
                            if file_once(
                                store,
                                clock,
                                project.id(),
                                &mut issue,
                                &key,
                                &title,
                                &detail,
                            )? {
                                filed_any = true;
                                asked += 1;
                            }
                        }
                        for comment in &snapshot.comments {
                            let key = format!("comment:{}:{number}:{}", name, comment.id);
                            let title = cut(&format!("New comment on {name}#{number}"));
                            let who = scrub(&comment.author);
                            let said = scrub(&comment.body);
                            let detail = format!("{who}: {said}\n\nAction this?\nwatch:{key}");
                            if file_once(
                                store,
                                clock,
                                project.id(),
                                &mut issue,
                                &key,
                                &title,
                                &detail,
                            )? {
                                filed_any = true;
                                asked += 1;
                            }
                        }
                        if !filed_any {
                            unchanged += 1;
                        }
                        false
                    }
                };
                if filed {
                    asked += 1;
                }
            }
        }
    }
    Ok(PollReport { asked, unchanged })
}

/// The pull request URLs tied to one issue: the one stored on it, and any draft
/// a dispatch opened for it. The same URL is read once.
fn linked_urls(dispatches: &[monkey_domain::Dispatch], project: &Id, issue: &Issue) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(url) = issue.pull_request() {
        urls.push(url.to_string());
    }
    for dispatch in dispatches {
        if dispatch.project() != Some(project) || dispatch.issue() != Some(issue.id()) {
            continue;
        }
        if let Some(pull) = dispatch.pull() {
            let url = pull.url().to_string();
            if !urls.iter().any(|known| known == &url) {
                urls.push(url);
            }
        }
    }
    urls
}

/// The open asks a poll filed for one issue, still waiting.
pub fn open_asks_for(
    store: &dyn ProjectStore,
    issue: &Issue,
) -> Result<Vec<OpenAsk>, UseCaseError> {
    let open = use_cases::open_asks(store)?;
    Ok(open
        .into_iter()
        .filter(|ask| {
            issue
                .notices()
                .iter()
                .any(|notice| notice.ask() == ask.ask.id())
        })
        .collect())
}

fn file_once(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &Id,
    issue: &mut Issue,
    key: &str,
    title: &str,
    detail: &str,
) -> Result<bool, UseCaseError> {
    if let Some(ask) = existing(store, key)? {
        if !issue.noticed(key) {
            issue.notice(key, ask)?;
            store.save_issue(project, issue)?;
        }
        return Ok(false);
    }
    let (bot, thread) = root_thread(store)?;
    let ask = Ask::new(
        use_cases::new_id(clock)?,
        clock.now(),
        title,
        Some(detail.to_string()),
        vec!["Action it".into(), "Leave it".into()],
        false,
    )?;
    store.save_ask(&bot, &thread, &ask)?;
    issue.notice(key, ask.id().clone())?;
    store.save_issue(project, issue)?;
    Ok(true)
}

fn existing(store: &dyn ProjectStore, key: &str) -> Result<Option<Id>, UseCaseError> {
    let marker = format!("watch:{key}");
    for project in store.projects()? {
        for issue in store.issues(project.id())? {
            if let Some(notice) = issue.notices().iter().find(|notice| notice.key() == key) {
                return Ok(Some(notice.ask().clone()));
            }
        }
    }
    let Ok((bot, thread)) = root_thread(store) else {
        return Ok(None);
    };
    for ask in store.asks(&bot, &thread)? {
        if ask
            .detail()
            .is_some_and(|detail| detail.lines().any(|line| line == marker))
        {
            return Ok(Some(ask.id().clone()));
        }
    }
    Ok(None)
}

fn root_thread(store: &dyn ProjectStore) -> Result<(Id, Id), UseCaseError> {
    let root = store
        .bots()?
        .into_iter()
        .find(Bot::is_root)
        .ok_or_else(|| StoreError::Failed("root bot missing".into()))?;
    let named = store.threads()?;
    let thread = named
        .iter()
        .find(|named| named.bot == *root.id() && named.project.is_none())
        .or_else(|| named.iter().find(|named| named.bot == *root.id()))
        .ok_or_else(|| StoreError::Failed("root thread missing".into()))?;
    Ok((root.id().clone(), thread.thread.clone()))
}

fn repo_of(url: &str) -> String {
    monkey_domain::pull_url(url)
        .map(|pull| pull.name())
        .unwrap_or_else(|_| "unknown".into())
}

fn number_of(url: &str) -> u64 {
    monkey_domain::pull_url(url)
        .map(|pull| pull.number())
        .unwrap_or(0)
}

fn cut(text: &str) -> String {
    let mut cut: String = text.chars().take(160).collect();
    if cut.chars().count() < text.chars().count() {
        cut.push('…');
    }
    cut
}

/// Drops anything that looks like a token. A reason is stored and shown; a
/// token is not.
pub fn scrub(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if looks_like_token(word) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    let mut cut: String = out.chars().take(240).collect();
    if cut.chars().count() < out.chars().count() {
        cut.push('…');
    }
    if cut.is_empty() {
        "could not read the repo".into()
    } else {
        cut
    }
}

fn looks_like_token(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    lower.contains("ghp_")
        || lower.contains("gho_")
        || lower.contains("ghu_")
        || lower.contains("ghs_")
        || lower.contains("github_pat_")
        || lower.starts_with("bearer")
        || lower.contains("token=")
}

/// Turns a reader failure into an unreadable view without keeping a token.
pub fn unreadable(url: &str, error: &PullError) -> PullView {
    PullView::Unreadable {
        repo: repo_of(url),
        reason: scrub(&error.to_string()),
    }
}
