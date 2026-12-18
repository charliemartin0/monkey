//! The Claude Code engine adapter: one `claude -p --input-format stream-json`
//! child per awake thread, its own CLI sign-in, and a dispatch worktree.
//!
//! Monkey stores no Claude credential. The child gets the person's home and
//! shell basics so `claude` finds the session it already has; the protocol,
//! event projection and the dispatch contract are this crate's business.

mod dispatch;
mod probe;
mod stream;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use monkey_app::{
    Cost, Engine, EngineCapabilities, EngineError, EngineEvent, EngineKind, EngineState,
    EngineStatus, Session, SessionRequest,
};
use monkey_domain::Id;
use serde_json::{Value, json};

use crate::stream::Projection;

pub use dispatch::ClaudeDispatcher;
pub use probe::{MIN_VERSION, Probe};
pub use stream::{Projection as StreamProjection, ResultInfo, Step};

/// Everything the adapter needs to start a Claude child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeConfig {
    /// The `claude` executable. Resolved once, because a daemon has no shell PATH.
    pub bin: PathBuf,
    /// Optional `--model` value; empty leaves Claude Code's own default.
    pub model: String,
    /// Adapter state inside monkey's state root: session markers, dispatch
    /// worktrees and report artifacts.
    pub state_dir: PathBuf,
    /// Where a thread with no project works: the state root.
    pub work_dir: PathBuf,
    /// How long a status probe (`--version`, `auth status`) may take.
    pub probe_timeout: Duration,
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        ClaudeConfig {
            bin: PathBuf::from("claude"),
            model: String::new(),
            state_dir: PathBuf::new(),
            work_dir: PathBuf::new(),
            probe_timeout: Duration::from_secs(5),
        }
    }
}

impl ClaudeConfig {
    /// The hours a session may sit untouched before it is parked.
    pub const IDLE: Duration = Duration::from_secs(15 * 60);
}

/// Probes whether this Claude Code binary is installed and signed in.
pub fn probe(bin: &Path, timeout: Duration) -> Probe {
    probe::probe(bin, timeout)
}

/// The environment a Claude child gets: the person's home and shell basics so
/// the CLI finds its own sign-in. No `*_API_KEY` from the daemon is copied.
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

/// The engine behind the port.
pub struct ClaudeEngine {
    config: Arc<ClaudeConfig>,
    sessions: Mutex<HashMap<String, Arc<ClaudeSession>>>,
}

impl ClaudeEngine {
    pub fn start(config: ClaudeConfig) -> Result<ClaudeEngine, EngineError> {
        if config.state_dir.as_os_str().is_empty() {
            return Err(EngineError::Unconfigured(
                "claude-code needs a state directory for session markers".to_string(),
            ));
        }
        fs::create_dir_all(config.state_dir.join("sessions")).map_err(|error| {
            EngineError::Unconfigured(format!(
                "cannot make {}: {error}",
                config.state_dir.display()
            ))
        })?;
        Ok(ClaudeEngine {
            config: Arc::new(config),
            sessions: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn config(&self) -> &Arc<ClaudeConfig> {
        &self.config
    }

    /// Parks every session quiet for `idle` and not streaming. Its transcript
    /// stays in Claude's own store; the next prompt resumes by session id.
    pub fn reap(&self, idle: Duration) -> usize {
        let sessions = self.sessions.lock().expect("engine lock poisoned");
        let mut parked = 0;
        for session in sessions.values() {
            if session.quiet_for() < idle || !session.is_awake() {
                continue;
            }
            if !session.is_streaming() {
                session.park();
                parked += 1;
            }
        }
        parked
    }

    pub fn session_count(&self) -> usize {
        self.sessions.lock().expect("engine lock poisoned").len()
    }
}

impl Engine for ClaudeEngine {
    fn kind(&self) -> Option<EngineKind> {
        Some(EngineKind::ClaudeCode)
    }

    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::for_kind(EngineKind::ClaudeCode)
    }

    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        let key = request.thread.session_id().to_string();
        let mut sessions = self.sessions.lock().expect("engine lock poisoned");
        if let Some(session) = sessions.get(&key) {
            session.touch();
            session.refresh_system(&request.prompt.system);
            return Ok(session.clone());
        }
        let root = match request.project {
            Some(project) => project_root(project.roots()).ok_or_else(|| {
                EngineError::Unconfigured(format!(
                    "project {} has no folder to work in",
                    project.id()
                ))
            })?,
            None => self.config.work_dir.clone(),
        };
        if root.as_os_str().is_empty() {
            return Err(EngineError::Unconfigured(
                "no folder to work in: the engine needs a state root or a project".to_string(),
            ));
        }
        let model = request
            .model
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.config.model.clone());
        let session = Arc::new(ClaudeSession::new(
            Arc::clone(&self.config),
            root,
            claude_uuid(&key),
            request.prompt.system.clone(),
            model,
        ));
        sessions.insert(key, Arc::clone(&session));
        Ok(session)
    }
}

fn claude_uuid(session_id: &str) -> String {
    uuid::Uuid::parse_str(session_id)
        .unwrap_or_else(|_| uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, session_id.as_bytes()))
        .to_string()
}

/// The folder a session works in: the project's first root.
fn project_root(roots: &[String]) -> Option<PathBuf> {
    roots.iter().map(PathBuf::from).find(|root| root.is_dir())
}

#[derive(Default)]
struct SessionState {
    streaming: bool,
    last_cost: Option<Cost>,
}

/// One conversation with one Claude Code child.
pub struct ClaudeSession {
    config: Arc<ClaudeConfig>,
    model: String,
    project_dir: PathBuf,
    /// Claude's session id (a valid UUID, stable for this thread).
    session_uuid: String,
    marker: PathBuf,
    system: Mutex<String>,
    restart: AtomicBool,
    outbox: mpsc::Sender<EngineEvent>,
    inbox: Mutex<mpsc::Receiver<EngineEvent>>,
    running: Mutex<Option<Running>>,
    ever_spawned: AtomicBool,
    last_active: AtomicU64,
    closed: Arc<AtomicBool>,
    state: Arc<Mutex<SessionState>>,
}

struct Running {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    stderr: Arc<Mutex<String>>,
}

impl ClaudeSession {
    fn new(
        config: Arc<ClaudeConfig>,
        project_dir: PathBuf,
        session_uuid: String,
        system: String,
        model: String,
    ) -> ClaudeSession {
        let (outbox, inbox) = mpsc::channel();
        let marker = config
            .state_dir
            .join("sessions")
            .join(format!("{session_uuid}.started"));
        ClaudeSession {
            config,
            model,
            project_dir,
            session_uuid,
            marker,
            system: Mutex::new(system),
            restart: AtomicBool::new(false),
            outbox,
            inbox: Mutex::new(inbox),
            running: Mutex::new(None),
            ever_spawned: AtomicBool::new(false),
            last_active: AtomicU64::new(now_ms()),
            closed: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(SessionState::default())),
        }
    }

    fn touch(&self) {
        self.last_active.store(now_ms(), Ordering::Relaxed);
    }

    fn quiet_for(&self) -> Duration {
        Duration::from_millis(now_ms().saturating_sub(self.last_active.load(Ordering::Relaxed)))
    }

    fn is_awake(&self) -> bool {
        self.running
            .lock()
            .expect("session lock poisoned")
            .is_some()
    }

    fn refresh_system(&self, system: &str) {
        let changed = {
            let mut current = self.system.lock().expect("session system lock poisoned");
            if *current == system {
                false
            } else {
                *current = system.to_string();
                true
            }
        };
        if !changed || !self.is_awake() {
            return;
        }
        if self.is_streaming() {
            self.restart.store(true, Ordering::SeqCst);
        } else {
            self.park();
        }
    }

    fn is_streaming(&self) -> bool {
        self.state
            .lock()
            .expect("session state lock poisoned")
            .streaming
    }

    fn ensure(&self) -> Result<(), EngineError> {
        if self.is_awake() && !self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut running = self.running.lock().expect("session lock poisoned");
        if let Some(mut gone) = running.take() {
            kill_tree(&mut gone.child);
        }
        let resume = self.ever_spawned.load(Ordering::SeqCst) || self.marker.exists();
        let child = self.spawn(resume)?;
        self.ever_spawned.store(true, Ordering::SeqCst);
        self.closed.store(false, Ordering::SeqCst);
        *running = Some(child);
        Ok(())
    }

    fn spawn(&self, resume: bool) -> Result<Running, EngineError> {
        let mut args: Vec<String> = vec![
            "-p".to_string(),
            "--input-format".to_string(),
            "stream-json".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
            "--include-partial-messages".to_string(),
            "--permission-mode".to_string(),
            "bypassPermissions".to_string(),
            "--permission-prompts".to_string(),
            "none".to_string(),
        ];
        if !self.model.trim().is_empty() {
            args.push("--model".to_string());
            args.push(self.model.trim().to_string());
        }
        if resume {
            args.push("--resume".to_string());
            args.push(self.session_uuid.clone());
        } else {
            args.push("--session-id".to_string());
            args.push(self.session_uuid.clone());
        }
        let system = self
            .system
            .lock()
            .expect("session system lock poisoned")
            .clone();
        if !system.trim().is_empty() {
            args.push("--append-system-prompt".to_string());
            args.push(system);
        }
        let mut command = Command::new(&self.config.bin);
        command
            .args(&args)
            .current_dir(&self.project_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in curated_env(&self.config.bin) {
            command.env(name, value);
        }
        grouped(&mut command);
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                EngineError::Unavailable {
                    engine: EngineKind::ClaudeCode,
                    status: EngineStatus::MissingBinary,
                    detail: format!(
                        "claude was not found at {} or on PATH",
                        self.config.bin.display()
                    ),
                }
            } else {
                EngineError::Spawn(format!("{}: {error}", self.config.bin.display()))
            }
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::Spawn("Claude Code gave no stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::Spawn("Claude Code gave no stdout".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| EngineError::Spawn("Claude Code gave no stderr".to_string()))?;
        let stdin = Arc::new(Mutex::new(stdin));
        let tail = Arc::new(Mutex::new(String::new()));
        drain(stderr, Arc::clone(&tail));

        let outbox = self.outbox.clone();
        let closed = Arc::clone(&self.closed);
        let state = Arc::clone(&self.state);
        let marker = self.marker.clone();
        let reader_stderr = Arc::clone(&tail);
        thread::Builder::new()
            .name("claude-reader".to_string())
            .spawn(move || read(stdout, reader_stderr, outbox, closed, state, marker))
            .map_err(|error| EngineError::Spawn(format!("cannot start the reader: {error}")))?;

        Ok(Running {
            child,
            stdin,
            stderr: tail,
        })
    }

    fn stderr_tail(&self) -> String {
        self.running
            .lock()
            .expect("session lock poisoned")
            .as_ref()
            .and_then(|running| running.stderr.lock().ok().map(|tail| tail.clone()))
            .unwrap_or_default()
    }
}

impl Session for ClaudeSession {
    fn prompt(&self, text: &str) -> Result<(), EngineError> {
        self.touch();
        if self.restart.load(Ordering::SeqCst) && !self.is_streaming() {
            self.restart.store(false, Ordering::SeqCst);
            self.park();
        }
        self.ensure()?;
        self.state
            .lock()
            .expect("session state lock poisoned")
            .streaming = true;
        let running = self.running.lock().expect("session lock poisoned");
        let Some(running) = running.as_ref() else {
            self.state
                .lock()
                .expect("session state lock poisoned")
                .streaming = false;
            return Err(EngineError::Closed);
        };
        if let Err(error) = write_line(&running.stdin, &user_line(text)) {
            self.state
                .lock()
                .expect("session state lock poisoned")
                .streaming = false;
            return Err(error);
        }
        Ok(())
    }

    fn next(&self, wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        let inbox = self.inbox.lock().expect("inbox lock poisoned");
        match inbox.recv_timeout(wait) {
            Ok(event) => Ok(Some(event)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let tail = self.stderr_tail();
                if tail.trim().is_empty() {
                    Err(EngineError::Closed)
                } else {
                    Err(EngineError::Failed(format!(
                        "Claude Code exited: {}",
                        tail.trim()
                    )))
                }
            }
        }
    }

    fn answer(&self, ask: &Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Failed(format!(
            "ask {ask} is not waiting: claude-code does not ask the person"
        )))
    }

    fn decline(&self, ask: &Id) -> Result<(), EngineError> {
        Err(EngineError::Failed(format!(
            "ask {ask} is not waiting: claude-code does not ask the person"
        )))
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(self
            .state
            .lock()
            .expect("session state lock poisoned")
            .last_cost)
    }

    fn state(&self) -> Result<EngineState, EngineError> {
        let state = self.state.lock().expect("session state lock poisoned");
        Ok(EngineState {
            streaming: state.streaming,
            settled: !state.streaming,
            pending_async: false,
            context_percent: None,
            queued: 0,
        })
    }

    fn park(&self) {
        self.touch();
        self.state
            .lock()
            .expect("session state lock poisoned")
            .streaming = false;
        let mut running = self.running.lock().expect("session lock poisoned");
        if let Some(mut gone) = running.take() {
            kill_tree(&mut gone.child);
        }
        let inbox = self.inbox.lock().expect("inbox lock poisoned");
        while inbox.try_recv().is_ok() {}
        self.closed.store(false, Ordering::SeqCst);
    }
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        if let Ok(mut running) = self.running.lock()
            && let Some(mut gone) = running.take()
        {
            kill_tree(&mut gone.child);
        }
    }
}

fn user_line(text: &str) -> String {
    json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [{ "type": "text", "text": text }]
        },
        "parent_tool_use_id": null
    })
    .to_string()
}

fn write_line(stdin: &Arc<Mutex<ChildStdin>>, line: &str) -> Result<(), EngineError> {
    let mut stdin = stdin.lock().map_err(|_| EngineError::Closed)?;
    stdin
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|()| stdin.flush())
        .map_err(|error| EngineError::Failed(format!("Claude Code's stdin is closed: {error}")))
}

fn grouped(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as i32;
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn drain(stderr: impl std::io::Read + Send + 'static, tail: Arc<Mutex<String>>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        while let Ok(read) = reader.read_line(&mut line) {
            if read == 0 {
                return;
            }
            if let Ok(mut tail) = tail.lock() {
                tail.push_str(&line);
                if tail.len() > 4000 {
                    let from = tail.len() - 4000;
                    let from = (from..tail.len())
                        .find(|at| tail.is_char_boundary(*at))
                        .unwrap_or(tail.len());
                    *tail = tail[from..].to_string();
                }
            }
            line.clear();
        }
    });
}

const MAX_LINE_BYTES: usize = 32 * 1024 * 1024;

fn read(
    stdout: impl std::io::Read + Send + 'static,
    stderr: Arc<Mutex<String>>,
    outbox: mpsc::Sender<EngineEvent>,
    closed: Arc<AtomicBool>,
    state: Arc<Mutex<SessionState>>,
    marker: PathBuf,
) {
    let mut projection = Projection::new();
    let mut buffer = Vec::new();
    let mut lines = BufReader::new(stdout);
    loop {
        buffer.clear();
        match lines.read_until(b'\n', &mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        if buffer.len() > MAX_LINE_BYTES {
            state.lock().expect("session state lock poisoned").streaming = false;
            let _ = outbox.send(EngineEvent::Failed {
                message: "Claude Code sent a line over the size cap".to_string(),
            });
            break;
        }
        let line = trim(&buffer);
        if line.is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_slice(line) {
            Ok(value) => value,
            Err(error) => {
                state.lock().expect("session state lock poisoned").streaming = false;
                let _ = outbox.send(EngineEvent::Failed {
                    message: format!("Claude Code sent a line that is not JSON: {error}"),
                });
                break;
            }
        };
        let step = projection.line(&value);
        if let Some(info) = &step.result {
            if !info.is_error {
                let _ = fs::write(&marker, "started\n");
            }
            if let Some(usd) = info.cost_usd {
                let mut state = state.lock().expect("session state lock poisoned");
                state.last_cost = Some(Cost {
                    usd,
                    tokens: info.tokens.unwrap_or(0),
                    context_percent: None,
                });
            }
            state.lock().expect("session state lock poisoned").streaming = false;
        }
        for event in step.events {
            if outbox.send(event).is_err() {
                closed.store(true, Ordering::SeqCst);
                return;
            }
        }
    }
    closed.store(true, Ordering::SeqCst);
    let mut state = state.lock().expect("session state lock poisoned");
    if state.streaming {
        state.streaming = false;
        drop(state);
        let tail = stderr.lock().map(|tail| tail.clone()).unwrap_or_default();
        let message = if tail.trim().is_empty() {
            "Claude Code exited before finishing the turn".to_string()
        } else {
            format!("Claude Code exited: {}", tail.trim())
        };
        let _ = outbox.send(EngineEvent::Failed { message });
    }
}

fn trim(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && (line[end - 1] == b'\n' || line[end - 1] == b'\r') {
        end -= 1;
    }
    &line[..end]
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis() as u64)
        .unwrap_or(0)
}
