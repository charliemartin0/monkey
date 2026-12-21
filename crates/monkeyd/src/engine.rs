//! Which engine sits behind the port.
//!
//! With `[engine]` in `config.toml`, one omp child per awake thread answers, and
//! the daemon supervises it. Without it, the plain model endpoint keeps answering
//! through the same port, so the route, the store and the window see one shape
//! either way.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use monkey_app::{
    Cost, Dispatcher, Engine, EngineCapabilities, EngineError, EngineEvent, EngineKind,
    EngineState, EngineStatus, Model, ModelError, Prompt, Session, SessionRequest,
};

use crate::config::EngineConfig;

/// What probing an engine kind found. The window renders `status`; `version` and
/// `detail` are the CLI's own words, never a guessed state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub status: EngineStatus,
    pub version: Option<String>,
    pub detail: Option<String>,
}

/// Independent probes of every engine kind, cached briefly so routing a turn
/// or a dispatch does not spawn four CLI probes every time. Each kind is
/// probed with the same machinery the settings view uses (binary presence,
/// sign-in where the vendor documents it, omp version pin).
pub struct EngineRegistry {
    state: PathBuf,
    probe_fn: Arc<dyn Fn(EngineKind) -> Probe + Send + Sync>,
    ttl: Duration,
    cache: RwLock<HashMap<EngineKind, (Instant, Probe)>>,
}

impl EngineRegistry {
    pub fn new(state: &Path) -> EngineRegistry {
        Self::with_probe(state, Duration::from_secs(60), probe)
    }

    pub fn with_probe(
        state: &Path,
        ttl: Duration,
        probe_fn: impl Fn(EngineKind) -> Probe + Send + Sync + 'static,
    ) -> EngineRegistry {
        EngineRegistry {
            state: state.to_path_buf(),
            probe_fn: Arc::new(probe_fn),
            ttl,
            cache: RwLock::new(HashMap::new()),
        }
    }

    pub fn state(&self) -> &Path {
        &self.state
    }

    pub fn probe(&self, kind: EngineKind) -> Probe {
        if !self.ttl.is_zero()
            && let Some((at, cached)) = self
                .cache
                .read()
                .expect("engine probe cache lock poisoned")
                .get(&kind)
                .cloned()
            && at.elapsed() < self.ttl
        {
            return cached;
        }
        let checked = (self.probe_fn)(kind);
        self.cache
            .write()
            .expect("engine probe cache lock poisoned")
            .insert(kind, (Instant::now(), checked.clone()));
        checked
    }

    pub fn statuses(&self) -> Vec<(EngineKind, EngineStatus)> {
        EngineKind::ALL
            .into_iter()
            .map(|kind| (kind, self.probe(kind).status))
            .collect()
    }

    /// Every kind's cached probe, status, version and detail alike.
    pub fn probes(&self) -> Vec<(EngineKind, Probe)> {
        EngineKind::ALL
            .into_iter()
            .map(|kind| (kind, self.probe(kind)))
            .collect()
    }
}

/// What the daemon got: the engine to hand the routes, and the supervisor it
/// ticks when the engine is omp.
pub struct Started {
    pub engine: Arc<dyn Engine>,
    pub omp: Option<Arc<monkey_omp::OmpEngine>>,
    /// The same engine, for background work: a dispatch is one `task` item, not
    /// a conversation, so it has its own port and its own runs.
    pub dispatcher: Option<Arc<dyn Dispatcher>>,
}

/// A daemon-owned binding. Existing sessions retain their engine while future
/// opens use the newly installed binding.
pub struct Binding {
    current: RwLock<Started>,
    version: RwLock<VersionStatus>,
    pub activity: RwLock<()>,
    dispatches: RwLock<Weak<crate::dispatch::Dispatches>>,
    github: RwLock<Option<Arc<dyn monkey_app::GitHub>>>,
    state: RwLock<Option<PathBuf>>,
    routed: Mutex<HashMap<EngineKind, Arc<Started>>>,
    root_answer: Arc<monkey_app::root_answer::RootAnswerStaging>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionStatus {
    Unchecked,
    Ok,
    Missing,
    Incompatible,
    Timeout,
    Error,
}

impl VersionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchecked => "unchecked",
            Self::Ok => "ok",
            Self::Missing => "missing",
            Self::Incompatible => "incompatible",
            Self::Timeout => "timeout",
            Self::Error => "error",
        }
    }
}

impl Binding {
    pub fn new(started: Started, version: VersionStatus) -> Self {
        Self {
            current: RwLock::new(started),
            version: RwLock::new(version),
            activity: RwLock::new(()),
            dispatches: RwLock::new(Weak::new()),
            github: RwLock::new(None),
            state: RwLock::new(None),
            routed: Mutex::new(HashMap::new()),
            root_answer: Arc::new(monkey_app::root_answer::RootAnswerStaging::new()),
        }
    }

    pub fn set_state(&self, state: &Path) {
        *self.state.write().expect("engine state lock poisoned") = Some(state.to_path_buf());
    }

    fn state_root(&self) -> Option<PathBuf> {
        self.state.read().expect("engine state lock poisoned").clone()
    }

    /// Starts a non-configured engine kind on demand through the same
    /// [`start_section`] switch the engine picker uses, and keeps it for the
    /// daemon's lifetime so routed sessions and dispatches reuse one adapter.
    fn ensure_routed(
        &self,
        kind: EngineKind,
        model_hint: Option<&str>,
    ) -> Result<Arc<Started>, EngineError> {
        let mut routed = self.routed.lock().expect("routed engine lock poisoned");
        if let Some(found) = routed.get(&kind) {
            return Ok(Arc::clone(found));
        }
        let state = self.state_root().ok_or_else(|| {
            EngineError::Unconfigured(format!(
                "no state root to start {} for a routed session",
                kind.as_str()
            ))
        })?;
        let started = start_kind(&state, kind, model_hint).map_err(|detail| {
            EngineError::Unavailable {
                engine: kind,
                status: EngineStatus::Error,
                detail,
            }
        })?;
        if let Some(omp) = started.omp.as_ref()
            && let Some(dispatches) = self
                .dispatches
                .read()
                .expect("dispatch binding lock poisoned")
                .upgrade()
        {
            crate::bots::project(&**dispatches.store(), omp);
            crate::scheduler::supervise(
                omp.clone(),
                monkey_omp::EngineConfig::IDLE,
                Arc::clone(dispatches.drain()),
            );
        }
        let started = Arc::new(started);
        routed.insert(kind, Arc::clone(&started));
        Ok(started)
    }

    /// Gives an omp engine its Monkey host tools (dispatch, issue, PR tools).
    fn wire_host(&self, omp: &Arc<monkey_omp::OmpEngine>) {
        let dispatches = self
            .dispatches
            .read()
            .expect("dispatch binding lock poisoned")
            .clone();
        let github = self
            .github
            .read()
            .expect("github binding lock poisoned")
            .clone();
        let root_answer = Arc::clone(&self.root_answer);
        omp.set_host_dispatch(Arc::new(move |thread, context, tool, args| {
            let dispatches = dispatches
                .upgrade()
                .ok_or_else(|| "dispatch service unavailable".to_string())?;
            let _guard = dispatches.drain().enter()
                .ok_or_else(|| "daemon is restarting; retry shortly".to_string())?;
            match tool {
                "monkey.submit_root_answer" => {
                    let context = context.ok_or_else(|| {
                        "root answer turn context is missing or stale".to_string()
                    })?;
                    return root_answer.submit(thread, context, args);
                }
                "monkey.status_snapshot" => {
                    if !host_args(args, &[], &["project", "issue"]) {
                        return Err("unknown argument or invalid arguments".into());
                    }
                    let snapshot = monkey_app::status::status_snapshot_from_root(
                        &**dispatches.store(),
                        dispatches.clock().as_ref(),
                        thread,
                        arg_text(args, "project"),
                        arg_text(args, "issue"),
                    )
                    .map_err(|error| error.to_string())?;
                    return Ok(crate::status::snapshot_json(&snapshot).to_string());
                }
                "monkey.pr_list" => {
                    if !host_args(args, &[], &["project"]) {
                        return Err("unknown argument or invalid arguments".into());
                    }
                    let store = dispatches.store();
                    monkey_app::use_cases::require_root_thread(&**store, thread)
                        .map_err(|error| error.to_string())?;
                    let github = github
                        .clone()
                        .ok_or_else(|| "the GitHub service is unavailable".to_string())?;
                    let project = arg_text(args, "project");
                    let projects = match project {
                        Some(project) => vec![
                            monkey_app::use_cases::project(&**store, project)
                                .map_err(|error| error.to_string())?,
                        ],
                        None => monkey_app::use_cases::projects(&**store)
                            .map_err(|error| error.to_string())?,
                    };
                    let listing = crate::pull_list::list(
                        store.root(),
                        &projects,
                        github.as_ref(),
                        false,
                        dispatches.clock().now().millis(),
                    );
                    return Ok(host_pr_list_json(&listing, project).to_string());
                }
                tool if tool.starts_with("monkey.pr_") => {
                    let github = github
                        .clone()
                        .ok_or_else(|| "the GitHub service is unavailable".to_string())?;
                    return host_pr(github.as_ref(), &**dispatches.store(), tool, args);
                }
                _ => {}
            }
            let field = |key: &str| {
                args.get(key)
                    .and_then(serde_json::Value::as_str)
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| format!("{key} must be a nonempty string"))
            };
            match tool {
                "monkey.report_parent" if host_args(args, &["dispatch", "status", "body"], &[]) => {
                    dispatches
                        .report_to_parent(thread, field("dispatch")?, field("status")?, field("body")?)
                        .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({"reported": true}).to_string())
                }
                "monkey.dispatch" if host_args(args, &["bot", "project", "instruction"], &["issue"]) => {
                    let issue = args
                        .get("issue")
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| !value.trim().is_empty());
                    let dispatch = dispatches
                        .start_promptly(field("bot")?, field("project")?, field("instruction")?, thread, issue)
                        .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({"id": dispatch.id().as_str(), "state": dispatch.state().as_str(), "issue": dispatch.issue().map(|id| id.as_str())}).to_string())
                }
                "monkey.file_issue" if host_args(args, &["project", "title", "description", "state"], &[]) => {
                    let issue = dispatches
                        .file_issue(thread, field("project")?, field("title")?, field("description")?, field("state")?)
                        .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({"id": issue.id().as_str(), "status": issue.status().as_str()}).to_string())
                }
                "monkey.comment_issue" if host_args(args, &["project", "issue", "body"], &[]) => {
                    let issue = dispatches
                        .comment_issue(thread, field("project")?, field("issue")?, field("body")?)
                        .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({"id": issue.id().as_str(), "comments": issue.comments().len()}).to_string())
                }
                "monkey.propose_bot" if args.as_object().is_some_and(|o| o.len() == 4) => {
                    let evidence = args
                        .get("evidence")
                        .and_then(serde_json::Value::as_array)
                        .ok_or_else(|| "evidence must be an array".to_string())?
                        .iter()
                        .map(|v| {
                            v.as_str().map(str::to_string).ok_or_else(|| {
                                "evidence must contain citations".to_string()
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let proposal = dispatches
                        .propose_bot(thread, field("pattern")?, field("name")?, field("charter")?, &evidence)
                        .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({"id": proposal.id().as_str(), "ask": proposal.ask().as_str(), "state": proposal.state().as_str()}).to_string())
                }
                _ => Err("unknown host tool or invalid arguments".into()),
            }
        }));
    }

    pub fn set_dispatches(&self, dispatches: &Arc<crate::dispatch::Dispatches>) {
        *self
            .dispatches
            .write()
            .expect("dispatch binding lock poisoned") = Arc::downgrade(dispatches);
    }

    pub fn set_github(&self, github: Arc<dyn monkey_app::GitHub>) {
        *self.github.write().expect("github binding lock poisoned") = Some(github);
    }

    pub fn version(&self) -> VersionStatus {
        *self.version.read().expect("engine version lock poisoned")
    }

    pub fn set_version(&self, version: VersionStatus) {
        *self.version.write().expect("engine version lock poisoned") = version;
    }

    pub fn replace(&self, started: Started) {
        *self.current.write().expect("engine binding lock poisoned") = started;
        self.routed.lock().expect("routed engine lock poisoned").clear();
    }

    pub fn omp(&self) -> Option<Arc<monkey_omp::OmpEngine>> {
        self.current
            .read()
            .expect("engine binding lock poisoned")
            .omp
            .clone()
    }
}

pub fn check_version() -> VersionStatus {
    check_version_at(&omp_bin(), Duration::from_secs(5))
}

fn check_version_at(bin: &Path, timeout: Duration) -> VersionStatus {
    let mut output = match tempfile::tempfile() {
        Ok(file) => file,
        Err(_) => return VersionStatus::Error,
    };
    let copy = match output.try_clone() {
        Ok(file) => file,
        Err(_) => return VersionStatus::Error,
    };
    let mut command = Command::new(bin);
    let bin_dir = bin.parent().filter(|dir| !dir.as_os_str().is_empty());
    let path = bin_dir.map_or_else(
        || "/usr/local/bin:/usr/bin:/bin".to_string(),
        |dir| format!("{}:/usr/local/bin:/usr/bin:/bin", dir.display()),
    );
    command
        .arg("--version")
        .env_clear()
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(copy))
        .stderr(Stdio::null());
    let deadline = std::time::Instant::now() + timeout;
    // ETXTBSY clears as soon as the writer closes the binary; retry within the
    // deadline rather than reporting a healthy engine as errored.
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return VersionStatus::Missing;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return VersionStatus::Error,
        }
    };
    loop {
        if !output
            .metadata()
            .is_ok_and(|metadata| metadata.len() <= 256)
        {
            let _ = child.kill();
            let _ = child.wait();
            return VersionStatus::Error;
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return VersionStatus::Error,
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return VersionStatus::Timeout;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    if output.seek(SeekFrom::Start(0)).is_err() {
        return VersionStatus::Error;
    }
    let mut version = String::new();
    if output.take(256).read_to_string(&mut version).is_err() {
        return VersionStatus::Error;
    }
    if version.trim() == "omp/19.6.1" {
        VersionStatus::Ok
    } else {
        VersionStatus::Incompatible
    }
}
fn routed_target(
    current: Option<EngineKind>,
    requested: Option<EngineKind>,
) -> Option<EngineKind> {
    requested.filter(|kind| Some(*kind) != current)
}

impl Engine for Binding {
    fn kind(&self) -> Option<EngineKind> {
        let current = self.current.read().expect("engine binding lock poisoned");
        current.engine.kind()
    }

    fn capabilities(&self) -> EngineCapabilities {
        let current = self.current.read().expect("engine binding lock poisoned");
        current.engine.capabilities()
    }

    fn root_answer_staging(&self) -> Option<Arc<monkey_app::root_answer::RootAnswerStaging>> {
        Some(Arc::clone(&self.root_answer))
    }

    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        let current_kind = self
            .current
            .read()
            .expect("engine binding lock poisoned")
            .engine
            .kind();
        if let Some(kind) = routed_target(current_kind, request.engine) {
            let started = self.ensure_routed(kind, request.model)?;
            if let Some(omp) = &started.omp {
                self.wire_host(omp);
            }
            return started.engine.open(request);
        }
        let current = self.current.read().expect("engine binding lock poisoned");
        if let Some(omp) = &current.omp {
            self.wire_host(omp);
        }
        let engine = current.engine.clone();
        drop(current);
        engine.open(request)
    }
}

/// Optional string argument for the strict host tools.
fn arg_text<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Shapes the existing `/pulls` listing for `monkey.pr_list`: the shared cache
/// output plus read-only counts, bounds and omissions. It never adds a second
/// GitHub implementation or a write.
fn host_pr_list_json(
    listing: &crate::pull_list::Listing,
    project: Option<&str>,
) -> serde_json::Value {
    let mut value = crate::api::pull_list_json(listing);
    let open_limit = monkey_app::PULL_LIST_OPEN_LIMIT;
    let mut at_open_limit: Vec<String> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    let readable_repos = listing
        .repos
        .iter()
        .filter(|repo| repo.rows.is_ok())
        .count();
    let unreadable_repos = listing.repos.len().saturating_sub(readable_repos);
    if let Some(repos) = value
        .get_mut("repos")
        .and_then(serde_json::Value::as_array_mut)
    {
        for (index, repo) in repos.iter_mut().enumerate() {
            let source = listing.repos.get(index);
            let readable = source.is_some_and(|row| row.rows.is_ok());
            let listed = source.map_or(0, |row| match &row.rows {
                Ok(rows) => rows.len(),
                Err(_) => 0,
            });
            let capped = readable && listed >= open_limit;
            if let Some(name) = source.map(|row| row.repo.clone()) {
                if capped {
                    at_open_limit.push(name.clone());
                }
                if !readable {
                    unreadable.push(name);
                }
            }
            if let Some(object) = repo.as_object_mut() {
                object.insert("listed".to_string(), serde_json::json!(listed));
                object.insert("at_open_limit".to_string(), serde_json::json!(capped));
                object.insert("may_omit_additional".to_string(), serde_json::json!(capped));
            }
        }
    }
    let at_limit = at_open_limit.len();
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "scope".to_string(),
            serde_json::json!({
                "kind": if project.is_some() { "project" } else { "all_projects" },
                "project": project,
            }),
        );
        object.insert(
            "counts".to_string(),
            serde_json::json!({
                "pulls": listing.pulls.len(),
                "repos": listing.repos.len(),
                "readable_repos": readable_repos,
                "unreadable_repos": unreadable_repos,
                "repos_at_open_limit": at_limit,
            }),
        );
        object.insert(
            "omissions".to_string(),
            serde_json::json!({
                "at_open_limit": at_open_limit,
                "unreadable": unreadable,
                "note": format!(
                    "At most {open_limit} open pull requests are listed per repository; a repository at the limit may have additional open PRs not included. Unreadable repositories are not empty: see repos[].readable and repos[].error. Closed PRs and repositories outside the selected project origins are not included."
                ),
            }),
        );
        object.insert(
            "detail_policy".to_string(),
            serde_json::json!(
                "Use monkey.pr_get / monkey.pr_checks for at most a few specific PRs per turn (three or fewer); do not serially expand every listed PR. Disclose listed PRs whose details were not read and repositories that were unreadable or at the open-PR limit."
            ),
        );
    }
    value
}

/// The PR host tools. They read, open a draft, comment and edit title/body;
/// nothing here merges, marks ready or approves.
fn host_pr(
    github: &dyn monkey_app::GitHub,
    store: &dyn monkey_app::ProjectStore,
    tool: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())?;
    let check = |required: &[&str], optional: &[&str]| -> Result<(), String> {
        for key in required {
            let value = object
                .get(*key)
                .and_then(serde_json::Value::as_str)
                .filter(|text| !text.trim().is_empty());
            if value.is_none() {
                return Err(format!("{key} must be a nonempty string"));
            }
        }
        for (key, value) in object {
            if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
                return Err(format!("unknown argument {key:?}"));
            }
            if let Some(text) = value.as_str() {
                if text.trim().is_empty() {
                    return Err(format!("{key} must not be empty"));
                }
            } else if value.as_u64().is_none() {
                return Err(format!("{key} has the wrong type"));
            }
        }
        Ok(())
    };
    let text = |key: &str| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let number = || -> Result<Option<u64>, String> {
        match object.get("number") {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::Number(value)) => value
                .as_u64()
                .filter(|number| *number > 0)
                .map(Some)
                .ok_or_else(|| "number must be a positive integer".to_string()),
            Some(serde_json::Value::String(value)) => value
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|number| *number > 0)
                .map(Some)
                .ok_or_else(|| "number must be a positive integer".to_string()),
            Some(_) => Err("number must be a positive integer".to_string()),
        }
    };
    let pull_ref = || -> Result<monkey_app::prs::PullRef, String> {
        monkey_app::prs::pull_ref(text("repo"), number()?, text("url"))
            .map_err(|error| error.to_string())
    };
    match tool {
        "monkey.pr_get" => {
            check(&[], &["repo", "number", "url"])?;
            let pull =
                monkey_app::prs::overview(github, &pull_ref()?).map_err(|e| e.to_string())?;
            Ok(crate::api::pull_json(&pull).to_string())
        }
        "monkey.pr_checks" => {
            check(&[], &["repo", "number", "url"])?;
            let checks =
                monkey_app::prs::checks(github, &pull_ref()?).map_err(|e| e.to_string())?;
            Ok(crate::api::checks_json(&checks).to_string())
        }
        "monkey.pr_comments" => {
            check(&[], &["repo", "number", "url"])?;
            let comments =
                monkey_app::prs::comments(github, &pull_ref()?).map_err(|e| e.to_string())?;
            Ok(crate::api::comments_json(&comments).to_string())
        }
        "monkey.pr_comment" => {
            check(&["body"], &["repo", "number", "url"])?;
            let url =
                monkey_app::prs::comment(github, &pull_ref()?, text("body").unwrap_or_default())
                    .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "url": url }).to_string())
        }
        "monkey.pr_edit" => {
            check(&[], &["repo", "number", "url", "title", "body"])?;
            let pull = monkey_app::prs::edit(github, &pull_ref()?, text("title"), text("body"))
                .map_err(|e| e.to_string())?;
            Ok(crate::api::pull_json(&pull).to_string())
        }
        "monkey.pr_create" => {
            check(
                &["repo", "title", "base", "head"],
                &["body", "project", "issue"],
            )?;
            let link = match (text("project"), text("issue")) {
                (Some(project), Some(issue)) => Some(monkey_app::prs::IssueLink {
                    store,
                    project,
                    issue,
                }),
                (None, None) => None,
                _ => return Err("linking an issue needs both project and issue".to_string()),
            };
            let created = monkey_app::prs::create(
                github,
                text("repo").unwrap_or_default(),
                text("title").unwrap_or_default(),
                text("body").unwrap_or_default(),
                text("base").unwrap_or_default(),
                text("head").unwrap_or_default(),
                link,
            )
            .map_err(|error| error.to_string())?;
            let mut value = crate::api::pull_json(&created.pull);
            value["linked_issue"] = serde_json::json!(
                created
                    .linked_issue
                    .as_ref()
                    .map(|issue| issue.id().as_str())
            );
            Ok(value.to_string())
        }
        _ => Err("unknown host tool".into()),
    }
}

/// Required keys are nonempty strings, and no key sits outside the allowed set.
fn host_args(args: &serde_json::Value, required: &[&str], optional: &[&str]) -> bool {
    let Some(object) = args.as_object() else {
        return false;
    };
    let nonempty = |key: &str| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    };
    required.iter().copied().all(nonempty)
        && object.iter().all(|(key, value)| {
            (required.contains(&key.as_str()) || optional.contains(&key.as_str()))
                && value.as_str().is_some_and(|text| !text.trim().is_empty())
        })
}

impl Dispatcher for Binding {
    fn start(
        &self,
        request: &monkey_app::DispatchRequest<'_>,
    ) -> Result<Arc<dyn monkey_app::DispatchRun>, EngineError> {
        let routed = request
            .dispatch
            .route()
            .and_then(|route| route.engine())
            .and_then(EngineKind::parse);
        let current_kind = self
            .current
            .read()
            .expect("engine binding lock poisoned")
            .engine
            .kind();
        let dispatcher = match routed_target(current_kind, routed) {
            Some(kind) => self
                .ensure_routed(kind, request.model_override())?
                .dispatcher
                .clone(),
            None => self
                .current
                .read()
                .expect("engine binding lock poisoned")
                .dispatcher
                .clone(),
        }
        .ok_or_else(|| {
            EngineError::Unconfigured("no engine configured for dispatch".to_string())
        })?;
        dispatcher.start(request)
    }
}

struct Unavailable {
    kind: Option<EngineKind>,
    error: EngineError,
}

impl Engine for Unavailable {
    fn open(&self, _: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Err(self.error.clone())
    }

    fn kind(&self) -> Option<EngineKind> {
        self.kind
    }

    fn capabilities(&self) -> EngineCapabilities {
        self.kind
            .map(EngineCapabilities::for_kind)
            .unwrap_or_default()
    }
}

struct UnavailableDispatcher {
    error: EngineError,
}

impl Dispatcher for UnavailableDispatcher {
    fn start(
        &self,
        _request: &monkey_app::DispatchRequest<'_>,
    ) -> Result<Arc<dyn monkey_app::DispatchRun>, EngineError> {
        Err(self.error.clone())
    }
}

pub fn unavailable() -> Started {
    Started {
        engine: Arc::new(Unavailable {
            kind: None,
            error: EngineError::Unconfigured(
                "the engine is unavailable; open setup for details".to_string(),
            ),
        }),
        omp: None,
        dispatcher: None,
    }
}

/// An engine whose kind is selected but cannot answer right now. It boots the
/// daemon so the window can show the typed state, and it never answers as omp.
pub fn unavailable_for(kind: EngineKind, status: EngineStatus, detail: String) -> Started {
    let error = EngineError::Unavailable {
        engine: kind,
        status,
        detail,
    };
    Started {
        engine: Arc::new(Unavailable {
            kind: Some(kind),
            error: error.clone(),
        }),
        omp: None,
        dispatcher: Some(Arc::new(UnavailableDispatcher { error })),
    }
}

/// Reads `[engine]` and starts what it names.
pub fn start(state: &Path, model: Arc<dyn Model>) -> Result<Started, String> {
    match EngineConfig::load(state).map_err(|error| error.to_string())? {
        Some(section) => start_section(state, section),
        None => {
            let engine = Arc::new(ModelEngine::new(model));
            Ok(Started {
                engine: Arc::clone(&engine) as Arc<dyn Engine>,
                omp: None,
                dispatcher: None,
            })
        }
    }
}

/// Starts the engine one `[engine]` section names. omp keeps its preflight
/// errors; a CLI engine that is missing, logged out or not built yet is a typed
/// unavailable state rather than a daemon that refuses to boot or a fallback.
pub fn start_section(state: &Path, section: EngineConfig) -> Result<Started, String> {
    match section.kind {
        EngineKind::Omp => start_omp(state, section),
        EngineKind::ClaudeCode => start_claude(state, section),
        EngineKind::Codex => start_codex(state, section),
        EngineKind::GrokBuild => start_grok(state, section),
    }
}

fn start_claude(state: &Path, section: EngineConfig) -> Result<Started, String> {
    let bin = claude_bin();
    let checked = monkey_claude::probe(&bin, Duration::from_secs(5));
    if checked.status != EngineStatus::Ok {
        let detail = checked
            .detail
            .unwrap_or_else(|| "Claude Code is not available".to_string());
        return Ok(unavailable_for(EngineKind::ClaudeCode, checked.status, detail));
    }
    let config = monkey_claude::ClaudeConfig {
        bin,
        model: section.model,
        state_dir: section.agent_dir,
        work_dir: state.to_path_buf(),
        probe_timeout: Duration::from_secs(5),
    };
    let engine = match monkey_claude::ClaudeEngine::start(config) {
        Ok(engine) => Arc::new(engine),
        Err(error) => {
            return Ok(unavailable_for(
                EngineKind::ClaudeCode,
                EngineStatus::Error,
                error.to_string(),
            ));
        }
    };
    let dispatcher = monkey_claude::ClaudeDispatcher::new(&engine);
    Ok(Started {
        engine: Arc::clone(&engine) as Arc<dyn Engine>,
        omp: None,
        dispatcher: Some(Arc::new(dispatcher) as Arc<dyn Dispatcher>),
    })
}

fn start_codex(state: &Path, section: EngineConfig) -> Result<Started, String> {
    let bin = codex_bin();
    let checked = monkey_codex::probe(&bin, Duration::from_secs(5));
    if checked.status != EngineStatus::Ok {
        let detail = checked
            .detail
            .unwrap_or_else(|| "Codex CLI is not available".to_string());
        return Ok(unavailable_for(EngineKind::Codex, checked.status, detail));
    }
    let config = monkey_codex::CodexConfig {
        bin,
        model: section.model,
        state_dir: section.agent_dir,
        work_dir: state.to_path_buf(),
        probe_timeout: Duration::from_secs(5),
    };
    let engine = match monkey_codex::CodexEngine::start(config) {
        Ok(engine) => Arc::new(engine),
        Err(error) => {
            return Ok(unavailable_for(
                EngineKind::Codex,
                EngineStatus::Error,
                error.to_string(),
            ));
        }
    };
    let dispatcher = monkey_codex::CodexDispatcher::new(&engine);
    Ok(Started {
        engine: Arc::clone(&engine) as Arc<dyn Engine>,
        omp: None,
        dispatcher: Some(Arc::new(dispatcher) as Arc<dyn Dispatcher>),
    })
}

fn start_grok(state: &Path, section: EngineConfig) -> Result<Started, String> {
    let bin = grok_bin();
    let checked = monkey_grok::probe(&bin, Duration::from_secs(5));
    if checked.status != EngineStatus::Ok {
        let detail = checked
            .detail
            .unwrap_or_else(|| "Grok Build is not available".to_string());
        return Ok(unavailable_for(EngineKind::GrokBuild, checked.status, detail));
    }
    let config = monkey_grok::GrokConfig {
        bin,
        model: section.model,
        state_dir: section.agent_dir,
        work_dir: state.to_path_buf(),
        probe_timeout: Duration::from_secs(5),
    };
    let engine = match monkey_grok::GrokEngine::start(config) {
        Ok(engine) => Arc::new(engine),
        Err(error) => {
            return Ok(unavailable_for(
                EngineKind::GrokBuild,
                EngineStatus::Error,
                error.to_string(),
            ));
        }
    };
    let dispatcher = monkey_grok::GrokDispatcher::new(&engine);
    Ok(Started {
        engine: Arc::clone(&engine) as Arc<dyn Engine>,
        omp: None,
        dispatcher: Some(Arc::new(dispatcher) as Arc<dyn Dispatcher>),
    })
}

fn default_agent_dir(kind: EngineKind) -> &'static str {
    match kind {
        EngineKind::Omp => "omp",
        EngineKind::ClaudeCode => "claude",
        EngineKind::Codex => "codex",
        EngineKind::GrokBuild => "grok",
    }
}

/// Starts one engine kind for routing: the configured kind uses its stored
/// section, another kind gets that kind's default directory and the configured
/// key file, and the routed model rides on the request. The probe gates it the
/// same way the router's candidate registry does.
pub fn start_kind(
    state: &Path,
    kind: EngineKind,
    model_hint: Option<&str>,
) -> Result<Started, String> {
    let checked = probe(kind);
    if checked.status != EngineStatus::Ok {
        return Err(format!(
            "{} is {}",
            kind.as_str(),
            checked.status.as_str()
        ));
    }
    let loaded = EngineConfig::load(state).map_err(|error| error.to_string())?;
    let section = match loaded {
        Some(section) if section.kind == kind => section,
        other => {
            let key_file = other
                .map(|section| section.key_file)
                .unwrap_or_else(|| state.join("model.key"));
            let model = model_hint
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    crate::config::RouteConfig::load(state)
                        .ok()
                        .and_then(|route| route.default_model)
                })
                .unwrap_or_default();
            EngineConfig {
                kind,
                model,
                overlay: None,
                key_file,
                agent_dir: state.join("engine").join(default_agent_dir(kind)),
            }
        }
    };
    start_section(state, section)
}

fn start_omp(state: &Path, section: EngineConfig) -> Result<Started, String> {
    let dispatch_budget = crate::config::DispatchConfig::load(state)
        .map_err(|error| error.to_string())?
        .budget();
    let config = monkey_omp::EngineConfig {
        dispatch_budget,
        bin: omp_bin(),
        model: section.model,
        agent_dir: section.agent_dir,
        overlay: section.overlay,
        key_file: section.key_file,
        // The root bot's own thread is about no project: it works in the
        // state root, which is the daemon's own folder.
        work_dir: state.to_path_buf(),
        ..monkey_omp::EngineConfig::default()
    };
    let engine = Arc::new(monkey_omp::OmpEngine::start(config).map_err(|error| error.to_string())?);
    let dispatcher = monkey_omp::OmpDispatcher::new(&engine).map_err(|error| error.to_string())?;
    Ok(Started {
        engine: Arc::clone(&engine) as Arc<dyn Engine>,
        omp: Some(engine),
        dispatcher: Some(Arc::new(dispatcher) as Arc<dyn Dispatcher>),
    })
}

pub fn start_managed(
    state: &Path,
    selector: &str,
    key_file: &Path,
    agent_dir: &Path,
    overlay: Option<PathBuf>,
) -> Result<Started, String> {
    let dispatch_budget = crate::config::DispatchConfig::load(state)
        .map_err(|error| error.to_string())?
        .budget();
    let config = monkey_omp::EngineConfig {
        dispatch_budget,
        bin: omp_bin(),
        model: selector.to_string(),
        agent_dir: agent_dir.to_path_buf(),
        key_file: key_file.to_path_buf(),
        work_dir: state.to_path_buf(),
        overlay,
        ..monkey_omp::EngineConfig::default()
    };
    let engine = Arc::new(monkey_omp::OmpEngine::start(config).map_err(|e| e.to_string())?);
    let dispatcher = monkey_omp::OmpDispatcher::new(&engine).map_err(|e| e.to_string())?;
    Ok(Started {
        engine: Arc::clone(&engine) as Arc<dyn Engine>,
        omp: Some(engine),
        dispatcher: Some(Arc::new(dispatcher)),
    })
}

/// The `omp` executable: `$MONKEY_OMP`, else a bun global install, else `PATH`.
///
/// A daemon has no shell startup file, so the bun install is named explicitly
/// rather than hoped for.
pub(crate) fn omp_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("MONKEY_OMP") {
        return PathBuf::from(path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let installed = Path::new(&home).join(".bun/bin/omp");
        if installed.exists() {
            return installed;
        }
    }
    PathBuf::from("omp")
}

/// The `claude` executable: `$MONKEY_CLAUDE`, else the native install under
/// `~/.local/bin`, else `PATH`. Each CLI is signed in on its own; monkey passes
/// the person's home through and never holds or forwards an API key.
pub(crate) fn claude_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("MONKEY_CLAUDE") {
        return PathBuf::from(path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let installed = Path::new(&home).join(".local/bin/claude");
        if installed.exists() {
            return installed;
        }
    }
    PathBuf::from("claude")
}

pub(crate) fn codex_bin() -> PathBuf {
    std::env::var_os("MONKEY_CODEX")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("codex"))
}

pub(crate) fn grok_bin() -> PathBuf {
    std::env::var_os("MONKEY_GROK")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("grok"))
}

pub fn bin_for(kind: EngineKind) -> PathBuf {
    match kind {
        EngineKind::Omp => omp_bin(),
        EngineKind::ClaudeCode => claude_bin(),
        EngineKind::Codex => codex_bin(),
        EngineKind::GrokBuild => grok_bin(),
    }
}

/// Probes one engine kind: binary present, version compatible, and each CLI's
/// own sign-in check where the vendor documents one.
pub fn probe(kind: EngineKind) -> Probe {
    if kind == EngineKind::Omp {
        let status = check_version();
        let mapped = match status {
            VersionStatus::Ok => EngineStatus::Ok,
            VersionStatus::Missing => EngineStatus::MissingBinary,
            VersionStatus::Incompatible => EngineStatus::Incompatible,
            VersionStatus::Timeout => EngineStatus::Timeout,
            VersionStatus::Error => EngineStatus::Error,
            VersionStatus::Unchecked => EngineStatus::Unchecked,
        };
        return Probe {
            status: mapped,
            version: (status == VersionStatus::Ok).then(|| "omp/19.6.1".to_string()),
            detail: (status == VersionStatus::Incompatible)
                .then(|| format!("omp must be 19.6.1; found {}", omp_bin().display())),
        };
    }
    if kind == EngineKind::ClaudeCode {
        let checked = monkey_claude::probe(&claude_bin(), Duration::from_secs(5));
        return Probe {
            status: checked.status,
            version: checked.version,
            detail: checked.detail,
        };
    }
    if kind == EngineKind::Codex {
        let checked = monkey_codex::probe(&codex_bin(), Duration::from_secs(5));
        return Probe {
            status: checked.status,
            version: checked.version,
            detail: checked.detail,
        };
    }
    let bin = grok_bin();
    let checked = monkey_grok::probe(&bin, Duration::from_secs(5));
    Probe {
        status: checked.status,
        version: checked.version,
        detail: checked.detail,
    }
}

/// The pre-engine path: one model call per turn, behind the engine port.
pub struct ModelEngine {
    model: Arc<dyn Model>,
}

impl ModelEngine {
    pub fn new(model: Arc<dyn Model>) -> ModelEngine {
        ModelEngine { model }
    }
}

impl Engine for ModelEngine {
    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Ok(Arc::new(ModelSession {
            model: Arc::clone(&self.model),
            prompt: request.prompt.clone(),
            events: Mutex::new(VecDeque::new()),
        }))
    }
}

struct ModelSession {
    model: Arc<dyn Model>,
    prompt: Prompt,
    events: Mutex<VecDeque<EngineEvent>>,
}

impl Session for ModelSession {
    /// One model call, made here so a configuration error reaches the person as
    /// an error and leaves only their own words in the transcript.
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        let reply = self.model.reply(&self.prompt).map_err(from_model)?;
        let mut events = self.events.lock().expect("session lock poisoned");
        events.push_back(EngineEvent::Text {
            id: String::new(),
            text: reply,
        });
        events.push_back(EngineEvent::Settled);
        Ok(())
    }

    fn next(&self, _wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        Ok(self
            .events
            .lock()
            .expect("session lock poisoned")
            .pop_front())
    }

    fn answer(&self, _ask: &monkey_domain::Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured(
            "the model endpoint asks no questions".to_string(),
        ))
    }

    fn decline(&self, _ask: &monkey_domain::Id) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured(
            "the model endpoint asks no questions".to_string(),
        ))
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(None)
    }

    fn state(&self) -> Result<EngineState, EngineError> {
        Ok(EngineState {
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
        })
    }

    fn park(&self) {}
}

fn from_model(error: ModelError) -> EngineError {
    match error {
        ModelError::Unconfigured(message) => EngineError::Unconfigured(message),
        other => EngineError::Failed(other.to_string()),
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn version_check_handles_pinned_incompatible_missing_error_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("omp");
        let write = |script: &str| {
            std::fs::write(&binary, script).unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        // Branches must separate by orders of magnitude, not by ms-level
        // bounds that lose scheduling races on a loaded machine: the healthy
        // scripts exit at once but get a wide timeout, and the hanging
        // script outlives its deadline by minutes, so only a genuinely hung
        // version check can land in `Timeout`.
        let slack = Duration::from_secs(30);
        assert_eq!(check_version_at(&binary, slack), VersionStatus::Missing);
        write("#!/bin/sh\nprintf 'omp/19.6.1\\n'\n");
        assert_eq!(check_version_at(&binary, slack), VersionStatus::Ok);
        let busy = std::fs::OpenOptions::new()
            .write(true)
            .open(&binary)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(busy);
        });
        assert_eq!(check_version_at(&binary, slack), VersionStatus::Ok);
        release.join().unwrap();
        write("#!/bin/sh\nprintf 'omp/99.0.0\\n'\n");
        assert_eq!(
            check_version_at(&binary, slack),
            VersionStatus::Incompatible
        );
        write("#!/bin/sh\nexit 1\n");
        assert_eq!(check_version_at(&binary, slack), VersionStatus::Error);
        write("#!/bin/sh\nexec sleep 60\n");
        assert_eq!(
            check_version_at(&binary, Duration::from_secs(1)),
            VersionStatus::Timeout
        );
    }

#[cfg(test)]
mod routing_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn registry_caches_probes_until_the_ttl_expires() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let registry = EngineRegistry::with_probe(
            Path::new("/tmp"),
            Duration::from_secs(60),
            move |kind| {
                counter.fetch_add(1, Ordering::SeqCst);
                Probe {
                    status: if kind == EngineKind::ClaudeCode {
                        EngineStatus::LoggedOut
                    } else {
                        EngineStatus::Ok
                    },
                    version: None,
                    detail: None,
                }
            },
        );
        assert_eq!(
            registry.probe(EngineKind::ClaudeCode).status,
            EngineStatus::LoggedOut
        );
        assert_eq!(
            registry.probe(EngineKind::ClaudeCode).status,
            EngineStatus::LoggedOut
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let statuses = registry.statuses();
        assert_eq!(statuses.len(), 4);
        assert_eq!(calls.load(Ordering::SeqCst), 4, "each kind probed once");

        let fresh = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&fresh);
        let registry = EngineRegistry::with_probe(
            Path::new("/tmp"),
            Duration::ZERO,
            move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                Probe {
                    status: EngineStatus::Ok,
                    version: None,
                    detail: None,
                }
            },
        );
        registry.probe(EngineKind::Omp);
        registry.probe(EngineKind::Omp);
        assert_eq!(fresh.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_session_or_dispatch_routes_only_to_a_different_kind() {
        assert_eq!(
            routed_target(Some(EngineKind::Omp), Some(EngineKind::ClaudeCode)),
            Some(EngineKind::ClaudeCode)
        );
        assert_eq!(
            routed_target(Some(EngineKind::Omp), Some(EngineKind::Omp)),
            None
        );
        assert_eq!(routed_target(Some(EngineKind::Omp), None), None);
        assert_eq!(
            routed_target(None, Some(EngineKind::Omp)),
            Some(EngineKind::Omp)
        );
        assert_eq!(routed_target(None, None), None);
    }
}
}
