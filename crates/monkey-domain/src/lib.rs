//! Monkey's model and its invariants: projects, captains, threads, plans,
//! annotations, gates, routines and issues.
//!
//! Nothing outside the standard library and `thiserror` lives here: no serde, no
//! files, no clock, no HTTP. Persistence maps into these types; it does not
//! define them.

mod error;
mod id;
mod issue;
mod plan;
mod project;
mod routine;
mod ask;
mod session;
mod thread;
mod time;

pub use error::DomainError;
pub use ask::{Ask, AskResolution};
pub use id::Id;
pub use issue::{Issue, IssueStatus};
pub use plan::{Annotation, AnnotationKind, Gate, Plan, PlanVersion};
pub use project::{Captain, Project};
pub use routine::Routine;
pub use session::SessionId;
pub use thread::{Entry, Part, Point, Role, Series, Thread};
pub use time::Timestamp;
