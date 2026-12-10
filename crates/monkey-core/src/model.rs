//! The records Monkey stores: a project and its captain, transcript entries,
//! plans and review annotations.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A project is one or more folders on this machine, plus the captain that owns
/// every thread on it. There is no captain without a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// Canonical paths. `AGENTS.md` in any of them reaches every turn.
    pub roots: Vec<String>,
    pub created: DateTime<Utc>,
    /// The captain's thread. A project is created with it and cannot exist without it.
    pub thread: String,
    /// Overrides the model id in the state config for this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Who wrote a transcript entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The person.
    User,
    /// The project captain, including every model reply.
    Captain,
    /// A routine waking the captain: an entry with no model call behind it.
    Routine,
    /// monkeyd itself, for events the person should see.
    System,
}

/// One line of a thread's transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub at: DateTime<Utc>,
    pub role: Role,
    pub text: String,
}

impl Entry {
    /// A new entry stamped now.
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Entry {
            id: crate::id::new_id(),
            at: Utc::now(),
            role,
            text: text.into(),
        }
    }
}

/// A plan document. Its versions are `v1.md`, `v2.md`, ... beside `plan.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub title: String,
    pub created: DateTime<Utc>,
}

/// One saved revision of a plan, numbered from 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanVersion {
    pub plan: String,
    pub version: u32,
    pub markdown: String,
    pub saved: DateTime<Utc>,
}

/// What a person did to a piece of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationKind {
    /// Keep the anchor, with a note.
    Comment,
    /// Remove the anchored text.
    Delete,
    /// Put `replacement` where the anchor was.
    Replace,
}

/// A review annotation: an anchor into a plan version, what to do there, and why.
///
/// The window does not edit these yet; the record and its storage do exist, and
/// the captain reads them as revision input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    pub plan: String,
    /// The plan version this markup is against.
    pub version: u32,
    /// The quoted text or line reference the person selected.
    pub anchor: String,
    pub kind: AnnotationKind,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub created: DateTime<Utc>,
}

impl Annotation {
    /// Checks the record is coherent: a replace needs its replacement text.
    pub fn validate(&self) -> Result<(), String> {
        if self.anchor.trim().is_empty() {
            return Err("an annotation needs an anchor".into());
        }
        if self.kind == AnnotationKind::Replace && self.replacement.as_deref().unwrap_or("").is_empty()
        {
            return Err("a replace annotation needs replacement text".into());
        }
        Ok(())
    }
}
