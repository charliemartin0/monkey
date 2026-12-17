//! Monkey's use cases and the ports they need. Domain rules live in
//! `monkey-domain`; this crate only decides what happens, in what order.

pub mod avatar;
pub mod live;
pub mod ports;
pub mod prompt;
pub mod prs;
pub mod pulls;
pub mod release;
pub mod tail;
pub mod use_cases;

pub use avatar::{AVATAR_BRIEF, AvatarGeneration, avatar_prompt, generate_avatar};
pub use live::{Activity, Live, LiveTool, LiveTurn, LiveView};
pub use ports::{
    AskDraft, AskKind, BotRules, CatchUp, ChangedPath, CheckItem, Clock, Cost, DIFF_LIMIT, DiffRead,
    DispatchEvent, DispatchProgress, DispatchRequest, DispatchRun, DispatchTool, Dispatcher,
    Engine, EngineCapabilities, EngineError, EngineEvent, EngineKind, EngineState, EngineStatus,
    GitHub, GitHubError, GeneratedImage, Image, ImageError, Landing, LandingError, Model, ModelError,
    OpenedPull, ProjectStore, Prompt, PromptLine, PullCheck, PullChecks, PullComment,
    PullCommentItem, PullComments, PullError, PullOverview, PullReader, PullSnapshot, PullView, Root,
    RosterEntry, RosterThread, Session, SessionRequest, Speaker, StoreError, Subagent, ThreadRef,
    Tunables, UseCaseError,
};
