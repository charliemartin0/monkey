//! A project and the captain that owns every thread on it.

use crate::{DomainError, Entry, Id, Thread, Timestamp};

/// One project: one or more folders on this machine, and its captain.
///
/// There is no captain without a project and no project without a captain, so
/// the only way to make a captain is to make a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    id: Id,
    name: String,
    roots: Vec<String>,
    created: Timestamp,
    captain: Captain,
}

/// The one agent that is always there, and the thread it answers on.
///
/// Its fields are private and it has no constructor of its own: a captain comes
/// into being inside [`Project::start`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captain {
    thread: Thread,
}

impl Captain {
    pub fn thread(&self) -> &Thread {
        &self.thread
    }
}

impl Project {
    /// Starts a project and its captain together, with a fresh empty thread.
    pub fn start(
        id: Id,
        name: impl Into<String>,
        roots: Vec<String>,
        created: Timestamp,
        thread: Id,
    ) -> Result<Project, DomainError> {
        let (name, roots) = check(name.into(), roots)?;
        Ok(Project {
            id,
            name,
            roots,
            created,
            captain: Captain {
                thread: Thread::start(thread),
            },
        })
    }

    /// Rebuilds a project read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        name: impl Into<String>,
        roots: Vec<String>,
        created: Timestamp,
        thread: Thread,
    ) -> Result<Project, DomainError> {
        let (name, roots) = check(name.into(), roots)?;
        Ok(Project {
            id,
            name,
            roots,
            created,
            captain: Captain { thread },
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    pub fn created(&self) -> Timestamp {
        self.created
    }

    pub fn captain(&self) -> &Captain {
        &self.captain
    }

    /// The captain's thread. A project has exactly one, and it is the captain's.
    pub fn thread(&self) -> &Thread {
        self.captain.thread()
    }

    /// Adds an entry to the captain's thread.
    pub fn record(&mut self, entry: Entry) {
        self.captain.thread.record(entry);
    }
}

fn check(name: String, roots: Vec<String>) -> Result<(String, Vec<String>), DomainError> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(DomainError::invalid("a project needs a name"));
    }
    if roots.is_empty() {
        return Err(DomainError::invalid("a project needs at least one folder"));
    }
    if roots.iter().any(|root| root.trim().is_empty()) {
        return Err(DomainError::invalid("a project's folders cannot be empty"));
    }
    Ok((name, roots))
}
