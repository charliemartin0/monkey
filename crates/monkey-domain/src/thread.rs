//! A captain's thread: everything said on the project, oldest first.

use crate::{DomainError, Id, Timestamp};

/// Who wrote an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The person.
    Person,
    /// The project captain, including every model reply.
    Captain,
    /// A routine waking the captain. No model call is behind it.
    Routine,
    /// monkeyd itself, for events the person should see.
    System,
}

/// One line of a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    id: Id,
    at: Timestamp,
    role: Role,
    text: String,
}

impl Entry {
    pub fn new(
        id: Id,
        at: Timestamp,
        role: Role,
        text: impl Into<String>,
    ) -> Result<Entry, DomainError> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(DomainError::invalid("an entry cannot be empty"));
        }
        Ok(Entry {
            id,
            at,
            role,
            text,
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn at(&self) -> Timestamp {
        self.at
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// The captain's thread. Created with the project, never on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    id: Id,
    entries: Vec<Entry>,
}

impl Thread {
    pub(crate) fn start(id: Id) -> Thread {
        Thread {
            id,
            entries: Vec::new(),
        }
    }

    /// Rebuilds a thread read from storage. It only becomes meaningful once
    /// [`crate::Project::restore`] attaches it to the captain that owns it.
    pub fn restore(id: Id, entries: Vec<Entry>) -> Thread {
        Thread { id, entries }
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn record(&mut self, entry: Entry) {
        self.entries.push(entry);
    }
}
