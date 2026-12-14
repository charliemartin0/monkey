//! A project: one or more folders on this machine, and the bots that may act in
//! them.
//!
//! A project is folder context, not an owner: threads belong to bots, and the
//! ordered `bots` list with its default first is the single truth of who may act
//! here.

use crate::{DomainError, Id, Timestamp};

/// One project: its folders and the bots allowed in them, default first.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    id: Id,
    name: String,
    roots: Vec<String>,
    created: Timestamp,
    bots: Vec<Id>,
}

impl Project {
    /// Starts a project with the bots that may act in it. The first one is its
    /// default.
    pub fn start(
        id: Id,
        name: impl Into<String>,
        roots: Vec<String>,
        created: Timestamp,
        bots: Vec<Id>,
    ) -> Result<Project, DomainError> {
        let (name, roots) = check(name.into(), roots)?;
        check_bots(&bots)?;
        Ok(Project {
            id,
            name,
            roots,
            created,
            bots,
        })
    }

    /// Rebuilds a project read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        name: impl Into<String>,
        roots: Vec<String>,
        created: Timestamp,
        bots: Vec<Id>,
    ) -> Result<Project, DomainError> {
        Project::start(id, name, roots, created, bots)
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

    /// Every bot allowed in the project, the default first.
    pub fn bots(&self) -> &[Id] {
        &self.bots
    }

    /// The bot a person meets when they open the project.
    pub fn default_bot(&self) -> &Id {
        &self.bots[0]
    }

    /// Whether a bot is listed here. The root bot is exempt: it acts everywhere
    /// without being written into every list.
    pub fn allows(&self, bot: &Id) -> bool {
        self.bots.iter().any(|known| known == bot)
    }

    /// Lets one more bot act in the project, after the bots already here.
    pub fn add_bot(&mut self, bot: Id) -> Result<&Id, DomainError> {
        if self.allows(&bot) {
            return Err(DomainError::invalid(format!(
                "bot {bot} already acts in project {}",
                self.id
            )));
        }
        self.bots.push(bot);
        Ok(self.bots.last().expect("a bot was just pushed"))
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

fn check_bots(bots: &[Id]) -> Result<(), DomainError> {
    if bots.is_empty() {
        return Err(DomainError::invalid("a project needs at least one bot"));
    }
    for (index, bot) in bots.iter().enumerate() {
        if bots[..index].contains(bot) {
            return Err(DomainError::invalid(format!(
                "bot {bot} is listed twice in one project"
            )));
        }
    }
    Ok(())
}

fn check_name(name: String) -> Result<String, DomainError> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(DomainError::invalid("a name cannot be empty"));
    }
    Ok(name)
}
