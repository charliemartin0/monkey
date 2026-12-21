//! The ports the use cases need, and what crossing them can fail with.
//!
//! Implementations live outside this crate: the filesystem under a state root,
//! an OpenAI-compatible endpoint over HTTP, the agent engine over its own
//! protocol, and the system clock.

use std::sync::Arc;
use std::time::Duration;

use monkey_domain::{
    Ask, Avatar, Bot, Digest, Dispatch, DispatchAcknowledgement, DispatchResult, DispatchState,
    Entry, Id, Issue, Plan, Project, Proposal, Routine, Thread, Timestamp,
};

/// Millisecond time. Tests use a clock they control.
pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
}

/// A folder a project is created from, resolved and named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// The canonical path.
    pub path: String,
    /// The folder's own name, used for the project.
    pub name: String,
}

/// One bot this bot can see in its roster, with what it is and where it may act.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RosterEntry {
    /// The bot's id, so a parent can name it when handing work over.
    pub id: String,
    pub name: String,
    /// `root`, `project`, or `specialist`.
    pub kind: String,
    /// The bot's charter: what it does and what it does not.
    pub charter: String,
    /// Every project where the bot may act, as `name [id] (roots)`.
    pub allowed_scope: Vec<String>,
}

/// The rules a turn is built from, read fresh for every turn: the bot's own
/// record and prose, the bots it may see, and the project's rules when the
/// thread runs in one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotRules {
    /// The bot's name, so the system message says who is answering.
    pub name: String,
    /// The bot's charter: what it does and what it does not.
    pub charter: String,
    /// `rules.md` in the bot's own folder.
    pub rules: String,
    /// `crew.md` in a project's folder.
    pub crew: String,
    /// `notes.md` in the bot's own folder.
    pub notes: String,
    /// `AGENTS.md` from each project root, with the path it came from.
    pub agents: Vec<(String, String)>,
    /// `root`, `project`, or `specialist`. Empty when a caller built rules
    /// without a kind; the scene is then omitted, not guessed.
    pub kind: String,
    /// The bot's own `AGENTS.md`. Empty when the person has not written one.
    /// Injected after the kind scene, so it wins where the two disagree.
    pub agents_md: String,
    /// The bots this bot may see, read fresh on every turn. Empty for a
    /// specialist and when a bot has nothing below it.
    pub roster: Vec<RosterEntry>,
}

/// A bot's engine tunables: what its generated agent definition grants a
/// subagent. They live in the bot's own `bot.toml`, never in a second file
/// anyone edits by hand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tunables {
    /// The omp model role the agent definition asks for, if it pins one.
    pub model_role: Option<String>,
    /// The tools the agent may use. Empty means the engine's default.
    pub tools: Vec<String>,
    /// The MCP servers it sees: `none`, `*`, or a comma-separated list.
    pub mcp: Option<String>,
}

/// What a bot's catch-up says, and when it was last written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchUp {
    pub text: String,
    /// When the catch-up was last rewritten, so a turn can count what is newer.
    pub at: Option<Timestamp>,
}

/// One message the model reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptLine {
    pub speaker: Speaker,
    pub text: String,
}

/// Who is talking, as the model should see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    Person,
    Captain,
}

/// The whole request: the rules, then the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub system: String,
    pub history: Vec<PromptLine>,
}

/// The model endpoint. Its wire shape is the adapter's business.
pub trait Model: Send + Sync {
    fn reply(&self, prompt: &Prompt) -> Result<String, ModelError>;
}

/// One picture an images endpoint made: the bytes, what they are, how big, and
/// which model answered. The app checks the product's rules (a square PNG); the
/// adapter checks the wire's (a cap, a content type).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedImage {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub model: String,
}

/// The image endpoint, when one is configured. Its wire shape is the adapter's
/// business; the use cases only know a prompt and a picture.
pub trait Image: Send + Sync {
    /// One square picture for this prompt. Bounded: the adapter caps the time,
    /// the response body and the picture it parses out of it.
    fn generate(&self, prompt: &str) -> Result<GeneratedImage, ImageError>;
}

/// The bounded one-shot summarizer a digest calls, beside the conversational
/// [`Model`] port: a digest must promise its own short wall box, not the
/// 180-second conversational turn budget.
pub trait Summarizer: Send + Sync {
    fn summarize(&self, prompt: &Prompt, timeout: Duration) -> Result<String, ModelError>;
}

/// Why a digest could not be generated or parsed. Model errors keep the
/// endpoint vocabulary so the daemon can map unconfigured separately from a
/// failed call; an unparseable answer writes nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DigestError {
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error("the model's digest answer could not be accepted: {0}")]
    Unparseable(String),
}

/// What one thread asks the engine to open: the bot answering, the project it
/// works in when it has one, the thread with its session, and the rules it
/// answers by.
#[derive(Debug, Clone, Copy)]
pub struct SessionRequest<'a> {
    pub bot: &'a Bot,
    /// The project folder the session works in. The root bot's own threads have
    /// none, and the engine starts them in the state root.
    pub project: Option<&'a Project>,
    pub thread: &'a Thread,
    /// The bot's rules as the system message, and the conversation so far. The
    /// engine keeps its own history; the rules are the host's.
    pub prompt: &'a Prompt,
    /// The routed model for this session open, when routing chose one. None
    /// leaves the configured engine model in place. A session already alive
    /// for this thread keeps the model it was opened with.
    pub model: Option<&'a str>,
    /// The routed engine kind for this session open, when routing chose one.
    /// None stays on the configured engine kind. An existing thread is bound to
    /// the kind its engine session and native resume history live on.
    pub engine: Option<EngineKind>,
}

/// The agent engine behind the port. `[engine] kind` selects it; omp is the
/// default for an existing config and the other three are vendor CLIs driven as
/// subprocesses in their own headless modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EngineKind {
    Omp,
    ClaudeCode,
    Codex,
    GrokBuild,
}

impl EngineKind {
    pub const ALL: [EngineKind; 4] = [
        EngineKind::Omp,
        EngineKind::ClaudeCode,
        EngineKind::Codex,
        EngineKind::GrokBuild,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EngineKind::Omp => "omp",
            EngineKind::ClaudeCode => "claude-code",
            EngineKind::Codex => "codex",
            EngineKind::GrokBuild => "grok-build",
        }
    }

    pub fn parse(value: &str) -> Option<EngineKind> {
        match value.trim() {
            "omp" => Some(EngineKind::Omp),
            "claude-code" => Some(EngineKind::ClaudeCode),
            "codex" => Some(EngineKind::Codex),
            "grok-build" => Some(EngineKind::GrokBuild),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EngineKind::Omp => "omp",
            EngineKind::ClaudeCode => "Claude Code",
            EngineKind::Codex => "Codex CLI",
            EngineKind::GrokBuild => "Grok Build",
        }
    }

    /// The executable each CLI installs under.
    pub fn binary(self) -> &'static str {
        match self {
            EngineKind::Omp => "omp",
            EngineKind::ClaudeCode => "claude",
            EngineKind::Codex => "codex",
            EngineKind::GrokBuild => "grok",
        }
    }

    pub fn model_required(self) -> bool {
        matches!(self, EngineKind::Omp)
    }
}

impl std::fmt::Display for EngineKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl DispatchRequest<'_> {
    /// The routed model to pass to the engine, when routing chose one. `None`
    /// leaves the engine's configured default in place.
    pub fn model_override(&self) -> Option<&str> {
        self.dispatch.route().and_then(|route| route.model())
    }
}

/// What an engine can actually do, declared by its adapter. The window gates
/// controls on these; nothing promises omp's shape for another engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineCapabilities {
    pub persistent_session: bool,
    pub resume_by_id: bool,
    pub mid_turn_steering: bool,
    pub thinking_stream: bool,
    pub tool_events: bool,
    pub ask_person: bool,
    pub subagents: bool,
    pub worktree_fan_out: bool,
    pub host_tools: bool,
}

impl EngineCapabilities {
    pub fn for_kind(kind: EngineKind) -> EngineCapabilities {
        match kind {
            EngineKind::Omp => EngineCapabilities {
                persistent_session: true,
                resume_by_id: true,
                mid_turn_steering: true,
                thinking_stream: true,
                tool_events: true,
                ask_person: true,
                subagents: true,
                worktree_fan_out: true,
                host_tools: true,
            },
            // Claude Code stream-json keeps one process across turns and
            // resumes by session id; a message written mid-turn is queued to
            // Claude (not an interrupt). Headless runs deny permission prompts
            // rather than asking, and expose no subagent roster or host tools.
            EngineKind::ClaudeCode => EngineCapabilities {
                persistent_session: true,
                resume_by_id: true,
                mid_turn_steering: true,
                thinking_stream: true,
                tool_events: true,
                ask_person: false,
                subagents: false,
                worktree_fan_out: false,
                host_tools: false,
            },
            // Codex exec is one process per turn with resume by thread id;
            // reasoning and tool items arrive in exec --json, but there is no
            // steering, ask dialog or Monkey roster.
            EngineKind::Codex => EngineCapabilities {
                persistent_session: false,
                resume_by_id: true,
                mid_turn_steering: false,
                thinking_stream: true,
                tool_events: true,
                ask_person: false,
                subagents: false,
                worktree_fan_out: false,
                host_tools: false,
            },
            // Grok Build headless is one prompt per process; streaming-json has
            // thought/text/tool events. ACP is a later option, not promised here.
            EngineKind::GrokBuild => EngineCapabilities {
                persistent_session: false,
                resume_by_id: true,
                mid_turn_steering: false,
                thinking_stream: true,
                tool_events: true,
                ask_person: false,
                subagents: false,
                worktree_fan_out: false,
                host_tools: false,
            },
        }
    }
}

/// Why an engine can or cannot answer right now. The window shows this as a
/// typed state; a missing binary or a logged-out CLI never falls back to omp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineStatus {
    Ok,
    MissingBinary,
    LoggedOut,
    NotSupported,
    Incompatible,
    Timeout,
    Error,
    Unchecked,
}

impl EngineStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineStatus::Ok => "ok",
            EngineStatus::MissingBinary => "missing_binary",
            EngineStatus::LoggedOut => "logged_out",
            EngineStatus::NotSupported => "not_supported",
            EngineStatus::Incompatible => "incompatible",
            EngineStatus::Timeout => "timeout",
            EngineStatus::Error => "error",
            EngineStatus::Unchecked => "unchecked",
        }
    }
}

impl std::fmt::Display for EngineStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The agent engine. Its protocol, its processes and its history are the
/// adapter's business; this crate only drives a session.
pub trait Engine: Send + Sync {
    /// The session for one thread, woken if it was parked. Opening the same
    /// thread twice gives the same session.
    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError>;

    /// Which engine this is, when it is one of the configured kinds.
    fn kind(&self) -> Option<EngineKind> {
        None
    }

    /// What this adapter can honestly do. Conservative by default.
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities::default()
    }

    /// The host-side staging bridge for optional typed root answers, when this
    /// engine exposes host tools through it. `None` leaves turns untouched.
    fn root_answer_staging(&self) -> Option<Arc<crate::root_answer::RootAnswerStaging>> {
        None
    }
}

/// What one dispatch asks the engine to do: one `task` item run by a bot in a
/// project folder, with the rules that bot answers by.
#[derive(Debug, Clone, Copy)]
pub struct DispatchRequest<'a> {
    pub dispatch: &'a Dispatch,
    pub bot: &'a Bot,
    pub project: &'a Project,
    pub rules: &'a BotRules,
    /// A private directory for declared evidence files, when supplied by the host.
    pub evidence_dir: Option<&'a str>,
}

impl DispatchRequest<'_> {
    pub fn evidence_instruction(&self) -> String {
        match self.evidence_dir {
            Some(dir) => format!(
                "For image evidence, copy the files into the private evidence directory {dir:?} before yielding. \
                 Set each image `path` to its relative name inside that directory (for example \
                 `monkey-evidence/before.png`), not an absolute path. Files left only in the worktree \
                 cannot be captured. Do not put evidence into the branch."
            ),
            None => "No evidence staging directory is available; omit image evidence.".to_string(),
        }
    }
}

/// The engine's background work: one dispatch, run headless in an isolated
/// worktree. Kept apart from [`Engine`] because a dispatch is not a
/// conversation: it cannot ask, it has no transcript the person can steer into,
/// and it ends forever.
pub trait Dispatcher: Send + Sync {
    /// Starts the work. The record is already filed; the run reports what the
    /// engine does through [`DispatchRun::next`].
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError>;

    /// Starts with the explicitly linked issue, when the adapter supports it.
    fn start_with_issue(
        &self,
        request: &DispatchRequest<'_>,
        _issue: Option<&Issue>,
    ) -> Result<Arc<dyn DispatchRun>, EngineError> {
        self.start(request)
    }
}

/// One dispatch in flight, as the use case drives it.
pub trait DispatchRun: Send + Sync {
    /// The engine session carrying this dispatch, named as soon as it starts.
    fn session(&self) -> String;
    /// The next thing the engine did, waiting at most `wait`. `None` means
    /// nothing arrived yet.
    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError>;
    fn progress(&self) -> DispatchProgress {
        DispatchProgress::default()
    }
    /// Hands the running agent a new instruction.
    fn steer(&self, text: &str) -> Result<(), EngineError>;
    /// Stops the work at the engine. The record's own state says cancelled.
    fn cancel(&self, reason: &str) -> Result<(), EngineError>;
    /// Stops work at a dispatch deadline and returns a verified retained branch,
    /// when the engine adapter can expose one.
    fn timeout(&self, reason: &str) -> Result<Option<String>, EngineError> {
        self.cancel(reason)?;
        Ok(None)
    }
    /// Lets the process go; the work is over either way.
    fn park(&self);
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DispatchProgress {
    pub text: String,
    pub tools: Vec<DispatchTool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchTool {
    pub call: String,
    pub name: String,
}

/// Something that happened to a dispatch while it ran.
#[derive(Debug, Clone, PartialEq)]
pub enum DispatchEvent {
    Progress(EngineEvent),
    /// The engine spawned the agent, under its own name for it.
    Spawned {
        agent: String,
        session_file: Option<String>,
    },
    /// The agent yielded: the typed result, the branch holding its changes, and
    /// where the engine wrote its report.
    Settled {
        result: DispatchResult,
        branch: Option<String>,
        /// Where the engine wrote the agent's own report file.
        artifact: Option<String>,
        /// What the engine said the agent's own work cost, in dollars.
        cost: Option<f64>,
    },
    /// It did not finish, and this is what the engine said. `branch` is only a
    /// branch the adapter verified exists with retained changes.
    Failed { reason: String, branch: Option<String> },
    /// The engine stopped it because the person asked.
    Cancelled,
}

/// One conversation with the engine, as the turn use case drives it.
pub trait Session: Send + Sync {
    /// Hands the person's words over. The engine acknowledges admission, not the
    /// answer; the answer arrives through [`Session::next`].
    fn prompt(&self, text: &str) -> Result<(), EngineError>;
    /// The next event, waiting at most `wait`. `None` means nothing arrived yet.
    fn next(&self, wait: Duration) -> Result<Option<EngineEvent>, EngineError>;
    /// Answers an ask the session raised, so the turn it blocked can go on.
    fn answer(&self, ask: &Id, value: &str) -> Result<(), EngineError>;
    /// Turns an ask down.
    fn decline(&self, ask: &Id) -> Result<(), EngineError>;
    /// What the session cost so far, as the engine reports it.
    fn cost(&self) -> Result<Option<Cost>, EngineError>;
    /// What the session is doing right now.
    fn state(&self) -> Result<EngineState, EngineError>;
    /// Binds an opaque host-tool context to the prompt about to be sent, so
    /// host callbacks from this turn can be matched to it. Adapters without
    /// host tools ignore it.
    fn begin_host_turn(&self, _generation: &str) -> Result<(), EngineError> {
        Ok(())
    }
    /// Clears the opaque host-tool context this generation bound, leaving a
    /// newer generation on the same session untouched.
    fn end_host_turn(&self, _generation: &str) -> Result<(), EngineError> {
        Ok(())
    }
    /// Lets the process go; the conversation stays on disk for the next wake.
    fn park(&self);
}

/// Something that happened while the captain worked.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// The engine started working on the prompt.
    Started,
    /// A piece of the answer as it streams. `id` is the engine's name for the
    /// message this piece belongs to, if it gave one.
    TextDelta {
        id: String,
        text: String,
    },
    ThinkingDelta {
        id: String,
        text: String,
    },
    /// A finished thinking block, under the engine id its message had.
    /// `duration_ms` is how long the engine says the block took, when it
    /// reported one; an engine that only streams deltas leaves it unset.
    Thinking {
        id: String,
        text: String,
        duration_ms: Option<u64>,
    },
    /// One finished assistant message, under the same engine id its deltas came
    /// with.
    Text {
        id: String,
        text: String,
    },
    /// A tool started, and is running until [`EngineEvent::Tool`] names the same
    /// call. `summary` is what the engine said it was about to do.
    ToolStarted {
        call: String,
        name: String,
        summary: String,
    },
    /// What a running tool has printed so far, as a snapshot rather than a piece.
    ToolUpdate {
        call: String,
        output: String,
    },
    /// A tool ran: what it was asked to do, and everything it printed.
    /// `duration_ms` and `exit_code` are the engine's own figures when its
    /// stream carried them; unset means the engine did not report one.
    Tool {
        call: String,
        name: String,
        command: String,
        output: String,
        is_error: bool,
        duration_ms: Option<u64>,
        exit_code: Option<i32>,
    },
    /// The engine is blocked until the person answers.
    Ask(AskDraft),
    /// The crew roster changed.
    Subagents(Vec<Subagent>),
    /// Nothing more will happen in this stretch: the turn's answer is complete.
    Settled,
    /// Work that was in flight when the session was resumed did not survive.
    Interrupted {
        reason: String,
    },
    /// The turn failed.
    Failed {
        message: String,
    },
}

/// The shape of a question, so the answer travels back in the form the engine asked in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskKind {
    /// One of `options`.
    Select,
    /// Yes or no.
    Confirm,
    /// Free text.
    Input,
    /// Free text, longer.
    Editor,
}

/// A question the engine is waiting on, before it becomes a stored [`Ask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskDraft {
    /// The ask's identity, so the answer finds the request it belongs to.
    pub id: Id,
    pub kind: AskKind,
    pub title: String,
    pub detail: Option<String>,
    pub options: Vec<String>,
}

/// One crew member as the engine reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    pub agent: String,
    pub status: String,
    pub session_file: Option<String>,
}

/// What a session has cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cost {
    pub usd: f64,
    pub tokens: u64,
    /// How full the context window is, when the engine says.
    pub context_percent: Option<f64>,
}

/// What a session is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineState {
    pub streaming: bool,
    pub settled: bool,
    /// Background work (subagents, async bash) that can still wake the session.
    pub pending_async: bool,
    pub context_percent: Option<f64>,
    /// Messages waiting for their turn: the person typed while the captain worked.
    pub queued: usize,
}

/// One thread as the store records it, and the bot it belongs to. A live read
/// names every thread without reading a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterThread {
    pub bot: Id,
    pub thread: Id,
}

/// One thread, named cheaply: which bot owns it and which folder it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRef {
    pub thread: Id,
    pub bot: Id,
    pub project: Option<Id>,
}

/// What one thread has not been read past: the journal cursor and how many
/// entries have landed after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThreadUnread {
    /// How many trailing entries the person has seen; `None` when the thread
    /// predates seen state and its existing entries count as seen.
    pub seen: Option<usize>,
    /// Entries appended after the cursor.
    pub unread_count: usize,
}

impl ThreadUnread {
    pub fn is_unread(&self) -> bool {
        self.unread_count > 0
    }
}

/// The largest single file a message may attach: 10 MiB.
pub const MAX_ATTACHMENT_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// The largest total a single message may attach: 50 MiB.
pub const MAX_ATTACHMENT_TOTAL_BYTES: u64 = 50 * 1024 * 1024;

/// One file the person attached to a message: the path they named and an
/// optional display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRequest {
    pub path: String,
    pub name: Option<String>,
}

/// One file after the store copied it into durable thread storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttachment {
    pub name: String,
    pub size: u64,
    /// Absolute path inside durable state, never the sender's original path.
    pub path: String,
}

/// Why a message attachment was refused before anything was stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttachmentError {
    #[error("attachment {path:?} was not found")]
    Missing { path: String },
    #[error("attachment {path:?} cannot be resolved: {why}")]
    Unresolvable { path: String, why: String },
    #[error("attachment {path:?} is not a regular file")]
    NotAFile { path: String },
    #[error("attachment {path:?} cannot be read: {why}")]
    Unreadable { path: String, why: String },
    #[error(
        "attachment {path:?} is {size} bytes, over the {limit}-byte per-file attachment cap"
    )]
    FileTooLarge { path: String, size: u64, limit: u64 },
    #[error("attachment {path:?} would exceed the {limit}-byte per-message attachment cap")]
    TotalTooLarge { path: String, limit: u64 },
    #[error("attachment {path:?} could not be stored: {why}")]
    Store { path: String, why: String },
}

/// What recording a completion acknowledgement did to persisted state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcknowledgeOutcome {
    /// A new acknowledgement record was written for this exact revision.
    Recorded(DispatchAcknowledgement),
    /// This exact revision was already acknowledged; the stored record stands.
    AlreadyAcknowledged(DispatchAcknowledgement),
    /// The completion content moved to another revision; nothing was written.
    Stale { current_revision: u64 },
    /// Only settled dispatches have a completion to acknowledge; nothing was written.
    NotSettled { state: DispatchState },
}

/// Persistence: bots with their threads and catch-ups, projects with the bots
/// that may act in them, plans with their markup.
pub trait ProjectStore: Send + Sync {
    /// Resolves a folder the person pointed at into a canonical root.
    fn resolve_root(&self, folder: &str) -> Result<Root, StoreError>;

    fn projects(&self) -> Result<Vec<Project>, StoreError>;
    fn project(&self, id: &Id) -> Result<Project, StoreError>;
    fn save_project(&self, project: &Project) -> Result<(), StoreError>;

    /// Every bot, the root bot first.
    fn bots(&self) -> Result<Vec<Bot>, StoreError>;
    fn bot(&self, id: &Id) -> Result<Bot, StoreError>;
    fn save_bot(&self, bot: &Bot) -> Result<(), StoreError>;

    /// The bot's current avatar, or nothing: a bot without one is normal.
    fn avatar(&self, bot: &Id) -> Result<Option<Avatar>, StoreError>;
    /// The bytes of the avatar the record names.
    fn avatar_bytes(&self, bot: &Id, avatar: &Avatar) -> Result<Vec<u8>, StoreError>;
    /// Writes an avatar's bytes and its record, but only while the record is
    /// still the one the caller started from: `expected` is the id of the avatar
    /// it read, or `None` when the bot had none. `false` means a newer change
    /// won and nothing was written.
    fn save_avatar(
        &self,
        bot: &Id,
        expected: Option<&Id>,
        avatar: &Avatar,
        bytes: &[u8],
    ) -> Result<bool, StoreError>;
    /// Back to no avatar: the record first, then the bytes. Always wins, so a
    /// generation still in flight can never bring an avatar back.
    fn clear_avatar(&self, bot: &Id) -> Result<(), StoreError>;

    /// Every thread, named only: which bot owns it and where it runs.
    fn threads(&self) -> Result<Vec<ThreadRef>, StoreError>;
    /// One thread with its whole transcript.
    fn thread(&self, bot: &Id, thread: &Id) -> Result<Thread, StoreError>;
    /// How much of a thread the person has not seen. The default reads the
    /// whole transcript; persistent stores may count the journal directly.
    fn thread_unread(&self, bot: &Id, thread: &Id) -> Result<ThreadUnread, StoreError> {
        let found = self.thread(bot, thread)?;
        Ok(ThreadUnread {
            seen: found.seen(),
            unread_count: found.unread_count(),
        })
    }
    /// Writes a thread's own record, so a new thread exists on disk before
    /// anything is said in it.
    fn save_thread(&self, thread: &Thread) -> Result<(), StoreError>;
    /// Creates a thread only if it does not already exist.
    fn create_thread_if_missing(&self, thread: &Thread) -> Result<(), StoreError> {
        match self.thread(thread.bot(), thread.id()) {
            Ok(_) => Ok(()),
            Err(StoreError::NotFound { .. }) => self.save_thread(thread),
            Err(error) => Err(error),
        }
    }
    /// Advances a thread's seen cursor to at least `seen` entries without
    /// rewriting its transcript or other record fields. The cursor never moves
    /// backwards.
    fn save_thread_seen(&self, bot: &Id, thread: &Id, seen: usize) -> Result<(), StoreError> {
        let mut found = self.thread(bot, thread)?;
        found.advance_seen(seen);
        self.save_thread(&found)
    }
    /// Every bot and thread a project has, without any transcript. The live read
    /// polls this, so it stays cheap however long the conversation got.
    fn roster(&self, project: &Id) -> Result<Vec<RosterThread>, StoreError>;

    /// Appends one entry to a bot's thread. Appending is its own operation, so a
    /// wake-up that lands while a turn is in flight is never overwritten by the
    /// turn's write.
    fn append_entry(&self, bot: &Id, thread: &Id, entry: &Entry) -> Result<(), StoreError>;
    /// Copies one file the person attached into durable thread storage for the
    /// entry being written, and returns its display name, size and stored
    /// absolute path. A relative source resolves against `roots`, the thread
    /// project's folders. Refuses missing files and files past the caps.
    #[allow(clippy::too_many_arguments)]
    fn store_attachment(
        &self,
        bot: &Id,
        thread: &Id,
        entry: &Id,
        index: usize,
        request: &AttachmentRequest,
        roots: &[String],
        total_before: u64,
    ) -> Result<StoredAttachment, AttachmentError>;
    /// Removes every attachment copied for an entry whose message was refused
    /// before it was recorded. A missing directory is not an error.
    fn discard_attachments(&self, bot: &Id, thread: &Id, entry: &Id) -> Result<(), StoreError> {
        let _ = (bot, thread, entry);
        Ok(())
    }
    /// Appends an entry only if its id is absent, atomically in persistent stores.
    fn append_entry_once(&self, bot: &Id, thread: &Id, entry: &Entry) -> Result<bool, StoreError> {
        if self.thread(bot, thread)?.entries().iter().any(|known| known.id() == entry.id()) {
            return Ok(false);
        }
        self.append_entry(bot, thread, entry)?;
        Ok(true)
    }
    /// Stores an ask and its resolution: one file per ask, overwritten as it is answered.
    fn save_ask(&self, bot: &Id, thread: &Id, ask: &Ask) -> Result<(), StoreError>;
    fn ask(&self, bot: &Id, thread: &Id, ask: &Id) -> Result<Ask, StoreError>;
    /// Every ask a thread raised, oldest first.
    fn asks(&self, bot: &Id, thread: &Id) -> Result<Vec<Ask>, StoreError>;
    /// What the engine last reported this thread cost.
    fn save_cost(&self, bot: &Id, thread: &Id, cost: &Cost) -> Result<(), StoreError>;
    fn cost(&self, bot: &Id, thread: &Id) -> Result<Option<Cost>, StoreError>;

    /// The bot's own rules and prose, and the project's when the thread runs in
    /// one, read fresh for the turn.
    fn rules(&self, bot: &Bot, project: Option<&Project>) -> Result<BotRules, StoreError>;
    /// Writes the bot's own `AGENTS.md`. This is the person's explicit set, so
    /// it may replace text that is already there. Creating a bot does not.
    fn save_agents(&self, bot: &Id, text: &str) -> Result<(), StoreError>;
    /// The engine tunables the bot's agent definition is projected from.
    fn tunables(&self, bot: &Id) -> Result<Tunables, StoreError>;
    /// The bot's catch-up as last written, if it has one.
    fn catch_up(&self, bot: &Id) -> Result<Option<CatchUp>, StoreError>;
    /// Rewrites a bot's catch-up from durable facts.
    fn save_catch_up(&self, bot: &Id, text: &str) -> Result<(), StoreError>;
    /// The bot's current digest record, or nothing when none has been generated.
    fn digest(&self, bot: &Id) -> Result<Option<Digest>, StoreError> {
        let _ = bot;
        Err(StoreError::Failed(
            "this store does not persist digests".to_string(),
        ))
    }
    /// Replaces the bot's current digest record: one current record per bot.
    fn save_digest(&self, digest: &Digest) -> Result<(), StoreError> {
        let _ = digest;
        Err(StoreError::Failed(
            "this store does not persist digests".to_string(),
        ))
    }

    fn plans(&self, project: &Id) -> Result<Vec<Plan>, StoreError>;
    fn plan(&self, project: &Id, plan: &Id) -> Result<Plan, StoreError>;
    fn save_plan(&self, project: &Id, plan: &Plan) -> Result<(), StoreError>;
    fn routines(&self, project: &Id) -> Result<Vec<Routine>, StoreError>;
    fn save_routine(&self, project: &Id, routine: &Routine) -> Result<(), StoreError>;
    /// Every issue on a project, oldest first.
    fn issues(&self, project: &Id) -> Result<Vec<Issue>, StoreError>;
    fn issue(&self, project: &Id, issue: &Id) -> Result<Issue, StoreError>;
    fn save_issue(&self, project: &Id, issue: &Issue) -> Result<(), StoreError>;
    fn save_issue_if_unchanged(
        &self,
        project: &Id,
        expected: &Issue,
        issue: &Issue,
    ) -> Result<bool, StoreError> {
        if self.issue(project, expected.id())? != *expected {
            return Ok(false);
        }
        self.save_issue(project, issue)?;
        Ok(true)
    }

    /// Background work, newest first.
    fn dispatches(&self) -> Result<Vec<Dispatch>, StoreError>;
    /// One dispatch by id, wherever it lives in the root.
    fn dispatch(&self, id: &Id) -> Result<Dispatch, StoreError>;
    /// Writes a dispatch's whole record: filed, begun, settled, or ended early.
    /// Returns the stored record carrying its current content revision.
    fn save_dispatch(&self, dispatch: &Dispatch) -> Result<Dispatch, StoreError>;
    /// Writes a dispatch's progress only if the stored record is still live, and
    /// returns what the store holds. The drive and a cancel race here — a late
    /// frame must not resurrect a record the person already ended — so every
    /// write the driver makes goes through this one place.
    fn save_live_dispatch(&self, dispatch: &Dispatch) -> Result<Dispatch, StoreError>;
    /// Every completion acknowledgement this bot holds, sorted by dispatch id.
    fn dispatch_acknowledgements(
        &self,
        bot: &Id,
    ) -> Result<Vec<DispatchAcknowledgement>, StoreError>;
    /// Records an acknowledgement of one exact completion revision for a dispatch
    /// this bot owns. Checked and written under the store's write lock against the
    /// current dispatch record: a stale revision, a non-settled dispatch or a
    /// dispatch owned by another bot never hides completion content or overwrites
    /// a newer acknowledgement.
    fn acknowledge_dispatch(
        &self,
        acknowledgement: &DispatchAcknowledgement,
    ) -> Result<AcknowledgeOutcome, StoreError>;
    /// The bot's proposals, oldest first.
    fn proposals(&self, bot: &Id) -> Result<Vec<Proposal>, StoreError>;
    fn save_proposal(&self, bot: &Id, proposal: &Proposal) -> Result<(), StoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("{kind} {id} not found")]
    NotFound { kind: &'static str, id: String },
    #[error("project {id} already covers {root}")]
    AlreadyExists { id: String, root: String },
    #[error("{what} on disk is not valid: {why}")]
    Invalid { what: &'static str, why: String },
    #[error("{0}")]
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("{0}")]
    Unconfigured(String),
    #[error("could not reach the model: {0}")]
    Unreachable(String),
    #[error("the model endpoint answered {status}: {message}")]
    Refused { status: u16, message: String },
    #[error("the model answered without a reply")]
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("{0}")]
    Unconfigured(String),
    #[error("{engine} is unavailable ({status}): {detail}")]
    Unavailable {
        engine: EngineKind,
        status: EngineStatus,
        detail: String,
    },
    #[error("could not start the engine: {0}")]
    Spawn(String),
    #[error("the engine broke its protocol: {0}")]
    Protocol(String),
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("the engine went away")]
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    #[error("{0}")]
    Unconfigured(String),
    #[error("could not reach the image endpoint: {0}")]
    Unreachable(String),
    #[error("the image endpoint answered {status}: {message}")]
    Refused { status: u16, message: String },
    #[error("the image endpoint's answer was over {limit} bytes")]
    TooLarge { limit: usize },
    #[error("the image endpoint did not return a square PNG: {0}")]
    Unreadable(String),
    #[error("the image endpoint answered without a picture")]
    Empty,
}

/// One failing check on a linked pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullCheck {
    pub id: String,
    pub name: String,
    pub detail: String,
}

/// One comment on a linked pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullComment {
    pub id: String,
    pub author: String,
    pub body: String,
}

/// What a poll read off one pull request. Closed ones are still a read; the
/// watcher skips them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullSnapshot {
    pub open: bool,
    pub failing: Vec<PullCheck>,
    pub comments: Vec<PullComment>,
}

/// What reading a linked pull request came back as. Unreadable is a result,
/// not a crash: the watcher records it and asks once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullView {
    Read(PullSnapshot),
    Unreadable { repo: String, reason: String },
}

/// Reads one linked pull request. The implementation uses the machine's own
/// `gh` auth and never puts a token in the result.
pub trait PullReader: Send + Sync {
    fn read(&self, url: &str) -> Result<PullView, PullError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PullError {
    #[error("{0}")]
    Failed(String),
}

/// A draft pull request the landing port opened. The url is what `gh` printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedPull {
    pub url: String,
    pub number: u64,
}

/// One path a dispatch's branch changed, as git reports it against the base
/// the branch diverged from. `from` is the old name of a rename or copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedPath {
    pub status: String,
    pub path: String,
    pub from: Option<String>,
}

/// A branch's unified diff, cut at [`DIFF_LIMIT`] bytes when it is longer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRead {
    pub text: String,
    pub truncated: bool,
}

/// The most of a diff any reader is handed.
pub const DIFF_LIMIT: usize = 512 * 1024;

/// Copying a dispatch's branch into the project folder, or opening a draft
/// from it. The use case decides whether that is allowed; this only does the
/// git work, and it never marks a pull request ready or merges one.
pub trait Landing: Send + Sync {
    /// Copies `branch`'s changes into the project folder. Refuses when one of
    /// those paths already has uncommitted changes, and names the paths.
    fn apply(&self, roots: &[String], branch: &str) -> Result<(), LandingError>;
    /// Pushes `branch` with the machine's existing credentials. A refusal
    /// changes nothing: no config, no credential helper, no pull request.
    fn push(&self, roots: &[String], branch: &str) -> Result<(), LandingError>;
    /// Opens a draft pull request from a branch that is already on the remote,
    /// or returns the one already open for that head. Never marks it ready.
    fn open_draft(
        &self,
        roots: &[String],
        branch: &str,
        title: &str,
        body: &str,
    ) -> Result<OpenedPull, LandingError>;
    fn find_draft(&self, roots: &[String], branch: &str) -> Result<Option<OpenedPull>, LandingError>;
    /// The paths `branch` changed since it diverged from the project's HEAD.
    /// Reads only: nothing is copied, pushed or committed.
    fn changes(&self, roots: &[String], branch: &str) -> Result<Vec<ChangedPath>, LandingError>;
    /// The unified diff of those changes, capped at [`DIFF_LIMIT`] bytes.
    fn diff(&self, roots: &[String], branch: &str) -> Result<DiffRead, LandingError>;
    /// Where `branch` diverged from the project's HEAD. Reads only.
    fn base(&self, roots: &[String], branch: &str) -> Result<String, LandingError>;
}

/// Why a landing did not happen. The dispatch record is unchanged.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LandingError {
    #[error("dispatch {id} was already applied")]
    AlreadyApplied { id: String },
    #[error("the project has uncommitted changes on paths this dispatch also changes: {paths}")]
    Dirty { paths: String },
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    GitHub(#[from] GitHubError),
}

/// One pull request's overview, read through the machine's own GitHub login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullOverview {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub url: String,
    pub base: String,
    pub head: String,
    pub mergeable: Option<String>,
    pub review_decision: Option<String>,
    pub approvals: usize,
    pub additions: u64,
    pub deletions: u64,
    pub body: String,
}

/// One row of a repository's pull request list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullListItem {
    pub repo: String,
    pub number: u64,
    pub title: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub draft: bool,
    pub url: String,
    pub author: String,
    pub base: String,
    pub head: String,
    pub additions: u64,
    pub deletions: u64,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// `passing`, `failing`, `pending` or `none`, from the same rollup the
    /// checks route computes.
    pub verdict: String,
    pub total_checks: usize,
}

/// Most open pull requests listed per repository.
pub const PULL_LIST_OPEN_LIMIT: usize = 100;
/// Most recently updated closed or merged pull requests listed per repository.
pub const PULL_LIST_CLOSED_LIMIT: usize = 25;

/// One check on a pull request: a check run or a commit status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub url: Option<String>,
}

/// A pull request's check rollup: one verdict and the checks that fail or wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullChecks {
    pub repo: String,
    pub number: u64,
    /// `passing`, `failing`, `pending` or `none`.
    pub verdict: String,
    pub total: usize,
    pub failing: Vec<CheckItem>,
    pub pending: Vec<CheckItem>,
}

/// One comment on a pull request: an issue comment or an inline review comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullCommentItem {
    pub id: String,
    /// `issue` or `review`.
    pub kind: String,
    pub author: String,
    pub body: String,
    pub created_at: Option<String>,
    pub path: Option<String>,
    pub line: Option<u64>,
    /// Review threads carry their resolved state; issue comments do not.
    pub resolved: Option<bool>,
}

/// A pull request's comments, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullComments {
    pub repo: String,
    pub number: u64,
    pub comments: Vec<PullCommentItem>,
}

/// The GitHub surface the PR tools use. The implementation uses the machine's
/// own `gh` login, puts no token in a result, and never merges a pull request,
/// marks one ready or approves one.
pub trait GitHub: Send + Sync {
    fn pull(&self, repo: &str, number: u64) -> Result<PullOverview, GitHubError>;
    fn checks(&self, repo: &str, number: u64) -> Result<PullChecks, GitHubError>;
    fn comments(&self, repo: &str, number: u64) -> Result<PullComments, GitHubError>;
    /// Lists a repository's open pull requests, plus recently closed or merged
    /// ones when `include_closed`, bounded by [`PULL_LIST_OPEN_LIMIT`] and
    /// [`PULL_LIST_CLOSED_LIMIT`]. Never merges, marks ready or approves.
    fn list_pulls(
        &self,
        _repo: &str,
        _include_closed: bool,
    ) -> Result<Vec<PullListItem>, GitHubError> {
        Err(GitHubError::Refused(
            "this GitHub adapter cannot list pull requests".to_string(),
        ))
    }
    /// Opens a draft pull request from a branch already on the remote. Always a
    /// draft; it never marks one ready.
    fn open_draft(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        base: &str,
        head: &str,
    ) -> Result<PullOverview, GitHubError>;
    /// Posts a comment and returns its URL.
    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<String, GitHubError>;
    /// Edits a pull request's title and/or body. Nothing else changes.
    fn edit(
        &self,
        repo: &str,
        number: u64,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<PullOverview, GitHubError>;
}

/// Why a GitHub call did not answer. Typed so the person is told what to fix:
/// install `gh`, log in, or fix the request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitHubError {
    #[error("gh is not available on this machine; install the GitHub CLI")]
    GhMissing,
    #[error("gh is not logged in; run `gh auth login` on this machine")]
    NotLoggedIn,
    #[error("GitHub has no such pull request")]
    NotFound,
    #[error("{0}")]
    Refused(String),
}

#[derive(Debug, thiserror::Error)]
pub enum UseCaseError {
    #[error(transparent)]
    Domain(#[from] monkey_domain::DomainError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error(transparent)]
    Image(#[from] ImageError),
    #[error(transparent)]
    Digest(#[from] DigestError),
    #[error(transparent)]
    Landing(#[from] LandingError),
    #[error(transparent)]
    GitHub(#[from] GitHubError),
    #[error(transparent)]
    Attachment(#[from] AttachmentError),
}
