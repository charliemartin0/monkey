//! A project and the captains that answer on it.

use crate::{DomainError, Entry, Id, SessionId, Thread, Timestamp};

/// One project: one or more folders on this machine, and its captains.
///
/// There is no captain without a project and no project without at least one
/// captain, so the only way to make a captain is to make a project.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    id: Id,
    name: String,
    roots: Vec<String>,
    created: Timestamp,
    captains: Vec<Captain>,
}

/// A persistent agent: it answers on its own threads, and it is the only thing
/// a person talks to. A captain comes into being with its project, and the
/// first one is created inside [`Project::start`].
#[derive(Debug, Clone, PartialEq)]
pub struct Captain {
    id: Id,
    name: String,
    threads: Vec<Thread>,
}

impl Captain {
    pub(crate) fn start(
        id: Id,
        name: impl Into<String>,
        thread: Id,
        session: SessionId,
    ) -> Result<Captain, DomainError> {
        let name = check_name(name.into())?;
        Ok(Captain {
            id,
            name,
            threads: vec![Thread::start(thread, session)],
        })
    }

    /// Rebuilds a captain read from storage, checking the same invariants.
    pub fn restore(id: Id, name: impl Into<String>, threads: Vec<Thread>) -> Result<Captain, DomainError> {
        let name = check_name(name.into())?;
        if threads.is_empty() {
            return Err(DomainError::invalid("a captain needs at least one thread"));
        }
        Ok(Captain { id, name, threads })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    pub fn thread(&self, id: &Id) -> Option<&Thread> {
        self.threads.iter().find(|thread| thread.id() == id)
    }

    /// The thread a captain is looked at first: the oldest one it owns.
    pub fn first_thread(&self) -> &Thread {
        &self.threads[0]
    }

    pub(crate) fn start_thread(&mut self, id: Id, session: SessionId) -> &Thread {
        self.threads.push(Thread::start(id, session));
        self.threads.last().expect("a thread was just pushed")
    }
}

impl Project {
    /// Starts a project and its first captain together, with a fresh empty thread.
    pub fn start(
        id: Id,
        name: impl Into<String>,
        roots: Vec<String>,
        created: Timestamp,
        captain: Id,
        thread: Id,
        session: SessionId,
    ) -> Result<Project, DomainError> {
        let (name, roots) = check(name.into(), roots)?;
        Ok(Project {
            id,
            name: name.clone(),
            roots,
            created,
            captains: vec![Captain::start(captain, name, thread, session)?],
        })
    }

    /// Rebuilds a project read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        name: impl Into<String>,
        roots: Vec<String>,
        created: Timestamp,
        captains: Vec<Captain>,
    ) -> Result<Project, DomainError> {
        let (name, roots) = check(name.into(), roots)?;
        if captains.is_empty() {
            return Err(DomainError::invalid("a project needs at least one captain"));
        }
        Ok(Project {
            id,
            name,
            roots,
            created,
            captains,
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

    pub fn captains(&self) -> &[Captain] {
        &self.captains
    }

    pub fn captain(&self, id: &Id) -> Option<&Captain> {
        self.captains.iter().find(|captain| captain.id() == id)
    }

    /// The captain a project is looked at first, and its oldest thread.
    pub fn first_captain(&self) -> &Captain {
        &self.captains[0]
    }

    pub fn first_thread(&self) -> &Thread {
        self.first_captain().first_thread()
    }

    /// Any thread on the project, whichever captain owns it.
    pub fn thread(&self, id: &Id) -> Option<&Thread> {
        self.captains
            .iter()
            .find_map(|captain| captain.thread(id))
    }

    /// Adds a captain to the project, with its own first thread.
    pub fn start_captain(
        &mut self,
        id: Id,
        name: impl Into<String>,
        thread: Id,
        session: SessionId,
    ) -> Result<&Captain, DomainError> {
        if self.captain(&id).is_some() {
            return Err(DomainError::invalid(format!("captain {id} already exists")));
        }
        self.captains.push(Captain::start(id, name, thread, session)?);
        Ok(self.captains.last().expect("a captain was just pushed"))
    }

    /// Adds a thread to a captain that is already here.
    pub fn start_thread(
        &mut self,
        captain: &Id,
        thread: Id,
        session: SessionId,
    ) -> Result<&Thread, DomainError> {
        if self.thread(&thread).is_some() {
            return Err(DomainError::invalid(format!("thread {thread} already exists")));
        }
        let captain = self
            .captains
            .iter_mut()
            .find(|known| known.id() == captain)
            .ok_or_else(|| DomainError::invalid(format!("no captain {captain}")))?;
        Ok(captain.start_thread(thread, session))
    }

    /// Adds an entry to the project's first thread.
    pub fn record(&mut self, entry: Entry) {
        self.record_on(self.first_thread().id().clone(), entry)
            .expect("the first thread exists");
    }

    /// Adds an entry to one of the project's threads.
    pub fn record_on(&mut self, thread: Id, entry: Entry) -> Result<(), DomainError> {
        for captain in &mut self.captains {
            if let Some(found) = captain.threads.iter_mut().find(|known| known.id() == &thread) {
                found.record(entry);
                return Ok(());
            }
        }
        Err(DomainError::invalid(format!("no thread {thread}")))
    }
}

fn check(name: String, roots: Vec<String>) -> Result<(String, Vec<String>), DomainError> {
    let name = check_name(name)?;
    if roots.is_empty() {
        return Err(DomainError::invalid("a project needs at least one folder"));
    }
    if roots.iter().any(|root| root.trim().is_empty()) {
        return Err(DomainError::invalid("a project's folders cannot be empty"));
    }
    Ok((name, roots))
}

fn check_name(name: String) -> Result<String, DomainError> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(DomainError::invalid("a name cannot be empty"));
    }
    Ok(name)
}
