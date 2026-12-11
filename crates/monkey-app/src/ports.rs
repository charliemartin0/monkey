//! The ports the use cases need, and what crossing them can fail with.
//!
//! Implementations live outside this crate: the filesystem under a state root,
//! an OpenAI-compatible endpoint over HTTP, and the system clock.

use monkey_domain::{Entry, Id, Issue, Plan, Project, Routine, Timestamp};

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

/// The rules a turn is built from, read fresh for every turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectRules {
    /// `captain.md` in kit state.
    pub captain: String,
    /// `crew.md` in kit state.
    pub crew: String,
    /// `notes.md` in kit state.
    pub notes: String,
    /// `AGENTS.md` from each project root, with the path it came from.
    pub agents: Vec<(String, String)>,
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

/// Persistence: projects with their captains, plans with their markup.
pub trait ProjectStore: Send + Sync {
    /// Resolves a folder the person pointed at into a canonical root.
    fn resolve_root(&self, folder: &str) -> Result<Root, StoreError>;
    fn projects(&self) -> Result<Vec<Project>, StoreError>;
    fn project(&self, id: &Id) -> Result<Project, StoreError>;
    fn save_project(&self, project: &Project) -> Result<(), StoreError>;
    /// Appends one entry to the captain's thread. Appending is its own operation,
    /// so a wake-up that lands while a turn is in flight is never overwritten by
    /// the turn's write.
    /// Adds an entry to one thread of one project.
    fn append_entry(&self, project: &Id, thread: &Id, entry: &Entry) -> Result<(), StoreError>;
    /// The captain's rules, the crew's rules and every `AGENTS.md`.
    fn rules(&self, project: &Project) -> Result<ProjectRules, StoreError>;
    fn plans(&self, project: &Id) -> Result<Vec<Plan>, StoreError>;
    fn plan(&self, project: &Id, plan: &Id) -> Result<Plan, StoreError>;
    fn save_plan(&self, project: &Id, plan: &Plan) -> Result<(), StoreError>;
    fn routines(&self, project: &Id) -> Result<Vec<Routine>, StoreError>;
    fn save_routine(&self, project: &Id, routine: &Routine) -> Result<(), StoreError>;
    /// Every issue on a project, oldest first.
    fn issues(&self, project: &Id) -> Result<Vec<Issue>, StoreError>;
    fn issue(&self, project: &Id, issue: &Id) -> Result<Issue, StoreError>;
    fn save_issue(&self, project: &Id, issue: &Issue) -> Result<(), StoreError>;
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

#[derive(Debug, thiserror::Error)]
pub enum UseCaseError {
    #[error(transparent)]
    Domain(#[from] monkey_domain::DomainError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Model(#[from] ModelError),
}
