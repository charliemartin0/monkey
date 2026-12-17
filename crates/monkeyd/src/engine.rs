//! Which engine sits behind the port.
//!
//! With `[engine]` in `config.toml`, one omp child per awake thread answers, and
//! the daemon supervises it. Without it, the plain model endpoint keeps answering
//! through the same port, so the route, the store and the window see one shape
//! either way.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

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
        }
    }

    pub fn set_dispatches(&self, dispatches: &Arc<crate::dispatch::Dispatches>) {
        *self
            .dispatches
            .write()
            .expect("dispatch binding lock poisoned") = Arc::downgrade(dispatches);
    }

    pub fn version(&self) -> VersionStatus {
        *self.version.read().expect("engine version lock poisoned")
    }

    pub fn set_version(&self, version: VersionStatus) {
        *self.version.write().expect("engine version lock poisoned") = version;
    }

    pub fn replace(&self, started: Started) {
        *self.current.write().expect("engine binding lock poisoned") = started;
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
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return VersionStatus::Missing;
        }
        Err(_) => return VersionStatus::Error,
    };
    let deadline = std::time::Instant::now() + timeout;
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
impl Engine for Binding {
    fn kind(&self) -> Option<EngineKind> {
        let current = self.current.read().expect("engine binding lock poisoned");
        current.engine.kind()
    }

    fn capabilities(&self) -> EngineCapabilities {
        let current = self.current.read().expect("engine binding lock poisoned");
        current.engine.capabilities()
    }

    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        let current = self.current.read().expect("engine binding lock poisoned");
        if let Some(omp) = &current.omp {
            let dispatches = self
                .dispatches
                .read()
                .expect("dispatch binding lock poisoned")
                .clone();
            omp.set_host_dispatch(Arc::new(move |thread, tool, args| {
                let dispatches = dispatches.upgrade().ok_or_else(|| "dispatch service unavailable".to_string())?;
                let field = |key: &str| args.get(key).and_then(serde_json::Value::as_str)
                    .filter(|v| !v.trim().is_empty()).ok_or_else(|| format!("{key} must be a nonempty string"));
                match tool {
                    "monkey.report_parent" if host_args(args, &["dispatch", "status", "body"], &[]) => {
                        dispatches.report_to_parent(thread, field("dispatch")?, field("status")?, field("body")?).map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({"reported": true}).to_string())
                    }
                    "monkey.dispatch" if host_args(args, &["bot", "project", "instruction"], &["issue"]) => {
                        let issue = args.get("issue").and_then(serde_json::Value::as_str).filter(|value| !value.trim().is_empty());
                        let dispatch = dispatches.start_promptly(field("bot")?, field("project")?, field("instruction")?, thread, issue).map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({"id": dispatch.id().as_str(), "state": dispatch.state().as_str(), "issue": dispatch.issue().map(|id| id.as_str())}).to_string())
                    }
                    "monkey.file_issue" if host_args(args, &["project", "title", "description", "state"], &[]) => {
                        let issue = dispatches.file_issue(thread, field("project")?, field("title")?, field("description")?, field("state")?).map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({"id": issue.id().as_str(), "status": issue.status().as_str()}).to_string())
                    }
                    "monkey.comment_issue" if host_args(args, &["project", "issue", "body"], &[]) => {
                        let issue = dispatches.comment_issue(thread, field("project")?, field("issue")?, field("body")?).map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({"id": issue.id().as_str(), "comments": issue.comments().len()}).to_string())
                    }
                    "monkey.propose_bot" if args.as_object().is_some_and(|o| o.len() == 4) => {
                        let evidence = args.get("evidence").and_then(serde_json::Value::as_array).ok_or_else(|| "evidence must be an array".to_string())?
                            .iter().map(|v| v.as_str().map(str::to_string).ok_or_else(|| "evidence must contain citations".to_string())).collect::<Result<Vec<_>, _>>()?;
                        let proposal = dispatches.propose_bot(thread, field("pattern")?, field("name")?, field("charter")?, &evidence).map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({"id": proposal.id().as_str(), "ask": proposal.ask().as_str(), "state": proposal.state().as_str()}).to_string())
                    }
                    _ => Err("unknown host tool or invalid arguments".into()),
                }
            }));
        }
        let engine = current.engine.clone();
        drop(current);
        engine.open(request)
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
        let dispatcher = self
            .current
            .read()
            .expect("engine binding lock poisoned")
            .dispatcher
            .clone()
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
        kind => {
            let probe = probe(kind);
            let detail = probe
                .detail
                .unwrap_or_else(|| format!("{} is not available", kind.label()));
            Ok(unavailable_for(kind, probe.status, detail))
        }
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

fn start_omp(state: &Path, section: EngineConfig) -> Result<Started, String> {
    let config = monkey_omp::EngineConfig {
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
    let config = monkey_omp::EngineConfig {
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

/// The environment every vendor CLI child gets: the person's own home and
/// shell basics so the CLI finds the sign-in it already has. It deliberately
/// does not copy `*_API_KEY` values from the daemon.
pub(crate) fn curated_env(bin: &Path) -> Vec<(String, String)> {
    let mut env = Vec::new();
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TZ",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "LC_MESSAGES",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "SSH_AUTH_SOCK",
    ] {
        if let Ok(value) = std::env::var(name) {
            env.push((name.to_string(), value));
        }
    }
    let base = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_string());
    let path = match bin.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        Some(dir) => format!("{}:{base}", dir.display()),
        None => base,
    };
    env.push(("PATH".to_string(), path));
    env.push(("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()));
    env
}

enum VersionFailure {
    Missing,
    Timeout,
    Error(String),
}

fn version_output(bin: &Path, timeout: Duration) -> Result<String, VersionFailure> {
    let mut output =
        tempfile::tempfile().map_err(|_| VersionFailure::Error("no temp file".into()))?;
    let copy = output
        .try_clone()
        .map_err(|_| VersionFailure::Error("no temp file".into()))?;
    let mut command = Command::new(bin);
    command
        .arg("--version")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::from(copy))
        .stderr(Stdio::null());
    for (name, value) in curated_env(bin) {
        command.env(name, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(VersionFailure::Missing);
        }
        Err(error) => return Err(VersionFailure::Error(error.to_string())),
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if !output
            .metadata()
            .is_ok_and(|metadata| metadata.len() <= 2048)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(VersionFailure::Error("version output was too large".into()));
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => {
                return Err(VersionFailure::Error(
                    "version check exited non-zero".into(),
                ));
            }
            Err(error) => return Err(VersionFailure::Error(error.to_string())),
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(VersionFailure::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    if output.seek(SeekFrom::Start(0)).is_err() {
        return Err(VersionFailure::Error("cannot read version output".into()));
    }
    let mut version = String::new();
    if output.take(2048).read_to_string(&mut version).is_err() {
        return Err(VersionFailure::Error("version output was not UTF-8".into()));
    }
    Ok(version
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string())
}

/// Probes one engine kind: binary present, and for omp the pinned version.
/// Claude Code's own `auth status` is layered on here when its adapter ships.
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
    let bin = bin_for(kind);
    match version_output(&bin, Duration::from_secs(5)) {
        Ok(version) => Probe {
            status: EngineStatus::NotSupported,
            version: (!version.is_empty()).then_some(version),
            detail: Some(format!(
                "Monkey's {} adapter has not shipped yet",
                kind.label()
            )),
        },
        Err(VersionFailure::Missing) => Probe {
            status: EngineStatus::MissingBinary,
            version: None,
            detail: Some(format!(
                "{} was not found at {} or on PATH",
                kind.binary(),
                bin.display()
            )),
        },
        Err(VersionFailure::Timeout) => Probe {
            status: EngineStatus::Timeout,
            version: None,
            detail: Some(format!("{} --version timed out", kind.binary())),
        },
        Err(VersionFailure::Error(reason)) => Probe {
            status: EngineStatus::Error,
            version: None,
            detail: Some(format!("{} --version failed: {reason}", kind.binary())),
        },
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
        assert_eq!(
            check_version_at(&binary, Duration::from_millis(100)),
            VersionStatus::Missing
        );
        write("#!/bin/sh\nprintf 'omp/19.6.1\\n'\n");
        assert_eq!(
            check_version_at(&binary, Duration::from_secs(1)),
            VersionStatus::Ok
        );
        write("#!/bin/sh\nprintf 'omp/99.0.0\\n'\n");
        assert_eq!(
            check_version_at(&binary, Duration::from_secs(1)),
            VersionStatus::Incompatible
        );
        write("#!/bin/sh\nexit 1\n");
        assert_eq!(
            check_version_at(&binary, Duration::from_secs(1)),
            VersionStatus::Error
        );
        write("#!/bin/sh\nexec sleep 2\n");
        assert_eq!(
            check_version_at(&binary, Duration::from_millis(50)),
            VersionStatus::Timeout
        );
    }
}
