//! Use cases: what the daemon can be asked to do, in domain terms.
//!
//! No filesystem, no HTTP, no clock of its own: everything outside this crate is
//! a port.

use std::sync::atomic::{AtomicU64, Ordering};

use monkey_domain::{Annotation, AnnotationKind, DomainError, Gate, Id, Plan, Project, Timestamp};

use crate::ports::{Clock, ProjectStore, StoreError, UseCaseError};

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

/// Whether a plan may be implemented: only an approved plan may.
pub fn may_implement(plan: &Plan) -> bool {
    matches!(plan.gate(), Gate::Approved)
}

pub fn now(clock: &dyn Clock) -> Timestamp {
    clock.now()
}
