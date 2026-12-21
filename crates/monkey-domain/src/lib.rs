//! Monkey's model and its invariants: bots, projects, threads, plans,
//! annotations, gates, routines, issues, dispatches and proposals.
//!
//! Nothing outside the standard library and `thiserror` lives here: no serde, no
//! files, no clock, no HTTP. Persistence maps into these types; it does not
//! define them.

mod ask;
mod avatar;
mod bot;
mod digest;
mod dispatch;
mod error;
mod id;
mod issue;
mod plan;
mod project;
mod proposal;
mod release;
mod route;
mod root_answer;
mod routine;
mod session;
mod thread;
mod time;

pub use ask::{Ask, AskResolution};
pub use avatar::{AVATAR_FILE, Avatar, AvatarSource};
pub use bot::{Bot, BotKind, CHARTER_LIMIT};
pub use digest::{
    DIGEST_LINE_LIMIT, DIGEST_LINE_TEXT_LIMIT, DIGEST_REFS_LIMIT, DIGEST_SUGGESTION_DETAIL_LIMIT,
    DIGEST_SUGGESTION_LIMIT, DIGEST_SUGGESTION_TITLE_LIMIT, DIGEST_VERSION, Digest, DigestCoverage,
    DigestDropped, DigestGitHubCoverage, DigestKind, DigestLine, DigestScope, DigestSuggestion,
    DigestTarget, SuggestionKind,
};
pub use dispatch::{
    Dispatch, DispatchAcknowledgement, DispatchEngine, DispatchEvidence, DispatchPull,
    DispatchResult, DispatchState, EvidenceContent, EvidenceKind,
};
pub use error::DomainError;
pub use id::Id;
pub use issue::{
    Issue, IssueComment, IssuePriority, IssueStatus, PollNotice, PullUrl, pull_url,
};
pub use plan::{Annotation, AnnotationKind, Gate, Plan, PlanVersion};
pub use project::Project;
pub use proposal::{EVIDENCE_FLOOR, Evidence, EvidenceSource, Proposal, ProposalState};
pub use release::ReleaseVersion;
pub use route::{JevRecord, RouteBackend, RouteRecord};
pub use root_answer::{
    ROOT_ANSWER_ACTION_LIMIT, ROOT_ANSWER_CANDIDATE_MAX_BYTES, ROOT_ANSWER_COVERAGE_ITEM_LIMIT,
    ROOT_ANSWER_COVERAGE_LIMIT, ROOT_ANSWER_ITEM_LIMIT, ROOT_ANSWER_ITEM_TEXT_LIMIT,
    ROOT_ANSWER_LABEL_LIMIT, ROOT_ANSWER_REFS_LIMIT, ROOT_ANSWER_SECTION_LIMIT,
    ROOT_ANSWER_SOURCE_LIMIT, ROOT_ANSWER_SUMMARY_LIMIT, ROOT_ANSWER_TITLE_LIMIT,
    ROOT_ANSWER_VERSION, RootAnswer, RootAnswerAction, RootAnswerActionKind, RootAnswerItem,
    RootAnswerSection, RootAnswerSectionKind, RootAnswerSource, RootAnswerSourceKind,
    RootAnswerStatus, RootAnswerTarget,
};
pub use routine::Routine;
pub use session::SessionId;
pub use thread::{Entry, Part, Point, Role, Series, Thread, ToolStatus};
pub use time::Timestamp;
