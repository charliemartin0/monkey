//! Reads a linked pull request with the machine's `gh` auth.
//!
//! The command is `gh pr view`. No token is passed, printed, or stored. A
//! failure to read the repo is a result the watcher asks about once.

use std::process::Command;

use monkey_app::{PullCheck, PullComment, PullError, PullReader, PullSnapshot, PullView};
use monkey_domain::pull_url;

pub struct GhPulls;

impl PullReader for GhPulls {
    fn read(&self, url: &str) -> Result<PullView, PullError> {
        let pull = match pull_url(url) {
            Ok(pull) => pull,
            Err(_) => {
                return Ok(PullView::Unreadable {
                    repo: "unknown".into(),
                    reason: "not a GitHub pull request url".into(),
                });
            }
        };
        let repo = pull.name();
        let number = pull.number().to_string();
        let output = Command::new("gh").args(view_args(&repo, &number)).output();
        let output = match output {
            Ok(output) => output,
            Err(_) => {
                return Ok(PullView::Unreadable {
                    repo,
                    reason: "gh is not available".into(),
                });
            }
        };
        if !output.status.success() {
            return Ok(PullView::Unreadable {
                repo,
                reason: classify(
                    output.status.code(),
                    &String::from_utf8_lossy(&output.stderr),
                )
                .to_string(),
            });
        }
        let text = String::from_utf8_lossy(&output.stdout);
        match snapshot(&text) {
            Ok(snapshot) => Ok(PullView::Read(snapshot)),
            Err(_) => Ok(PullView::Unreadable {
                repo,
                reason: "gh could not read that pull request".into(),
            }),
        }
    }
}

/// The arguments `gh pr view` is given. A token never appears here.
pub fn view_args(repo: &str, number: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "view".into(),
        number.into(),
        "--repo".into(),
        repo.into(),
        "--json".into(),
        "state,comments,statusCheckRollup".into(),
    ]
}

fn classify(status: Option<i32>, stderr: &str) -> &'static str {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("auth")
        || lower.contains("401")
        || lower.contains("403")
        || lower.contains("forbidden")
        || lower.contains("credential")
    {
        "gh is not allowed to read that repo"
    } else if lower.contains("not found") || lower.contains("404") {
        "gh could not find that pull request"
    } else if status.is_none() {
        "gh is not available"
    } else {
        "gh could not read that repo"
    }
}

fn snapshot(text: &str) -> Result<PullSnapshot, ()> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| ())?;
    let state = value
        .get("state")
        .and_then(|state| state.as_str())
        .unwrap_or("");
    let open = state.eq_ignore_ascii_case("OPEN");
    let failing = value
        .get("statusCheckRollup")
        .and_then(|checks| checks.as_array())
        .map(|checks| checks.iter().filter_map(failing_check).collect())
        .unwrap_or_default();
    let comments = value
        .get("comments")
        .and_then(|comments| comments.as_array())
        .map(|comments| comments.iter().filter_map(comment).collect())
        .unwrap_or_default();
    Ok(PullSnapshot {
        open,
        failing,
        comments,
    })
}

fn failing_check(value: &serde_json::Value) -> Option<PullCheck> {
    let typename = value.get("__typename").and_then(|kind| kind.as_str());
    let (name, conclusion, id) =
        if typename == Some("StatusContext") || value.get("context").is_some() {
            let name = value.get("context")?.as_str()?.to_string();
            let conclusion = value.get("state")?.as_str()?.to_string();
            let id = value
                .get("targetUrl")
                .and_then(|url| url.as_str())
                .unwrap_or(&name)
                .to_string();
            (name, conclusion, id)
        } else {
            let name = value.get("name")?.as_str()?.to_string();
            let conclusion = value
                .get("conclusion")
                .and_then(|conclusion| conclusion.as_str())
                .unwrap_or("")
                .to_string();
            if conclusion.is_empty() {
                return None;
            }
            let id = value
                .get("detailsUrl")
                .and_then(|url| url.as_str())
                .unwrap_or(&name)
                .to_string();
            (name, conclusion, id)
        };
    if !is_failing(&conclusion) {
        return None;
    }
    Some(PullCheck {
        id,
        detail: format!("{name} {conclusion}"),
        name,
    })
}

fn is_failing(conclusion: &str) -> bool {
    matches!(
        conclusion.to_ascii_uppercase().as_str(),
        "FAILURE"
            | "FAILED"
            | "TIMED_OUT"
            | "CANCELLED"
            | "CANCELED"
            | "ACTION_REQUIRED"
            | "STARTUP_FAILURE"
            | "ERROR"
    )
}

fn comment(value: &serde_json::Value) -> Option<PullComment> {
    let id = value.get("id").and_then(|id| {
        id.as_str()
            .map(str::to_string)
            .or_else(|| id.as_i64().map(|id| id.to_string()))
    })?;
    let author = value
        .get("author")
        .and_then(|author| author.get("login"))
        .and_then(|login| login.as_str())
        .unwrap_or("unknown")
        .to_string();
    let body = value
        .get("body")
        .and_then(|body| body.as_str())
        .unwrap_or("")
        .to_string();
    Some(PullComment { id, author, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gh_command_names_the_pull_and_carries_no_token() {
        let args = view_args("acme/demo", "12");
        assert_eq!(
            args,
            vec![
                "pr",
                "view",
                "12",
                "--repo",
                "acme/demo",
                "--json",
                "state,comments,statusCheckRollup",
            ]
        );
        let joined = args.join(" ");
        assert!(!joined.to_ascii_lowercase().contains("token"));
        assert!(!joined.contains("ghp_"));
        assert!(!joined.contains("github_pat_"));
    }

    #[test]
    fn a_failing_check_and_a_comment_are_read_and_a_pass_is_not() {
        let text = r#"{
            "state": "OPEN",
            "comments": [{"id": "c1", "author": {"login": "ada"}, "body": "looks off"}],
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "build", "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/demo/runs/9"},
                {"__typename": "CheckRun", "name": "lint", "conclusion": "SUCCESS", "detailsUrl": "https://github.com/acme/demo/runs/8"}
            ]
        }"#;
        let read = snapshot(text).unwrap();
        assert!(read.open);
        assert_eq!(read.failing.len(), 1);
        assert_eq!(read.failing[0].name, "build");
        assert_eq!(read.failing[0].id, "https://github.com/acme/demo/runs/9");
        assert_eq!(read.comments[0].id, "c1");
        assert_eq!(read.comments[0].author, "ada");
    }

    #[test]
    fn a_refusal_is_recorded_without_the_stderr() {
        let reason = classify(Some(1), "HTTP 401: token ghp_secret is bad");
        assert_eq!(reason, "gh is not allowed to read that repo");
        assert!(!reason.contains("ghp_"));
    }
}
