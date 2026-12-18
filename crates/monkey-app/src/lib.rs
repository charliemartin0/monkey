//! Monkey's use cases and the ports they need. Domain rules live in
//! `monkey-domain`; this crate only decides what happens, in what order.

pub mod avatar;
pub mod data;
pub mod live;
pub mod ports;
pub mod prompt;
pub mod prs;
pub mod pulls;
pub mod release;
pub mod route;
pub mod tail;
pub mod use_cases;

pub use avatar::{AVATAR_BRIEF, AvatarGeneration, avatar_prompt, generate_avatar};
pub use live::{Activity, Live, LiveTool, LiveTurn, LiveView};
pub use monkey_domain::{RouteBackend, RouteRecord};
pub use data::{
    ABILITIES_JSON, AbilityRow, AbilityTable, EffectivePrice, PriceAlias, PriceOrigin,
    PriceOverride, PriceRates, PriceRow, PriceTable, SYNTHETIC_PRICES_JSON, SnapshotMeta,
    Snapshots, parse_snapshots, snapshot_versions, snapshots,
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
    AskDraft, AskKind, BotRules, CatchUp, ChangedPath, CheckItem, Clock, Cost, DIFF_LIMIT, DiffRead,
    DispatchEvent, DispatchProgress, DispatchRequest, DispatchRun, DispatchTool, Dispatcher,
    Engine, EngineCapabilities, EngineError, EngineEvent, EngineKind, EngineState, EngineStatus,
    GitHub, GitHubError, GeneratedImage, Image, ImageError, Landing, LandingError, Model, ModelError,
    OpenedPull, ProjectStore, Prompt, PromptLine, PullCheck, PullChecks, PullComment,
    PullCommentItem, PullComments, PullError, PullOverview, PullReader, PullSnapshot, PullView, Root,
    RosterEntry, RosterThread, Session, SessionRequest, Speaker, StoreError, Subagent, ThreadRef,
    Tunables, UseCaseError,
};
