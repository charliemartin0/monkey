//! Monkey's use cases and the ports they need. Domain rules live in
//! `monkey-domain`; this crate only decides what happens, in what order.

pub mod avatar;
pub mod briefing;
pub mod changes;
pub mod data;
pub mod digest;
pub mod jev;
pub mod live;
pub mod ports;
pub mod prompt;
pub mod prs;
pub mod pulls;
pub mod release;
pub mod root_answer;
pub mod route;
pub mod status;
pub mod tail;
pub mod use_cases;

pub use avatar::{AVATAR_BRIEF, AvatarGeneration, avatar_prompt, generate_avatar};
pub use changes::{
    INBOX_WAIT_DEFAULT_TIMEOUT_MS, INBOX_WAIT_MAX_TIMEOUT_MS, INBOX_WAIT_MAX_WAITERS, InboxWait,
    InboxWaitError, InboxWaitReason, StoreChanges,
};
pub use live::{Activity, Live, LiveThinking, LiveTool, LiveTurn, LiveView};
pub use monkey_domain::{JevRecord, RouteBackend, RouteRecord};
pub use data::{
    ABILITIES_JSON, AbilityRow, AbilityTable, EffectivePrice, PriceAlias, PriceOrigin,
    PriceOverride, PriceRates, PriceRow, PriceTable, SYNTHETIC_PRICES_JSON, SnapshotMeta,
    Snapshots, parse_snapshots, snapshot_versions, snapshots,
};
pub use jev::{
    DEFAULT_JEV_BASE_URL, DEFAULT_JEV_MAX_INSTRUCTION_CHARS, DEFAULT_JEV_MIN_FITS_NOUL,
    DEFAULT_JEV_MIN_MARGIN, DEFAULT_JEV_MIN_PROBABILITY, DEFAULT_JEV_MODEL,
    DEFAULT_JEV_TIMEOUT_MS, JEV_MAX_CANDIDATES, JevAnswer, JevError, JevEvaluation, JevPolicy,
    JevQuestion, JevStatus, JevTrace, JevUsage, QuestionPlan, SystemOne, SystemOneRequest,
    SystemOneResponse, build_jev_request, evaluate_with_jev, ranked_shortlist,
};
pub use route::{
    Budget, BudgetError, CandidateAssessment, DEFAULT_DISPATCH_ABILITY_FLOOR, DEFAULT_RESERVE_PCT,
    DEFAULT_SPEND_DOWN_HOURS, DEFAULT_TURN_ABILITY_FLOOR, EngineAssessment, EngineCandidate,
    ModelCandidate, QuotaProvider, RouteDecision, RouteMode, RoutePolicy, RouteRequest, Router,
    RulesEvaluation, RulesRouter, WorkClass, WorkNeeds, assess_candidates, assess_engines,
    assess_priced_candidates, build_engines, effective_ability_floor, evaluate_rules,
    expected_cost_usd, route_by_rules,
};
pub use ports::{
    AcknowledgeOutcome, AskDraft, AskKind, AttachmentError, AttachmentRequest, BotRules, CatchUp, ChangedPath,
    CheckItem, Clock, Cost, DIFF_LIMIT, DiffRead, DigestError, MAX_ATTACHMENT_FILE_BYTES,
    MAX_ATTACHMENT_TOTAL_BYTES, PULL_LIST_CLOSED_LIMIT, PULL_LIST_OPEN_LIMIT, StoredAttachment,
    DispatchEvent, DispatchProgress, DispatchRequest, DispatchRun, DispatchTool, Dispatcher,
    Engine, EngineCapabilities, EngineError, EngineEvent, EngineKind, EngineState, EngineStatus,
    GitHub, GitHubError, GeneratedImage, Image, ImageError, Landing, LandingError, Model, ModelError,
    OpenedPull, ProjectStore, Prompt, PromptLine, PullCheck, PullChecks, PullComment,
    PullCommentItem, PullComments, PullError, PullListItem, PullOverview, PullReader, PullSnapshot,
    PullView, Root,
    RosterEntry, RosterThread, Session, SessionRequest, Speaker, StoreError, Subagent, Summarizer,
    ThreadRef, ThreadUnread, Tunables, UseCaseError,
};
