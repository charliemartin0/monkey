//! Use cases: what the daemon can be asked to do, in domain terms.
//!
//! No filesystem, no HTTP, no clock of its own: everything outside this crate is
//! a port.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use monkey_domain::{
    Annotation, AnnotationKind, DomainError, Entry, Gate, Id, Issue, IssueStatus, Plan, Project,
    Role, Routine, Timestamp,
};

use crate::ports::{Clock, Model, ProjectStore, StoreError, UseCaseError};
use crate::prompt;

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// An id from the clock and a counter: sortable, unique within a millisecond,
/// and never something a model gets to choose.
fn new_id(clock: &dyn Clock) -> Result<Id, DomainError> {
    let millis = clock.now().millis();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed) & 0xfff;
    let mut bytes = Vec::with_capacity(12);
    for shift in (0..10).rev() {
        bytes.push(ALPHABET[((millis >> (shift * 5)) & 31) as usize]);
    }
    let mut tail = [b'0'; 3];
    for (index, slot) in tail.iter_mut().enumerate() {
        *slot = ALPHABET[((count >> ((2 - index) * 4)) & 15) as usize];
    }
    bytes.extend_from_slice(&tail);
    Id::parse(String::from_utf8(bytes).expect("ids are ascii"))
}

/// Creates a project from a folder, and its captain with it.
pub fn create_project(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    folder: &str,
) -> Result<Project, UseCaseError> {
    let root = store.resolve_root(folder)?;
    let existing = store.projects()?;
    if let Some(project) = existing
        .iter()
        .find(|project| project.roots().iter().any(|known| known == &root.path))
    {
        return Err(StoreError::AlreadyExists {
            id: project.id().to_string(),
            root: root.path,
        }
        .into());
    }
    let project = Project::start(
        new_id(clock)?,
        root.name,
        vec![root.path],
        clock.now(),
        new_id(clock)?,
        new_id(clock)?,
    )?;
    store.save_project(&project)?;
    Ok(project)
}

pub fn projects(store: &dyn ProjectStore) -> Result<Vec<Project>, UseCaseError> {
    Ok(store.projects()?)
}

pub fn project(store: &dyn ProjectStore, project: &str) -> Result<Project, UseCaseError> {
    Ok(store.project(&Id::parse(project)?)?)
}

/// One captain turn: the person's message, the rules as they are right now, and
/// the captain's reply.
///
/// The person's message is written before the model is called, so a failed call
/// leaves their words in the transcript and an error the window can show.
pub fn take_turn(
    store: &dyn ProjectStore,
    model: &dyn Model,
    clock: &dyn Clock,
    project_id: &str,
    thread_id: &str,
    text: &str,
) -> Result<(Entry, Entry), UseCaseError> {
    let id = Id::parse(project_id)?;
    let thread = Id::parse(thread_id)?;
    let project = store.project(&id)?;
    if project.thread(&thread).is_none() {
        return Err(StoreError::NotFound {
            kind: "thread",
            id: thread_id.to_string(),
        }
        .into());
    }

    let message = Entry::new(new_id(clock)?, clock.now(), Role::Person, text)?;
    store.append_entry(&id, &thread, &message)?;

    let project = store.project(&id)?;
    let rules = store.rules(&project)?;
    let transcript = project.thread(&thread).expect("the thread is there");
    let prompt = prompt::prompt(&rules, transcript);
    let reply = model.reply(&prompt)?;

    let answer = Entry::new(new_id(clock)?, clock.now(), Role::Captain, reply)?;
    store.append_entry(&id, &thread, &answer)?;
    Ok((message, answer))
}

/// Stores a plan document at revision 1.
pub fn save_plan(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    title: &str,
    markdown: &str,
) -> Result<Plan, UseCaseError> {
    let id = Id::parse(project)?;
    store.project(&id)?;
    let plan = Plan::start(new_id(clock)?, title, markdown)?;
    store.save_plan(&id, &plan)?;
    Ok(plan)
}

/// Saves the next revision of a plan; every piece of markup so far is answered.
pub fn revise_plan(
    store: &dyn ProjectStore,
    project: &str,
    plan: &str,
    markdown: &str,
) -> Result<Plan, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut plan = store.plan(&project_id, &Id::parse(plan)?)?;
    plan.revise(markdown);
    store.save_plan(&project_id, &plan)?;
    Ok(plan)
}

/// Records what a person marked up on the current revision.
#[allow(clippy::too_many_arguments)]
pub fn annotate_plan(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    plan: &str,
    anchor: &str,
    kind: AnnotationKind,
    body: &str,
    replacement: Option<&str>,
) -> Result<Annotation, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut plan = store.plan(&project_id, &Id::parse(plan)?)?;
    let annotation = Annotation::new(
        new_id(clock)?,
        plan.latest().number(),
        anchor,
        kind,
        body,
        replacement.map(str::to_string),
    )?;
    plan.annotate(annotation.clone())?;
    store.save_plan(&project_id, &plan)?;
    Ok(annotation)
}

pub fn approve_plan(
    store: &dyn ProjectStore,
    project: &str,
    plan: &str,
) -> Result<Plan, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut plan = store.plan(&project_id, &Id::parse(plan)?)?;
    plan.approve()?;
    store.save_plan(&project_id, &plan)?;
    Ok(plan)
}

pub fn plans(store: &dyn ProjectStore, project: &str) -> Result<Vec<Plan>, UseCaseError> {
    Ok(store.plans(&Id::parse(project)?)?)
}

pub fn plan(store: &dyn ProjectStore, project: &str, plan: &str) -> Result<Plan, UseCaseError> {
    Ok(store.plan(&Id::parse(project)?, &Id::parse(plan)?)?)
}

/// A routine waking its captain: the transcript entry it left, and the routine
/// as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct Fired {
    pub project: Id,
    pub routine: Routine,
    pub entry: Entry,
}

/// Wakes every captain whose routine has come due, across every project.
///
/// A wake-up is a transcript entry, not a model call: the captain answers it on
/// its next turn.
pub fn fire_due_routines(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
) -> Result<Vec<Fired>, UseCaseError> {
    let now = clock.now();
    let mut fired = Vec::new();
    for project in store.projects()? {
        for routine in store.routines(project.id())? {
            if !routine.is_due(now) {
                continue;
            }
            let entry = Entry::new(
                new_id(clock)?,
                now,
                Role::Routine,
                routine.prompt(),
            )?;
            let thread = project.first_thread().id().clone();
            store.append_entry(project.id(), &thread, &entry)?;
            let mut fired_routine = routine.clone();
            fired_routine.fired(now);
            store.save_routine(project.id(), &fired_routine)?;
            fired.push(Fired {
                project: project.id().clone(),
                routine: fired_routine,
                entry,
            });
        }
    }
    Ok(fired)
}

/// Adds a routine to a project. A routine is a file, so it can be read, edited
/// and deleted without asking the model.
pub fn add_routine(
    store: &dyn ProjectStore,
    project: &str,
    name: &str,
    every_secs: u64,
    prompt: &str,
) -> Result<Routine, UseCaseError> {
    let project_id = Id::parse(project)?;
    store.project(&project_id)?;
    let routine = Routine::new(name, prompt, Duration::from_secs(every_secs))?;
    store.save_routine(&project_id, &routine)?;
    Ok(routine)
}

pub fn routines(store: &dyn ProjectStore, project: &str) -> Result<Vec<Routine>, UseCaseError> {
    Ok(store.routines(&Id::parse(project)?)?)
}

/// The issues a project carries, oldest first.
pub fn issues(store: &dyn ProjectStore, project: &str) -> Result<Vec<Issue>, UseCaseError> {
    Ok(store.issues(&Id::parse(project)?)?)
}

pub fn issue(store: &dyn ProjectStore, project: &str, issue: &str) -> Result<Issue, UseCaseError> {
    Ok(store.issue(&Id::parse(project)?, &Id::parse(issue)?)?)
}

/// An issue is filed by a captain, and starts in Todo. Its title is the only thing it needs.
pub fn create_issue(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    captain: &str,
    title: &str,
    body: &str,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let captain = Id::parse(captain)?;
    let stored = store.project(&project_id)?;
    if stored.captain(&captain).is_none() {
        return Err(StoreError::NotFound {
            kind: "captain",
            id: captain.to_string(),
        }
        .into());
    }
    let issue = Issue::new(new_id(clock)?, captain, title, body)?;
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Moves an issue between Todo, In progress and Done.
pub fn set_issue_status(
    store: &dyn ProjectStore,
    project: &str,
    issue: &str,
    status: IssueStatus,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut issue = store.issue(&project_id, &Id::parse(issue)?)?;
    issue.set_status(status);
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Whether a plan may be implemented: only an approved plan may.
pub fn may_implement(plan: &Plan) -> bool {
    matches!(plan.gate(), Gate::Approved)
}

pub fn now(clock: &dyn Clock) -> Timestamp {
    clock.now()
}
