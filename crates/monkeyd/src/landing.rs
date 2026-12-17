//! Landing a dispatch's branch: copy it into the project folder, or open a draft.
//!
//! The rules live in the use case. This only runs git and `gh`, with the
//! machine's existing credentials. It does not set a credential helper, does
//! not change git or gh config, does not print a token, and never marks a pull
//! request ready or merges one.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use monkey_app::{ChangedPath, DIFF_LIMIT, DiffRead, Landing, LandingError, OpenedPull};
use serde_json::Value;

pub struct GitLanding;

impl Landing for GitLanding {
    fn apply(&self, roots: &[String], branch: &str) -> Result<(), LandingError> {
        let root = git_root(roots)?;
        check_branch(branch)?;
        ensure_branch(&root, branch)?;
        let base = merge_base(&root, branch)?;
        let changes = diff_name_status(&root, &base, branch)?;
        if changes.is_empty() {
            return Ok(());
        }
        let dirty = dirty_paths(&root)?;
        let overlap = overlapping(&changes, &dirty);
        if !overlap.is_empty() {
            return Err(LandingError::Dirty {
                paths: overlap.join(", "),
            });
        }
        write_changes(&root, branch, &changes)
    }

    fn push(&self, roots: &[String], branch: &str) -> Result<(), LandingError> {
        let root = git_root(roots)?;
        check_branch(branch)?;
        let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let output = git(
            &root,
            &[
                "-c",
                "push.autoSetupRemote=false",
                "push",
                "origin",
                &spec,
            ],
        )?;
        if output.status.success() {
            return Ok(());
        }
        Err(LandingError::Refused(format!(
            "cannot push {branch}: {}",
            redact(&stderr(&output))
        )))
    }

    fn open_draft(
        &self,
        roots: &[String],
        branch: &str,
        title: &str,
        body: &str,
    ) -> Result<OpenedPull, LandingError> {
        let root = git_root(roots)?;
        check_branch(branch)?;
        if let Some(existing) = find_draft(&root, branch)? {
            return Ok(existing);
        }
        let output = gh(
            &root,
            &[
                "pr",
                "create",
                "--draft",
                "--head",
                branch,
                "--title",
                title,
                "--body",
                body,
            ],
        )?;
        if !output.status.success() {
            return Err(LandingError::Refused(format!(
                "cannot open a draft pull request: {}",
                redact(&stderr(&output))
            )));
        }
        pull_from_url(&stdout(&output))
    }

    fn changes(&self, roots: &[String], branch: &str) -> Result<Vec<ChangedPath>, LandingError> {
        let root = git_root(roots)?;
        check_branch(branch)?;
        ensure_branch(&root, branch)?;
        let base = merge_base(&root, branch)?;
        let changes = diff_name_status(&root, &base, branch)?;
        Ok(changes
            .into_iter()
            .map(|change| ChangedPath {
                status: change.word(),
                from: change.from,
                path: change.path,
            })
            .collect())
    }

    fn diff(&self, roots: &[String], branch: &str) -> Result<DiffRead, LandingError> {
        let root = git_root(roots)?;
        check_branch(branch)?;
        ensure_branch(&root, branch)?;
        let base = merge_base(&root, branch)?;
        let output = git(
            &root,
            &["diff", "--no-color", "--no-ext-diff", &base, branch],
        )?;
        if !output.status.success() {
            return Err(LandingError::Refused(format!(
                "cannot read what {branch} changed: {}",
                redact(&stderr(&output))
            )));
        }
        let bytes = output.stdout;
        let truncated = bytes.len() > DIFF_LIMIT;
        let end = bytes.len().min(DIFF_LIMIT);
        Ok(DiffRead {
            text: String::from_utf8_lossy(&bytes[..end]).to_string(),
            truncated,
        })
    }

    fn base(&self, roots: &[String], branch: &str) -> Result<String, LandingError> {
        let root = git_root(roots)?;
        check_branch(branch)?;
        ensure_branch(&root, branch)?;
        merge_base(&root, branch)
    }
}


fn git_root(roots: &[String]) -> Result<PathBuf, LandingError> {
    let mut tried = Vec::new();
    for root in roots {
        let path = PathBuf::from(root);
        if path.join(".git").exists() {
            return Ok(path);
        }
        tried.push(root.clone());
    }
    Err(LandingError::Refused(format!(
        "a dispatch lands in a git repository; none of the project roots is one: {}",
        tried.join(", ")
    )))
}

/// A branch name that can be passed as one git argument. Anything that could
/// be a flag, a refspec, or a path escape is refused before git sees it.
fn check_branch(branch: &str) -> Result<(), LandingError> {
    let bad = branch.is_empty()
        || branch.starts_with('-')
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.contains("..")
        || branch.contains("//")
        || branch.contains('@')
        || branch
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, ':' | '~' | '^' | '\\' | '?' | '*' | '[' | '\0'));
    if bad {
        return Err(LandingError::Refused(format!(
            "{branch:?} is not a branch this dispatch can land"
        )));
    }
    Ok(())
}

fn ensure_branch(root: &Path, branch: &str) -> Result<(), LandingError> {
    let spec = format!("refs/heads/{branch}");
    let output = git(root, &["rev-parse", "--verify", "--quiet", &spec])?;
    if output.status.success() {
        return Ok(());
    }
    Err(LandingError::Refused(format!(
        "branch {branch} is not in the project"
    )))
}

fn merge_base(root: &Path, branch: &str) -> Result<String, LandingError> {
    let output = git(root, &["merge-base", "HEAD", branch])?;
    if !output.status.success() {
        return Err(LandingError::Refused(format!(
            "cannot find where {branch} diverged: {}",
            redact(&stderr(&output))
        )));
    }
    Ok(stdout(&output).trim().to_string())
}

#[derive(Debug)]
struct Change {
    /// The git status letter(s): M, A, D, R100, C075, T.
    status: String,
    /// The path the branch has: the new name of a rename or copy.
    path: String,
    /// The old name of a rename or copy.
    from: Option<String>,
    /// Paths the branch touches: the new name, and the old name of a rename.
    paths: Vec<String>,
    /// The path to write from the branch. None when the branch deleted it.
    write: Option<String>,
    /// A path the branch no longer has, to remove from the project folder.
    remove: Option<String>,
}

impl Change {
    /// The status as a word a reader understands.
    fn word(&self) -> String {
        match self.status.chars().next().unwrap_or_default() {
            'A' => "added".to_string(),
            'M' => "modified".to_string(),
            'D' => "deleted".to_string(),
            'R' => "renamed".to_string(),
            'C' => "copied".to_string(),
            'T' => "type-changed".to_string(),
            _ => self.status.to_lowercase(),
        }
    }
}

fn diff_name_status(root: &Path, base: &str, branch: &str) -> Result<Vec<Change>, LandingError> {
    let output = git(root, &["diff", "--name-status", "-z", base, branch])?;
    if !output.status.success() {
        return Err(LandingError::Refused(format!(
            "cannot read what {branch} changed: {}",
            redact(&stderr(&output))
        )));
    }
    parse_name_status(&output.stdout).map_err(LandingError::Refused)
}

fn parse_name_status(bytes: &[u8]) -> Result<Vec<Change>, String> {
    let mut changes = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (status, after) = split_nul(rest)?;
        rest = after;
        let status = String::from_utf8_lossy(status).to_string();
        if status.is_empty() {
            continue;
        }
        let rename = status.starts_with('R') || status.starts_with('C');
        let (first, after) = split_nul(rest)?;
        rest = after;
        let first = path_of(first)?;
        if rename {
            let (second, after) = split_nul(rest)?;
            rest = after;
            let second = path_of(second)?;
            changes.push(Change {
                status,
                path: second.clone(),
                from: Some(first.clone()),
                paths: vec![first.clone(), second.clone()],
                write: Some(second),
                remove: Some(first),
            });
        } else if status.starts_with('D') {
            changes.push(Change {
                status,
                path: first.clone(),
                from: None,
                paths: vec![first.clone()],
                write: None,
                remove: Some(first),
            });
        } else {
            changes.push(Change {
                status,
                path: first.clone(),
                from: None,
                paths: vec![first.clone()],
                write: Some(first),
                remove: None,
            });
        }
    }
    Ok(changes)
}

fn dirty_paths(root: &Path) -> Result<Vec<String>, LandingError> {
    let output = git(root, &["status", "--porcelain=v1", "-z"])?;
    if !output.status.success() {
        return Err(LandingError::Refused(format!(
            "cannot read the project's uncommitted changes: {}",
            redact(&stderr(&output))
        )));
    }
    parse_status(&output.stdout).map_err(LandingError::Refused)
}

fn parse_status(bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        if rest.len() < 4 || rest.get(2) != Some(&b' ') {
            return Err("git status was not porcelain".to_string());
        }
        let renamed = rest[0] == b'R' || rest[0] == b'C';
        rest = &rest[3..];
        let (first, after) = split_nul(rest)?;
        rest = after;
        let first = path_of(first)?;
        if renamed {
            let (second, after) = split_nul(rest)?;
            rest = after;
            paths.push(path_of(second)?);
            paths.push(first);
        } else if !first.is_empty() {
            paths.push(first);
        }
    }
    Ok(paths)
}

fn overlapping(changes: &[Change], dirty: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    for change in changes {
        for path in &change.paths {
            if dirty.iter().any(|other| same_or_under(path, other)) && !paths.contains(path) {
                paths.push(path.clone());
            }
        }
    }
    paths.sort();
    paths
}

fn same_or_under(changed: &str, dirty: &str) -> bool {
    let dirty = dirty.trim_end_matches('/');
    changed == dirty || changed.starts_with(&format!("{dirty}/"))
}

fn write_changes(root: &Path, branch: &str, changes: &[Change]) -> Result<(), LandingError> {
    for change in changes {
        if let Some(path) = &change.write {
            let output = git(
                root,
                &["restore", "--source", branch, "--worktree", "--", path],
            )?;
            if !output.status.success() {
                return Err(LandingError::Refused(format!(
                    "cannot copy {path} from {branch}: {}",
                    redact(&stderr(&output))
                )));
            }
        }
        if let Some(path) = &change.remove {
            let full = safe_path(root, path)?;
            if full.is_file() {
                std::fs::remove_file(&full).map_err(|error| {
                    LandingError::Refused(format!("cannot remove {path}: {error}"))
                })?;
            }
        }
    }
    Ok(())
}

fn find_draft(root: &Path, branch: &str) -> Result<Option<OpenedPull>, LandingError> {
    let output = gh(
        root,
        &[
            "pr",
            "list",
            "--head",
            branch,
            "--state",
            "open",
            "--json",
            "number,url",
        ],
    )?;
    if !output.status.success() {
        return Err(LandingError::Refused(format!(
            "cannot see whether {branch} already has a pull request: {}",
            redact(&stderr(&output))
        )));
    }
    let text = stdout(&output);
    if text.trim().is_empty() {
        return Ok(None);
    }
    let rows: Vec<Value> = serde_json::from_str(&text).map_err(|_| {
        LandingError::Refused(format!(
            "gh did not list pull requests as json: {}",
            redact(&text)
        ))
    })?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let url = row.get("url").and_then(Value::as_str).unwrap_or("");
    let number = row.get("number").and_then(Value::as_u64).unwrap_or(0);
    if url.is_empty() || number == 0 {
        return Ok(None);
    }
    Ok(Some(OpenedPull {
        url: url.to_string(),
        number,
    }))
}

fn pull_from_url(url: &str) -> Result<OpenedPull, LandingError> {
    let url = url.trim().to_string();
    let number = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .filter(|number| *number > 0)
        .ok_or_else(|| {
            LandingError::Refused(format!(
                "gh did not return a pull request url: {}",
                redact(&url)
            ))
        })?;
    Ok(OpenedPull { url, number })
}

fn safe_path(root: &Path, rel: &str) -> Result<PathBuf, LandingError> {
    path_of(rel.as_bytes()).map_err(LandingError::Refused)?;
    Ok(root.join(rel))
}

fn path_of(bytes: &[u8]) -> Result<String, String> {
    let path = String::from_utf8(bytes.to_vec()).map_err(|_| "a path was not utf-8".to_string())?;
    let path = path.trim_end_matches('/').to_string();
    if path.is_empty()
        || path.starts_with('/')
        || path.split('/').any(|part| part == ".." || part.is_empty())
    {
        return Err(format!("{path:?} is not a path inside the project"));
    }
    Ok(path)
}

fn split_nul(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    let Some(at) = bytes.iter().position(|byte| *byte == 0) else {
        return Err("git output ended before a path".to_string());
    };
    Ok((&bytes[..at], &bytes[at + 1..]))
}

fn git(root: &Path, args: &[&str]) -> Result<Output, LandingError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| LandingError::Refused(format!("cannot run git: {error}")))?;
    Ok(output)
}

fn gh(root: &Path, args: &[&str]) -> Result<Output, LandingError> {
    let output = Command::new("gh")
        .args(args)
        .current_dir(root)
        .env("GH_PROMPT_DISABLED", "1")
        .output()
        .map_err(|error| LandingError::Refused(format!("cannot run gh: {error}")))?;
    Ok(output)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr);
    let out = String::from_utf8_lossy(&output.stdout);
    if err.trim().is_empty() {
        out.trim().to_string()
    } else {
        err.trim().to_string()
    }
}

/// Strips credentials from a git or gh error before it is returned. A token in
/// a remote url, or a `ghp_` / `github_pat_` value, must not leave this process.
pub(crate) fn redact(text: &str) -> String {
    let mut text = redact_urls(text);
    for prefix in ["github_pat_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        while let Some(start) = text.find(prefix) {
            let end = text[start..]
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '@' | '/' | '"' | '\'' | '<' | '>' | ')' | ']' | ',')
                })
                .map(|index| start + index)
                .unwrap_or(text.len());
            text.replace_range(start..end, "***");
        }
    }
    text
}

fn redact_urls(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(scheme) = rest.find("://") {
        out.push_str(&rest[..scheme + 3]);
        rest = &rest[scheme + 3..];
        if let Some(at) = rest.find('@') {
            let userinfo = &rest[..at];
            if userinfo.contains(':') && !userinfo.contains('/') && !userinfo.contains(' ') {
                out.push_str("***");
                rest = &rest[at..];
                continue;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_in_an_error_is_not_returned() {
        let raw = "fatal: https://x-access-token:ghp_supersecret@github.com/example/repo.git denied github_pat_abc123";
        let clean = redact(raw);
        assert!(!clean.contains("ghp_supersecret"), "{clean}");
        assert!(!clean.contains("github_pat_abc123"), "{clean}");
        assert!(clean.contains("***"), "{clean}");
    }

    #[test]
    fn a_name_status_names_the_paths_a_branch_touches() {
        let raw = b"M\0notes.txt\0A\0extra.txt\0D\0gone.txt\0R100\0old.txt\0new.txt\0";
        let changes = parse_name_status(raw).unwrap();
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].write.as_deref(), Some("notes.txt"));
        assert_eq!(changes[2].remove.as_deref(), Some("gone.txt"));
        assert_eq!(changes[3].write.as_deref(), Some("new.txt"));
        assert_eq!(changes[3].remove.as_deref(), Some("old.txt"));
    }
}
