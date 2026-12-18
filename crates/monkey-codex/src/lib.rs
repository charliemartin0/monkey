//! The Codex CLI engine adapter: one `codex exec --json` child per turn, its
//! own CLI sign-in, resume by thread id, and a dispatch worktree.
//!
//! Monkey stores no OpenAI credential. The child gets the person's home and
//! shell basics so `codex` finds the session it already has; the protocol,
//! event projection and the dispatch contract are this crate's business.
//!
//! Codex `exec` has no persistent stream or system-prompt flag: a session is a
//! process per turn, resumed by the thread id Codex assigned, with the bot's
//! rules carried as a leading block in each prompt.

mod dispatch;
mod probe;
mod stream;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use monkey_app::{
    Cost, Engine, EngineCapabilities, EngineError, EngineEvent, EngineKind, EngineState,
    EngineStatus, Session, SessionRequest,
};
use monkey_domain::Id;
use serde_json::Value;

use crate::stream::Projection;

pub use dispatch::CodexDispatcher;
pub use probe::{MIN_VERSION, Probe};
pub use stream::{Projection as StreamProjection, ResultInfo, Step};

/// Everything the adapter needs to start a Codex child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexConfig {
    /// The `codex` executable. Resolved once, because a daemon has no shell PATH.
    pub bin: PathBuf,
    /// Optional `--model` value; empty leaves Codex's own default.
    pub model: String,
    /// Adapter state inside monkey's state root: session markers, dispatch
    /// worktrees and report artifacts.
    pub state_dir: PathBuf,
    /// Where a thread with no project works: the state root.
    pub work_dir: PathBuf,
    /// How long a status probe (`--version`, `login status`) may take.
    pub probe_timeout: Duration,
}

impl Default for CodexConfig {
    fn default() -> Self {
        CodexConfig {
            bin: PathBuf::from("codex"),
            model: String::new(),
            state_dir: PathBuf::new(),
            work_dir: PathBuf::new(),
            probe_timeout: Duration::from_secs(5),
        }
    }
}

impl CodexConfig {
    /// The hours a session may sit untouched before it is parked.
    pub const IDLE: Duration = Duration::from_secs(15 * 60);
}

/// Probes whether this Codex CLI binary is installed and signed in.
pub fn probe(bin: &Path, timeout: Duration) -> Probe {
    probe::probe(bin, timeout)
}

/// The environment a Codex child gets: the person's home and shell basics so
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

/// The engine behind the port.
pub struct CodexEngine {
    config: Arc<CodexConfig>,
    sessions: Mutex<HashMap<String, Arc<CodexSession>>>,
}

impl CodexEngine {
    pub fn start(config: CodexConfig) -> Result<CodexEngine, EngineError> {
        if config.state_dir.as_os_str().is_empty() {
            return Err(EngineError::Unconfigured(
                "codex needs a state directory for session markers".to_string(),
            ));
        }
        fs::create_dir_all(config.state_dir.join("sessions")).map_err(|error| {
            EngineError::Unconfigured(format!(
                "cannot make {}: {error}",
                config.state_dir.display()
            ))
        })?;
        Ok(CodexEngine {
            config: Arc::new(config),
            sessions: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn config(&self) -> &Arc<CodexConfig> {
        &self.config
    }

    /// Parks every session quiet for `idle` and not streaming. Its transcript
    /// stays in Codex's own store; the next prompt resumes by thread id.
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

impl Engine for CodexEngine {
    fn kind(&self) -> Option<EngineKind> {
        Some(EngineKind::Codex)
    }

    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::for_kind(EngineKind::Codex)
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
        let session = Arc::new(CodexSession::new(
            Arc::clone(&self.config),
            root,
            session_key(&key),
            request.prompt.system.clone(),
            model,
        ));
        sessions.insert(key, Arc::clone(&session));
        Ok(session)
    }
}

fn session_key(session_id: &str) -> String {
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
}

/// One conversation with Codex CLI: one `codex exec` child per prompt,
/// resumed by the thread id Codex assigned on the first turn.
pub struct CodexSession {
    config: Arc<CodexConfig>,
    model: String,
    project_dir: PathBuf,
    marker: PathBuf,
    system: Mutex<String>,
    thread_id: Arc<Mutex<Option<String>>>,
    outbox: mpsc::Sender<EngineEvent>,
    inbox: Mutex<mpsc::Receiver<EngineEvent>>,
    running: Arc<Mutex<Option<Running>>>,
    last_active: AtomicU64,
    closed: Arc<AtomicBool>,
    state: Arc<Mutex<SessionState>>,
}

struct Running {
    child: Child,
    stderr: Arc<Mutex<String>>,
}

impl CodexSession {
    fn new(
        config: Arc<CodexConfig>,
        project_dir: PathBuf,
        key: String,
        system: String,
        model: String,
    ) -> CodexSession {
        let (outbox, inbox) = mpsc::channel();
        let marker = config
            .state_dir
            .join("sessions")
            .join(format!("{key}.thread"));
        let stored = fs::read_to_string(&marker)
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        CodexSession {
            config,
            model,
            project_dir,
            marker,
            system: Mutex::new(system),
            thread_id: Arc::new(Mutex::new(stored)),
            outbox,
            inbox: Mutex::new(inbox),
            running: Arc::new(Mutex::new(None)),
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
        *self.system.lock().expect("session system lock poisoned") = system.to_string();
    }

    fn is_streaming(&self) -> bool {
        self.state
            .lock()
            .expect("session state lock poisoned")
            .streaming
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

/// The args every Codex run shares: JSONL events, no approval prompts and no
/// sandbox (Charlie's rule; dispatch is isolated by its worktree), and no Git
/// repository requirement because the root bot's state root may not be one.
pub(crate) fn base_args(model: &str) -> Vec<String> {
    let mut args = vec![
        "exec".to_string(),
        "--json".to_string(),
        "--dangerously-bypass-approvals-and-sandbox".to_string(),
        "--skip-git-repo-check".to_string(),
    ];
    if !model.trim().is_empty() {
        args.push("--model".to_string());
        args.push(model.trim().to_string());
    }
    args
}

fn session_prompt(system: &str, text: &str) -> String {
    if system.trim().is_empty() {
        text.to_string()
    } else {
        format!("{}\n\n{text}", system.trim())
    }
}

impl Session for CodexSession {
    fn prompt(&self, text: &str) -> Result<(), EngineError> {
        self.touch();
        if self.is_streaming() {
            return Err(EngineError::Failed(
                "codex exec runs one prompt per process; wait for the turn to settle".to_string(),
            ));
        }
        let mut running = self.running.lock().expect("session lock poisoned");
        if let Some(mut gone) = running.take() {
            kill_tree(&mut gone.child);
        }
        let resume = self
            .thread_id
            .lock()
            .expect("thread id lock poisoned")
            .clone();
        let mut args = base_args(&self.model);
        if let Some(thread) = &resume {
            args.push("resume".to_string());
            args.push(thread.clone());
        }
        args.push("-".to_string());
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
                    engine: EngineKind::Codex,
                    status: EngineStatus::MissingBinary,
                    detail: format!(
                        "codex was not found at {} or on PATH",
                        self.config.bin.display()
                    ),
                }
            } else {
                EngineError::Spawn(format!("{}: {error}", self.config.bin.display()))
            }
        })?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::Spawn("Codex CLI gave no stdin".to_string()))?;
        let system = self
            .system
            .lock()
            .expect("session system lock poisoned")
            .clone();
        let prompt = session_prompt(&system, text);
        if let Err(error) = stdin
            .write_all(prompt.as_bytes())
            .and_then(|()| stdin.flush())
        {
            kill_tree(&mut child);
            return Err(EngineError::Failed(format!(
                "Codex CLI's stdin is closed: {error}"
            )));
        }
        drop(stdin);
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::Spawn("Codex CLI gave no stdout".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| EngineError::Spawn("Codex CLI gave no stderr".to_string()))?;
        let tail = Arc::new(Mutex::new(String::new()));
        drain(stderr, Arc::clone(&tail));

        self.state
            .lock()
            .expect("session state lock poisoned")
            .streaming = true;
        self.closed.store(false, Ordering::SeqCst);
        *running = Some(Running {
            child,
            stderr: Arc::clone(&tail),
        });
        drop(running);

        let outbox = self.outbox.clone();
        let closed = Arc::clone(&self.closed);
        let state = Arc::clone(&self.state);
        let marker = self.marker.clone();
        let thread_id = Arc::clone(&self.thread_id);
        thread::Builder::new()
            .name("codex-reader".to_string())
            .spawn(move || {
                read(
                    stdout, tail, outbox, closed, state, marker, thread_id,
                )
            })
            .map_err(|error| EngineError::Spawn(format!("cannot start the reader: {error}")))?;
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
                        "Codex CLI exited: {}",
                        tail.trim()
                    )))
                }
            }
        }
    }

    fn answer(&self, ask: &Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Failed(format!(
            "ask {ask} is not waiting: codex does not ask the person"
        )))
    }

    fn decline(&self, ask: &Id) -> Result<(), EngineError> {
        Err(EngineError::Failed(format!(
            "ask {ask} is not waiting: codex does not ask the person"
        )))
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(None)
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

impl Drop for CodexSession {
    fn drop(&mut self) {
        if let Ok(mut running) = self.running.lock()
            && let Some(mut gone) = running.take()
        {
            kill_tree(&mut gone.child);
        }
    }
}

pub(crate) fn grouped(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

pub(crate) fn kill_tree(child: &mut Child) {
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

pub(crate) fn drain(stderr: impl std::io::Read + Send + 'static, tail: Arc<Mutex<String>>) {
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
    thread_id: Arc<Mutex<Option<String>>>,
) {
    let mut projection = Projection::new();
    let mut saved_thread: Option<String> = None;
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
                message: "Codex CLI sent a line over the size cap".to_string(),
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
                    message: format!("Codex CLI sent a line that is not JSON: {error}"),
                });
                break;
            }
        };
        let step = projection.line(&value);
        if let Some(id) = projection.session_id()
            && saved_thread.as_deref() != Some(id)
        {
            saved_thread = Some(id.to_string());
            if let Ok(mut thread_id) = thread_id.lock() {
                *thread_id = Some(id.to_string());
            }
            if let Some(parent) = marker.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&marker, format!("{id}\n"));
        }
        let terminal = step.result.is_some();
        if terminal {
            state.lock().expect("session state lock poisoned").streaming = false;
        }
        for event in step.events {
            if outbox.send(event).is_err() {
                closed.store(true, Ordering::SeqCst);
                return;
            }
        }
        if terminal {
            break;
        }
    }
    closed.store(true, Ordering::SeqCst);
    let mut state = state.lock().expect("session state lock poisoned");
    if state.streaming {
        state.streaming = false;
        drop(state);
        let tail = stderr.lock().map(|tail| tail.clone()).unwrap_or_default();
        let message = if tail.trim().is_empty() {
            "Codex CLI exited before finishing the turn".to_string()
        } else {
            format!("Codex CLI exited: {}", tail.trim())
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
