//! A bot: a persistent agent with a name, a kind and a charter.
//!
//! There is one root bot (Monkey), a bot per project, and specialists beside
//! them. The record says what a bot is; the project's `bots` list says where it
//! may act.

use crate::{DomainError, Id, Project};

/// How long a charter may be, in characters.
pub const CHARTER_LIMIT: usize = 2_000;

/// What a bot is for. The three kinds differ in reach, not in shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotKind {
    /// The one bot above every project: it holds the person's attention and
    /// routes work. Created by the store, never deleted, implicitly allowed
    /// everywhere.
    Root,
    /// A project's resident: the bot that holds that folder's continuity.
    Project,
    /// A capability a person or the root bot gave a name to.
    Specialist,
}

impl BotKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BotKind::Root => "root",
            BotKind::Project => "project",
            BotKind::Specialist => "specialist",
        }
    }

    pub fn parse(value: &str) -> Option<BotKind> {
        match value.trim() {
            "root" => Some(BotKind::Root),
            "project" => Some(BotKind::Project),
            "specialist" => Some(BotKind::Specialist),
            _ => None,
        }
    }
}

/// A persistent agent: it holds its own threads and acts where it is allowed.
#[derive(Debug, Clone, PartialEq)]
pub struct Bot {
    id: Id,
    name: String,
    kind: BotKind,
    charter: String,
}

impl Bot {
    /// Creates a bot. A charter says what it does and what it does not; the
    /// domain checks that it is written down, not what it says.
    pub fn start(
        id: Id,
        name: impl Into<String>,
        kind: BotKind,
        charter: impl Into<String>,
    ) -> Result<Bot, DomainError> {
        let name = name.into().trim().to_string();
        if name.is_empty() {
            return Err(DomainError::invalid("a bot needs a name"));
        }
        let charter = charter.into().trim().to_string();
        if charter.is_empty() {
            return Err(DomainError::invalid("a bot needs a charter"));
        }
        let length = charter.chars().count();
        if length > CHARTER_LIMIT {
            return Err(DomainError::invalid(format!(
                "a charter is at most {CHARTER_LIMIT} characters, not {length}"
            )));
        }
        Ok(Bot {
            id,
            name,
            kind,
            charter,
        })
    }

    /// Rebuilds a bot read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        name: impl Into<String>,
        kind: BotKind,
        charter: impl Into<String>,
    ) -> Result<Bot, DomainError> {
        Bot::start(id, name, kind, charter)
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> BotKind {
        self.kind
    }

    pub fn charter(&self) -> &str {
        &self.charter
    }

    pub fn is_root(&self) -> bool {
        self.kind == BotKind::Root
    }

    /// Whether this bot sees `other` in its roster. Knowledge flows one level
    /// down only: the root bot sees project bots, a project bot sees
    /// specialists, and a specialist sees no other bot.
    pub fn sees_in_roster(&self, other: &Bot) -> bool {
        if self.id == other.id {
            return false;
        }
        match self.kind {
            BotKind::Root => other.kind == BotKind::Project,
            BotKind::Project => other.kind == BotKind::Specialist,
            BotKind::Specialist => false,
        }
    }

    /// Whether this bot may act in a project: the root bot everywhere, every
    /// other bot exactly where the project's own list names it.
    pub fn may_act_in(&self, project: &Project) -> bool {
        self.is_root() || project.allows(&self.id)
    }
}
