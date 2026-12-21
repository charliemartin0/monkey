//! The cross-project pull request list: each project's GitHub repositories,
//! their `gh pr list` reads and a short in-process TTL cache.
//!
//! A project's repositories are the GitHub `origin` remotes of its project
//! roots. A root that is not a git repository or whose origin is not on
//! `github.com` contributes no repository. The cache is immediate-serve: a
//! fresh entry answers without running `gh`, an expired one is fetched before
//! answering, and nothing refreshes in the background.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use monkey_app::pulls::scrub;
use monkey_app::{GitHub, PullListItem};
use monkey_domain::Project;

/// How long a repository's listing is served from memory before `gh` is asked
/// again.
pub const TTL: Duration = Duration::from_secs(30);

type RepoRows = Result<Vec<PullListItem>, String>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    root: PathBuf,
    repo: String,
    include_closed: bool,
}

struct Entry {
    at: Instant,
    fetched_ms: u64,
    rows: RepoRows,
}

pub struct Cache {
    entries: Mutex<HashMap<CacheKey, Entry>>,
}

impl Cache {
    fn new() -> Cache {
        Cache {
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn load(
        &self,
        key: CacheKey,
        now: Instant,
        fetched_ms: u64,
        ttl: Duration,
        load: impl FnOnce() -> RepoRows,
    ) -> (RepoRows, u64, bool) {
        let mut entries = self.entries.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(entry) = entries.get(&key)
            && now.saturating_duration_since(entry.at) < ttl
        {
            return (entry.rows.clone(), entry.fetched_ms, true);
        }
        let rows = load();
        entries.insert(
            key,
            Entry {
                at: now,
                fetched_ms,
                rows: rows.clone(),
            },
        );
        (rows, fetched_ms, false)
    }

    /// Resident, fresh rows for this state root, without loading anything: a
    /// peek never runs `gh` or a closure. A repo with both open and closed
    /// listings resident prefers the closed-inclusive listing, which carries
    /// the open rows too.
    fn peek_all_at(&self, root: &Path, now: Instant, ttl: Duration) -> Vec<CachedPullRows> {
        let entries = self.entries.lock().unwrap_or_else(|error| error.into_inner());
        let mut by_repo: BTreeMap<String, &Entry> = BTreeMap::new();
        for (key, entry) in entries.iter() {
            if key.root != root || now.saturating_duration_since(entry.at) >= ttl {
                continue;
            }
            match by_repo.get(&key.repo) {
                Some(_) if !key.include_closed => continue,
                _ => {
                    by_repo.insert(key.repo.clone(), entry);
                }
            }
        }
        by_repo
            .into_iter()
            .filter_map(|(repo, entry)| match &entry.rows {
                Ok(rows) => Some(CachedPullRows {
                    repo,
                    rows: rows.clone(),
                    fetched_ms: entry.fetched_ms,
                }),
                Err(_) => None,
            })
            .collect()
    }
}

/// Resident rows of one repository's listing, read from the TTL cache without
/// loading or spawning anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedPullRows {
    pub repo: String,
    pub rows: Vec<PullListItem>,
    pub fetched_ms: u64,
}

/// Peeks at every resident, fresh cache entry for a state root. Hit-only: a
/// cold or expired repo is omitted and nothing is fetched.
pub fn peek_cached(state_root: &Path) -> Vec<CachedPullRows> {
    cache().peek_all_at(state_root, Instant::now(), TTL)
}

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Cache::new)
}

/// One repository's place in the listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoList {
    pub repo: String,
    pub projects: Vec<String>,
    pub rows: RepoRows,
    pub fetched_ms: u64,
}

/// The whole listing, before the route turns it into JSON.
pub struct Listing {
    pub pulls: Vec<(PullListItem, Vec<String>)>,
    pub repos: Vec<RepoList>,
    pub cached: bool,
    pub fetched_ms: u64,
}

/// One repository a project's roots point at, with every project that uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoBinding {
    pub repo: String,
    pub projects: Vec<String>,
}

/// Lists every repository the projects' roots point at, sorted by repo name,
/// each with the project ids that share it.
pub fn repositories(projects: &[Project]) -> Vec<RepoBinding> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for project in projects {
        let id = project.id().as_str().to_string();
        for root in project.roots() {
            let Some(repo) = repo_for_root(Path::new(root)) else {
                continue;
            };
            let projects = map.entry(repo).or_default();
            if !projects.contains(&id) {
                projects.push(id.clone());
            }
        }
    }
    map.into_iter()
        .map(|(repo, projects)| RepoBinding { repo, projects })
        .collect()
}

/// Reads each repository's list, using the cache when a row is fresh. A failed
/// repository read is kept as a scrubbed error, never dropped.
pub fn list(
    state_root: &Path,
    projects: &[Project],
    github: &dyn GitHub,
    include_closed: bool,
    now_ms: u64,
) -> Listing {
    let bindings = repositories(projects);
    let now = Instant::now();
    let mut repos = Vec::new();
    let mut pulls = Vec::new();
    let mut any = false;
    let mut all_cached = true;
    let mut fetched_ms = now_ms;
    for binding in bindings {
        any = true;
        let key = CacheKey {
            root: state_root.to_path_buf(),
            repo: binding.repo.clone(),
            include_closed,
        };
        let (rows, at_ms, cached) = cache().load(key, now, now_ms, TTL, || {
            github
                .list_pulls(&binding.repo, include_closed)
                .map_err(|error| scrub(&error.to_string()))
        });
        if !cached {
            all_cached = false;
        }
        fetched_ms = fetched_ms.min(at_ms);
        if let Ok(rows) = &rows {
            for row in rows {
                pulls.push((row.clone(), binding.projects.clone()));
            }
        }
        repos.push(RepoList {
            repo: binding.repo,
            projects: binding.projects,
            rows,
            fetched_ms: at_ms,
        });
    }
    pulls.sort_by(|(left, _), (right, _)| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.created_at.cmp(&left.created_at))
            .then_with(|| left.repo.cmp(&right.repo))
            .then_with(|| right.number.cmp(&left.number))
    });
    Listing {
        pulls,
        repos,
        cached: any && all_cached,
        fetched_ms,
    }
}

fn repo_for_root(root: &Path) -> Option<String> {
    if !root.join(".git").exists() {
        return None;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["config", "--get", "remote.origin.url"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let remote = String::from_utf8_lossy(&output.stdout);
    github_repo(remote.trim())
}

/// The `owner/name` a GitHub remote url points at, or `None` for any other
/// remote. Credentials in the url are dropped here and never returned.
pub fn github_repo(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let (host, path) = if let Some(rest) = remote.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        (host, path)
    } else if let Some((scheme, rest)) = remote.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "https" | "http" | "ssh" | "git"
        ) {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let host = host.split(':').next()?;
        (host, path)
    } else {
        return None;
    };
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let path = path.trim_start_matches('/').trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.len() <= 100
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid(owner) || !valid(name) {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_remotes_parse_to_owner_and_name_without_credentials() {
        for remote in [
            "https://github.com/acme/alpha.git",
            "https://github.com/acme/alpha",
            "https://x-access-token:ghp_secret@github.com/acme/alpha.git",
            "http://github.com/acme/alpha/",
            "ssh://git@github.com/acme/alpha.git",
            "ssh://git@github.com:22/acme/alpha.git",
            "git@github.com:acme/alpha.git",
            "git@github.com:acme/alpha",
        ] {
            assert_eq!(
                github_repo(remote).as_deref(),
                Some("acme/alpha"),
                "{remote}"
            );
        }
        for remote in [
            "",
            "https://gitlab.com/acme/alpha.git",
            "git@gitlab.com:acme/alpha.git",
            "https://github.com/acme",
            "https://github.com/acme/alpha/extra",
            "https://github.com/acme/../alpha",
            "file:///tmp/acme/alpha",
            "not a url",
        ] {
            assert_eq!(github_repo(remote), None, "{remote}");
        }
    }

    #[test]
    fn cache_serves_inside_the_ttl_and_refreshes_after() {
        let cache = Cache::new();
        let key = CacheKey {
            root: PathBuf::from("/state"),
            repo: "acme/alpha".to_string(),
            include_closed: false,
        };
        let start = Instant::now();
        let calls = std::cell::Cell::new(0);
        let load = || -> RepoRows {
            calls.set(calls.get() + 1);
            Ok(Vec::new())
        };
        let (_, fetched, cached) = cache.load(key.clone(), start, 1_000, TTL, load);
        assert!(!cached);
        assert_eq!(fetched, 1_000);
        let (_, fetched, cached) = cache.load(
            key.clone(),
            start + Duration::from_secs(29),
            29_000,
            TTL,
            load,
        );
        assert!(cached);
        assert_eq!(fetched, 1_000, "a cached row keeps when it was fetched");
        assert_eq!(calls.get(), 1);
        let (_, fetched, cached) = cache.load(
            key.clone(),
            start + Duration::from_secs(30),
            30_000,
            TTL,
            load,
        );
        assert!(!cached);
        assert_eq!(fetched, 30_000);
        assert_eq!(calls.get(), 2);
        let closed_key = CacheKey {
            include_closed: true,
            ..key
        };
        let (_, _, cached) = cache.load(
            closed_key,
            start + Duration::from_secs(31),
            31_000,
            TTL,
            load,
        );
        assert!(!cached, "include_closed is part of the cache key");
        assert_eq!(calls.get(), 3);
    }

    fn pull_row(repo: &str, number: u64) -> PullListItem {
        PullListItem {
            repo: repo.to_string(),
            number,
            title: format!("Pull {number}"),
            state: "open".to_string(),
            draft: true,
            url: format!("https://github.com/{repo}/pull/{number}"),
            author: "someone".to_string(),
            base: "main".to_string(),
            head: "branch".to_string(),
            additions: 1,
            deletions: 0,
            created_at: None,
            updated_at: None,
            verdict: "passing".to_string(),
            total_checks: 1,
        }
    }

    #[test]
    fn peek_reads_only_fresh_resident_rows_and_never_loads() {
        let cache = Cache::new();
        let root = PathBuf::from("/state");
        let key = CacheKey {
            root: root.clone(),
            repo: "acme/alpha".to_string(),
            include_closed: false,
        };
        let start = Instant::now();
        let row = pull_row("acme/alpha", 7);
        let (_, _, cached) = cache.load(
            key.clone(),
            start,
            1_000,
            TTL,
            || Ok(vec![row.clone()]),
        );
        assert!(!cached);
        let peeked = cache.peek_all_at(&root, start + Duration::from_secs(29), TTL);
        assert_eq!(
            peeked,
            vec![CachedPullRows {
                repo: "acme/alpha".to_string(),
                rows: vec![row.clone()],
                fetched_ms: 1_000,
            }],
            "a fresh resident row is returned with its fetch time"
        );
        assert!(
            cache
                .peek_all_at(&root, start + Duration::from_secs(30), TTL)
                .is_empty(),
            "an expired entry is cold, not loaded"
        );
        assert!(
            cache
                .peek_all_at(&PathBuf::from("/other"), start + Duration::from_secs(1), TTL)
                .is_empty(),
            "another state root does not see this cache"
        );

        let closed = CacheKey {
            include_closed: true,
            ..key
        };
        let closed_row = pull_row("acme/alpha", 8);
        let (loaded, _, _) = cache.load(closed, start, 2_000, TTL, || Ok(vec![closed_row.clone()]));
        assert!(loaded.is_ok());
        let peeked = cache.peek_all_at(&root, start + Duration::from_secs(1), TTL);
        assert_eq!(peeked.len(), 1);
        assert_eq!(peeked[0].rows, vec![closed_row], "closed-inclusive listing wins");
        assert_eq!(peeked[0].fetched_ms, 2_000);

        let broken_key = CacheKey {
            root: root.clone(),
            repo: "acme/broken".to_string(),
            include_closed: false,
        };
        let (loaded, _, cached) = cache.load(broken_key, start, 3_000, TTL, || Err("gh refused".to_string()));
        assert!(loaded.is_err());
        assert!(!cached);
        let peeked = cache.peek_all_at(&root, start + Duration::from_secs(1), TTL);
        assert_eq!(peeked.len(), 1, "a cached failure contributes no rows");
    }

    #[test]
    fn cache_keeps_a_failed_repository_read_as_a_result() {
        let cache = Cache::new();
        let key = CacheKey {
            root: PathBuf::from("/state"),
            repo: "acme/broken".to_string(),
            include_closed: false,
        };
        let start = Instant::now();
        let (rows, _, cached) = cache.load(key.clone(), start, 1_000, TTL, || {
            Err("gh refused: HTTP 502".to_string())
        });
        assert!(!cached);
        assert_eq!(rows, Err("gh refused: HTTP 502".to_string()));
        let (rows, fetched, cached) = cache.load(
            key,
            start + Duration::from_secs(1),
            2_000,
            TTL,
            || panic!("a fresh failure must not ask gh again"),
        );
        assert!(cached);
        assert_eq!(fetched, 1_000);
        assert_eq!(rows, Err("gh refused: HTTP 502".to_string()));
    }
}
