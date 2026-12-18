//! GitHub pull request adapter: shells out to the machine's `gh` CLI with its
//! own login.
//!
//! No token is passed in argv, printed or returned, and inherited GitHub token
//! variables are removed so `gh` uses the login the person gave it. Errors are
//! typed: `gh` missing, not logged in, not found, or a redacted refusal. This
//! adapter never merges, marks a pull request ready or approves one.

use std::ffi::OsString;
use std::process::{Command, Stdio};

use monkey_app::{
    CheckItem, GitHub, GitHubError, PullChecks, PullCommentItem, PullComments, PullOverview,
};
use monkey_domain::pull_url;
use serde_json::Value;

use crate::landing::redact;

const PULL_FIELDS: &str = "title,state,isDraft,url,baseRefName,headRefName,mergeable,reviewDecision,latestReviews,additions,deletions,body";
const CHECKS_FIELDS: &str = "statusCheckRollup";
const REVIEW_THREADS_QUERY: &str = "query($owner:String!,$repo:String!,$number:Int!){repository(owner:$owner,name:$repo){pullRequest(number:$number){reviewThreads(first:100){nodes{isResolved comments(first:100){nodes{id author{login} body path line originalLine createdAt}}}}}}}";

pub struct GhCli;

impl GhCli {
    pub fn new() -> Self {
        GhCli
    }
}

impl Default for GhCli {
    fn default() -> Self {
        Self::new()
    }
}

/// The `gh` executable: `$MONKEY_GH`, else `gh` on `PATH`.
fn gh_bin() -> OsString {
    std::env::var_os("MONKEY_GH").unwrap_or_else(|| OsString::from("gh"))
}

fn run(args: &[String]) -> Result<String, GitHubError> {
    let output = Command::new(gh_bin())
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                GitHubError::GhMissing
            } else {
                GitHubError::Refused(format!("cannot run gh: {}", redact(&error.to_string())))
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let text = if stderr.is_empty() { stdout } else { stderr };
        return Err(classify(output.status.code(), &text));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn classify(status: Option<i32>, text: &str) -> GitHubError {
    let lower = text.to_ascii_lowercase();
    let auth = lower.contains("not logged in")
        || lower.contains("gh auth login")
        || lower.contains("authentication")
        || lower.contains("bad credentials")
        || lower.contains("requires auth")
        || lower.contains("no oauth token")
        || lower.contains("not logged into")
        || lower.contains("401");
    if auth {
        return GitHubError::NotLoggedIn;
    }
    let missing = lower.contains("could not resolve to a pullrequest")
        || lower.contains("not found")
        || lower.contains("404")
        || lower.contains("no pull requests found");
    if missing {
        return GitHubError::NotFound;
    }
    if status.is_none() {
        return GitHubError::GhMissing;
    }
    let clean = redact(text);
    let clipped: String = clean.chars().take(300).collect();
    GitHubError::Refused(format!("gh refused: {}", clipped.trim()))
}

/// Whether the CLI's own login answers: the typed check the doctor reports.
/// The CLI's output is never echoed — it is only classified.
pub(crate) fn auth_status() -> Result<(), GitHubError> {
    run(&["auth".to_string(), "status".to_string()])?;
    Ok(())
}

fn view_json(repo: &str, number: u64, fields: &str) -> Result<String, GitHubError> {
    run(&[
        "pr".to_string(),
        "view".to_string(),
        number.to_string(),
        "--repo".to_string(),
        repo.to_string(),
        "--json".to_string(),
        fields.to_string(),
    ])
}

fn parse_overview(text: &str, repo: &str, number: u64) -> Option<PullOverview> {
    let value: Value = serde_json::from_str(text).ok()?;
    let string = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let title = string("title")?;
    let url = string("url")?;
    Some(PullOverview {
        repo: repo.to_string(),
        number,
        title,
        state: string("state").unwrap_or_default().to_ascii_lowercase(),
        draft: value
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        url,
        base: string("baseRefName").unwrap_or_default(),
        head: string("headRefName").unwrap_or_default(),
        mergeable: nonempty_lower(string("mergeable")),
        review_decision: nonempty_lower(string("reviewDecision")),
        approvals: approvals(&value),
        additions: value.get("additions").and_then(Value::as_u64).unwrap_or(0),
        deletions: value.get("deletions").and_then(Value::as_u64).unwrap_or(0),
        body: string("body").unwrap_or_default(),
    })
}

fn nonempty_lower(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_ascii_lowercase())
        .filter(|text| !text.is_empty())
}

fn approvals(value: &Value) -> usize {
    let latest = value
        .get("latestReviews")
        .or_else(|| value.get("reviews"))
        .and_then(Value::as_array);
    let Some(reviews) = latest else {
        return 0;
    };
    reviews
        .iter()
        .filter(|review| {
            review
                .get("state")
                .and_then(Value::as_str)
                .is_some_and(|state| state.eq_ignore_ascii_case("APPROVED"))
        })
        .count()
}

fn parse_checks(text: &str, repo: &str, number: u64) -> Option<PullChecks> {
    let value: Value = serde_json::from_str(text).ok()?;
    let raw = value
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut failing = Vec::new();
    let mut pending = Vec::new();
    let mut total = 0;
    for entry in &raw {
        let Some(item) = parse_check(entry) else {
            continue;
        };
        total += 1;
        if is_failing(item.conclusion.as_deref().unwrap_or("")) {
            failing.push(item);
        } else if is_pending(&item) {
            pending.push(item);
        }
    }
    let verdict = if !failing.is_empty() {
        "failing"
    } else if !pending.is_empty() {
        "pending"
    } else if total > 0 {
        "passing"
    } else {
        "none"
    };
    Some(PullChecks {
        repo: repo.to_string(),
        number,
        verdict: verdict.to_string(),
        total,
        failing,
        pending,
    })
}

fn parse_check(entry: &Value) -> Option<CheckItem> {
    let typename = entry
        .get("__typename")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if typename == "StatusContext" || entry.get("context").is_some() {
        let name = entry.get("context")?.as_str()?.to_string();
        let state = entry
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let waiting = state.is_empty() || matches!(state.as_str(), "pending" | "expected");
        let url = entry
            .get("targetUrl")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .map(str::to_string);
        return Some(CheckItem {
            name,
            status: if waiting { "pending" } else { "completed" }.to_string(),
            conclusion: if waiting { None } else { Some(state) },
            url,
        });
    }
    if typename == "CheckRun" || entry.get("name").is_some() {
        let name = entry.get("name")?.as_str()?.to_string();
        let raw_status = entry
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let conclusion = nonempty_lower(
            entry
                .get("conclusion")
                .and_then(Value::as_str)
                .map(str::to_string),
        );
        let status = if !raw_status.is_empty() {
            raw_status
        } else if conclusion.is_some() {
            "completed".to_string()
        } else {
            "pending".to_string()
        };
        let url = entry
            .get("detailsUrl")
            .or_else(|| entry.get("url"))
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .map(str::to_string);
        return Some(CheckItem {
            name,
            status,
            conclusion,
            url,
        });
    }
    None
}

fn is_failing(conclusion: &str) -> bool {
    matches!(
        conclusion.to_ascii_lowercase().as_str(),
        "failure"
            | "failed"
            | "timed_out"
            | "cancelled"
            | "canceled"
            | "action_required"
            | "startup_failure"
            | "error"
    )
}

fn is_pending(item: &CheckItem) -> bool {
    if item.conclusion.is_some() {
        return false;
    }
    !matches!(item.status.as_str(), "completed" | "success")
}

fn parse_comments(
    issue_text: &str,
    review_text: &str,
    repo: &str,
    number: u64,
) -> Option<PullComments> {
    let issue_value: Value = serde_json::from_str(issue_text).ok()?;
    let review_value: Value = serde_json::from_str(review_text).ok()?;
    let mut comments = Vec::new();
    for comment in issue_value.as_array().into_iter().flatten() {
        let Some(body) = comment.get("body").and_then(Value::as_str) else {
            continue;
        };
        let id = match comment.get("id") {
            Some(Value::String(id)) => id.clone(),
            Some(Value::Number(id)) => id.to_string(),
            _ => continue,
        };
        comments.push(PullCommentItem {
            id,
            kind: "issue".to_string(),
            author: login(comment.get("user").or_else(|| comment.get("author"))),
            body: body.to_string(),
            created_at: comment
                .get("created_at")
                .or_else(|| comment.get("createdAt"))
                .and_then(Value::as_str)
                .map(str::to_string),
            path: None,
            line: None,
            resolved: None,
        });
    }
    let threads = review_value
        .pointer("/data/repository/pullRequest/reviewThreads/nodes")
        .and_then(Value::as_array);
    for thread in threads.into_iter().flatten() {
        let resolved = thread.get("isResolved").and_then(Value::as_bool);
        let nodes = thread.pointer("/comments/nodes").and_then(Value::as_array);
        for comment in nodes.into_iter().flatten() {
            let Some(body) = comment.get("body").and_then(Value::as_str) else {
                continue;
            };
            let id = match comment.get("id") {
                Some(Value::String(id)) => id.clone(),
                Some(Value::Number(id)) => id.to_string(),
                _ => continue,
            };
            comments.push(PullCommentItem {
                id,
                kind: "review".to_string(),
                author: login(comment.get("author")),
                body: body.to_string(),
                created_at: comment
                    .get("createdAt")
                    .or_else(|| comment.get("created_at"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                path: comment
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                line: comment
                    .get("line")
                    .and_then(Value::as_u64)
                    .or_else(|| comment.get("originalLine").and_then(Value::as_u64)),
                resolved,
            });
        }
    }
    comments.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Some(PullComments {
        repo: repo.to_string(),
        number,
        comments,
    })
}

fn login(author: Option<&Value>) -> String {
    author
        .and_then(|author| author.get("login"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string()
}

fn split_repo(repo: &str) -> (String, String) {
    repo.split_once('/')
        .map(|(owner, name)| (owner.to_string(), name.to_string()))
        .unwrap_or_else(|| (repo.to_string(), String::new()))
}

impl GitHub for GhCli {
    fn pull(&self, repo: &str, number: u64) -> Result<PullOverview, GitHubError> {
        let text = view_json(repo, number, PULL_FIELDS)?;
        parse_overview(&text, repo, number).ok_or_else(|| {
            GitHubError::Refused("gh did not return a pull request overview".to_string())
        })
    }

    fn checks(&self, repo: &str, number: u64) -> Result<PullChecks, GitHubError> {
        let text = view_json(repo, number, CHECKS_FIELDS)?;
        parse_checks(&text, repo, number).ok_or_else(|| {
            GitHubError::Refused("gh did not return pull request checks".to_string())
        })
    }

    fn comments(&self, repo: &str, number: u64) -> Result<PullComments, GitHubError> {
        let (owner, name) = split_repo(repo);
        let issue_text = run(&[
            "api".to_string(),
            format!("repos/{repo}/issues/{number}/comments?per_page=100"),
        ])?;
        let review_text = run(&[
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={REVIEW_THREADS_QUERY}"),
            "-F".to_string(),
            format!("owner={owner}"),
            "-F".to_string(),
            format!("repo={name}"),
            "-F".to_string(),
            format!("number={number}"),
        ])?;
        parse_comments(&issue_text, &review_text, repo, number).ok_or_else(|| {
            GitHubError::Refused("gh did not return pull request comments".to_string())
        })
    }

    fn open_draft(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        base: &str,
        head: &str,
    ) -> Result<PullOverview, GitHubError> {
        let output = run(&[
            "pr".to_string(),
            "create".to_string(),
            "--draft".to_string(),
            "--repo".to_string(),
            repo.to_string(),
            "--base".to_string(),
            base.to_string(),
            "--head".to_string(),
            head.to_string(),
            "--title".to_string(),
            title.to_string(),
            "--body".to_string(),
            body.to_string(),
        ])?;
        let line = output
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| line.starts_with("https://"))
            .unwrap_or(output.trim());
        let parsed = pull_url(line).map_err(|_| {
            GitHubError::Refused(format!(
                "gh did not return a pull request url: {}",
                redact(line).chars().take(200).collect::<String>()
            ))
        })?;
        match self.pull(repo, parsed.number()) {
            Ok(pull) => Ok(pull),
            Err(error) => Err(GitHubError::Refused(format!(
                "opened draft pull request {} but could not read it back: {error}",
                parsed.url()
            ))),
        }
    }

    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<String, GitHubError> {
        let output = run(&[
            "pr".to_string(),
            "comment".to_string(),
            number.to_string(),
            "--repo".to_string(),
            repo.to_string(),
            "--body".to_string(),
            body.to_string(),
        ])?;
        let text = output.trim();
        if text.is_empty() {
            return Err(GitHubError::Refused(
                "gh did not return the comment url".to_string(),
            ));
        }
        Ok(text.lines().next().unwrap_or(text).to_string())
    }

    fn edit(
        &self,
        repo: &str,
        number: u64,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<PullOverview, GitHubError> {
        let mut args = vec![
            "pr".to_string(),
            "edit".to_string(),
            number.to_string(),
            "--repo".to_string(),
            repo.to_string(),
        ];
        if let Some(title) = title {
            args.push("--title".to_string());
            args.push(title.to_string());
        }
        if let Some(body) = body {
            args.push("--body".to_string());
            args.push(body.to_string());
        }
        run(&args)?;
        self.pull(repo, number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overview_is_parsed_with_approvals_and_lowercase_state() {
        let text = r#"{
            "title": "Add PR tools",
            "state": "OPEN",
            "isDraft": true,
            "url": "https://github.com/acme/demo/pull/12",
            "baseRefName": "main",
            "headRefName": "feat/pr-tools",
            "mergeable": "MERGEABLE",
            "reviewDecision": "APPROVED",
            "latestReviews": [
                {"state": "APPROVED", "author": {"login": "ada"}},
                {"state": "CHANGES_REQUESTED", "author": {"login": "grace"}},
                {"state": "APPROVED", "author": {"login": "linus"}}
            ],
            "additions": 40,
            "deletions": 7,
            "body": "hello"
        }"#;
        let pull = parse_overview(text, "acme/demo", 12).unwrap();
        assert_eq!(pull.title, "Add PR tools");
        assert_eq!(pull.state, "open");
        assert!(pull.draft);
        assert_eq!(pull.base, "main");
        assert_eq!(pull.head, "feat/pr-tools");
        assert_eq!(pull.mergeable.as_deref(), Some("mergeable"));
        assert_eq!(pull.review_decision.as_deref(), Some("approved"));
        assert_eq!(pull.approvals, 2);
        assert_eq!(pull.additions, 40);
        assert_eq!(pull.deletions, 7);
        assert_eq!(pull.body, "hello");
    }

    #[test]
    fn checks_roll_up_into_failing_pending_or_passing() {
        let text = r#"{
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "build", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/demo/runs/9"},
                {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "https://github.com/acme/demo/runs/8"},
                {"__typename": "CheckRun", "name": "test", "status": "IN_PROGRESS", "conclusion": "", "detailsUrl": "https://github.com/acme/demo/runs/10"},
                {"__typename": "StatusContext", "context": "ci/legacy", "state": "PENDING", "targetUrl": "https://ci.example/1"}
            ]
        }"#;
        let checks = parse_checks(text, "acme/demo", 12).unwrap();
        assert_eq!(checks.verdict, "failing");
        assert_eq!(checks.total, 4);
        assert_eq!(checks.failing.len(), 1);
        assert_eq!(checks.failing[0].name, "build");
        assert_eq!(checks.failing[0].conclusion.as_deref(), Some("failure"));
        assert_eq!(
            checks.failing[0].url.as_deref(),
            Some("https://github.com/acme/demo/runs/9")
        );
        assert_eq!(checks.pending.len(), 2);
        assert_eq!(checks.pending[0].name, "test");
        assert_eq!(checks.pending[0].status, "in_progress");
        assert_eq!(checks.pending[1].name, "ci/legacy");

        let passing = parse_checks(
            r#"{"statusCheckRollup": [{"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"}]}"#,
            "acme/demo",
            12,
        )
        .unwrap();
        assert_eq!(passing.verdict, "passing");
        assert!(passing.failing.is_empty() && passing.pending.is_empty());

        let none = parse_checks(r#"{"statusCheckRollup": []}"#, "acme/demo", 12).unwrap();
        assert_eq!(none.verdict, "none");
    }

    #[test]
    fn comments_merge_issues_and_inline_reviews_newest_first() {
        let issue = r#"[
            {"id": 1, "user": {"login": "ada"}, "body": "older note", "created_at": "2026-12-17T10:00:00Z"},
            {"id": 2, "user": {"login": "grace"}, "body": "newest note", "created_at": "2026-12-17T12:00:00Z"}
        ]"#;
        let review = r#"{
            "data": {"repository": {"pullRequest": {"reviewThreads": {"nodes": [
                {"isResolved": false, "comments": {"nodes": [
                    {"id": "PRRC_1", "author": {"login": "linus"}, "body": "inline", "path": "src/lib.rs", "line": 42, "createdAt": "2026-12-17T11:00:00Z"}
                ]}},
                {"isResolved": true, "comments": {"nodes": [
                    {"id": "PRRC_2", "author": {"login": "ada"}, "body": "fixed", "path": "src/lib.rs", "line": null, "originalLine": 7, "createdAt": "2026-12-17T09:00:00Z"}
                ]}}
            ]}}}}
        }"#;
        let comments = parse_comments(issue, review, "acme/demo", 12).unwrap();
        let bodies: Vec<&str> = comments.comments.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, vec!["newest note", "inline", "older note", "fixed"]);
        let inline = &comments.comments[1];
        assert_eq!(inline.kind, "review");
        assert_eq!(inline.path.as_deref(), Some("src/lib.rs"));
        assert_eq!(inline.line, Some(42));
        assert_eq!(inline.resolved, Some(false));
        let issue_comment = &comments.comments[0];
        assert_eq!(issue_comment.kind, "issue");
        assert_eq!(issue_comment.resolved, None);
        assert_eq!(comments.comments[3].line, Some(7));
        assert_eq!(comments.comments[3].resolved, Some(true));
    }

    #[test]
    fn errors_are_typed_and_never_carry_a_token() {
        assert_eq!(
            classify(
                Some(1),
                "To get started with GitHub CLI, please run:  gh auth login"
            ),
            GitHubError::NotLoggedIn
        );
        assert_eq!(
            classify(
                Some(1),
                "GraphQL: Could not resolve to a PullRequest with the number of 9."
            ),
            GitHubError::NotFound
        );
        let error = classify(
            Some(1),
            "HTTP 502: upstream rejected https://x-access-token:ghp_supersecret@github.com/acme/demo.git github_pat_abc",
        );
        let text = error.to_string();
        assert!(matches!(error, GitHubError::Refused(_)));
        assert!(!text.contains("ghp_supersecret"), "{text}");
        assert!(!text.contains("github_pat_abc"), "{text}");
    }
}
