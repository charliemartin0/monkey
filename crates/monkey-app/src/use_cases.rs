//! Use cases: what the daemon can be asked to do, in domain terms.
//!
//! No filesystem, no HTTP, no clock of its own: everything outside this crate is
//! a port.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use monkey_domain::{
    Annotation, AnnotationKind, Ask, DomainError, Entry, Gate, Id, Issue, IssueStatus, Plan,
    Project, Role, Routine, SessionId, Thread, Timestamp,
};

use crate::ports::{
    Clock, Cost, Engine, EngineEvent, ProjectStore, SessionRequest, StoreError, UseCaseError,
};
use crate::prompt;

/// How long one turn may take, asks and tool calls included, before monkeyd
/// files it as interrupted instead of leaving the person waiting forever.
pub const TURN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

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

/// The session a new thread speaks through. Minted here, once, and never from
/// anything the model says.
fn new_session() -> Result<SessionId, DomainError> {
    SessionId::parse(uuid::Uuid::new_v4().to_string())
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
        new_session()?,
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

/// What one turn produced: the person's words, the captain's last reply, the
/// asks it raised, and what it cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub message: Entry,
    pub answer: Entry,
    pub asks: Vec<Ask>,
    pub cost: Option<Cost>,
}

/// One captain turn: the person's message, the rules as they are right now, and
/// the captain's answer as the engine brings it.
///
/// The person's message is written before the engine is called, so a failed turn
/// leaves their words in the transcript and an entry that says what happened.
pub fn take_turn(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    project_id: &str,
    thread_id: &str,
    text: &str,
) -> Result<Turn, UseCaseError> {
    take_turn_within(
        store,
        engine,
        clock,
        project_id,
        thread_id,
        text,
        TURN_TIMEOUT,
    )
}

/// [`take_turn`] with the deadline named, so a test can watch one expire.
#[allow(clippy::too_many_arguments)]
pub fn take_turn_within(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    project_id: &str,
    thread_id: &str,
    text: &str,
    timeout: Duration,
) -> Result<Turn, UseCaseError> {
    let id = Id::parse(project_id)?;
    let thread = Id::parse(thread_id)?;
    let project = store.project(&id)?;
    if project.thread(&thread).is_none() {
        return Err(StoreError::NotFound {
            kind: "thread",
            id: thread_id.to_string(),
        }
        .into());
    };

    let message = Entry::new(new_id(clock)?, clock.now(), Role::Person, text)?;
    store.append_entry(&id, &thread, &message)?;

    let project = store.project(&id)?;
    let thread = project.thread(&thread).cloned().expect("the thread is there");
    let rules = store.rules(&project)?;
    let prompt = prompt::prompt(&rules, &thread);
    let session = engine.open(&SessionRequest {
        project: &project,
        thread: &thread,
        prompt: &prompt,
    })?;
    session.prompt(text)?;

    let deadline = Instant::now() + timeout;
    let mut asks = Vec::new();
    let mut cost = None;
    let mut answer: Option<Entry> = None;
    let mut finished = false;

    while !finished {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let entry = interrupted(store, clock, &id, &thread, "the turn ran past its deadline")?;
            answer = Some(entry);
            break;
        }
        let event = match session.next(remaining) {
            Ok(Some(event)) => event,
            Ok(None) => continue,
            Err(error) => {
                let entry = interrupted(
                    store,
                    clock,
                    &id,
                    &thread,
                    &format!("the engine stopped ({error})"),
                )?;
                answer = Some(entry);
                break;
            }
        };
        match event {
            EngineEvent::Started | EngineEvent::TextDelta { .. } | EngineEvent::Tool { .. } => {}
            EngineEvent::Subagents(_) => {}
            EngineEvent::Text { text } => {
                if text.trim().is_empty() {
                    continue;
                }
                let entry = Entry::new(new_id(clock)?, clock.now(), Role::Captain, text)?;
                store.append_entry(&id, thread.id(), &entry)?;
                answer = Some(entry);
            }
            EngineEvent::Ask(draft) => {
                let ask = Ask::new(
                    draft.id,
                    clock.now(),
                    draft.title,
                    draft.detail,
                    draft.options,
                    draft.approval,
                )?;
                store.save_ask(&id, thread.id(), &ask)?;
                asks.push(ask);
            }
            EngineEvent::Settled => {
                cost = session.cost().ok().flatten();
                if let Some(report) = &cost {
                    store.save_cost(&id, thread.id(), report)?;
                }
                finished = true;
            }
            EngineEvent::Interrupted { reason } => {
                let entry = interrupted(store, clock, &id, &thread, &reason)?;
                answer = Some(entry);
                finished = true;
            }
            EngineEvent::Failed { message } => {
                let entry = interrupted(store, clock, &id, &thread, &message)?;
                answer = Some(entry);
                finished = true;
            }
        }
    }

    let answer = match answer {
        Some(answer) => answer,
        None => interrupted(store, clock, &id, &thread, "the engine answered nothing")?,
    };
    Ok(Turn {
        message,
        answer,
        asks,
        cost,
    })
}

/// Files the entry a turn leaves when it did not finish: the person is told the
/// turn was interrupted rather than left with silence.
fn interrupted(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &Id,
    thread: &Thread,
    why: &str,
) -> Result<Entry, UseCaseError> {
    let text = format!("this turn was interrupted: {why}");
    let entry = Entry::new(new_id(clock)?, clock.now(), Role::System, text)?;
    store.append_entry(project, thread.id(), &entry)?;
    Ok(entry)
}

/// Closes every turn a previous daemon left open: a thread whose last entry is a
/// person or a routine still waiting for an answer was interrupted mid-turn.
///
/// Called once at boot. When the engine is there it is asked what it was doing,
/// so the entry says whether work was still in flight rather than guessing.
pub fn reconcile_interrupted(
    store: &dyn ProjectStore,
    engine: Option<&dyn Engine>,
    clock: &dyn Clock,
) -> Result<usize, UseCaseError> {
    let mut filed = 0;
    for project in store.projects()? {
        for captain in project.captains() {
            for thread in captain.threads() {
                let waiting = matches!(
                    thread.entries().last().map(Entry::role),
                    Some(Role::Person | Role::Routine)
                );
                if !waiting {
                    continue;
                }
                let why = match engine {
                    Some(engine) => match session_for(store, engine, project.id(), thread.id())
                        .and_then(|session| Ok(session.state()?))
                    {
                        Ok(state) if state.pending_async => {
                            "the daemon stopped mid-turn and the engine still had background work"
                                .to_string()
                        }
                        Ok(state) if state.streaming => {
                            "the daemon stopped mid-turn while the engine was still answering"
                                .to_string()
                        }
                        Ok(_) => "the daemon stopped before the captain answered".to_string(),
                        Err(_) => {
                            "the daemon stopped before the captain answered, and the engine could                              not be reopened"
                                .to_string()
                        }
                    },
                    None => "the daemon stopped before the captain answered".to_string(),
                };
                let entry = Entry::new(
                    new_id(clock)?,
                    clock.now(),
                    Role::System,
                    format!("this turn was interrupted: {why}"),
                )?;
                store.append_entry(project.id(), thread.id(), &entry)?;
                filed += 1;
            }
        }
    }
    Ok(filed)
}

/// Answers an ask the engine is blocked on, and records the answer.
pub fn answer_ask(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    project: &str,
    thread: &str,
    ask: &str,
    value: &str,
) -> Result<Ask, UseCaseError> {
    let project_id = Id::parse(project)?;
    let thread_id = Id::parse(thread)?;
    let mut stored = store.ask(&project_id, &Id::parse(ask)?)?;
    stored.answer(value)?;
    let value = stored
        .resolution()
        .answer()
        .expect("an answered ask carries its answer")
        .to_string();
    let session = session_for(store, engine, &project_id, &thread_id)?;
    session.answer(stored.id(), &value)?;
    store.save_ask(&project_id, &thread_id, &stored)?;
    Ok(stored)
}

/// Turns an ask down: the engine does not run what it asked about.
pub fn decline_ask(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    project: &str,
    thread: &str,
    ask: &str,
) -> Result<Ask, UseCaseError> {
    let project_id = Id::parse(project)?;
    let thread_id = Id::parse(thread)?;
    let mut stored = store.ask(&project_id, &Id::parse(ask)?)?;
    stored.decline()?;
    let session = session_for(store, engine, &project_id, &thread_id)?;
    session.decline(stored.id())?;
    store.save_ask(&project_id, &thread_id, &stored)?;
    Ok(stored)
}

/// The session a thread already speaks through, without prompting it.
fn session_for(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    project: &Id,
    thread: &Id,
) -> Result<std::sync::Arc<dyn crate::ports::Session>, UseCaseError> {
    let project = store.project(project)?;
    let Some(thread) = project.thread(thread).cloned() else {
        return Err(StoreError::NotFound {
            kind: "thread",
            id: thread.to_string(),
        }
        .into());
    };
    let rules = store.rules(&project)?;
    let prompt = prompt::prompt(&rules, &thread);
    Ok(engine.open(&SessionRequest {
        project: &project,
        thread: &thread,
        prompt: &prompt,
    })?)
}

/// An ask still waiting for the person, with where it lives.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenAsk {
    pub project: Id,
    pub thread: Id,
    pub ask: Ask,
}

/// Every ask still waiting for the person, across every project.
pub fn open_asks(store: &dyn ProjectStore) -> Result<Vec<OpenAsk>, UseCaseError> {
    let mut open = Vec::new();
    for project in store.projects()? {
        for captain in project.captains() {
            for thread in captain.threads() {
                for ask in store.asks(project.id(), thread.id())? {
                    if ask.resolution().is_open() {
                        open.push(OpenAsk {
                            project: project.id().clone(),
                            thread: thread.id().clone(),
                            ask,
                        });
                    }
                }
            }
        }
    }
    Ok(open)
}

/// Every ask a thread raised, oldest first.
pub fn asks(store: &dyn ProjectStore, project: &str, thread: &str) -> Result<Vec<Ask>, UseCaseError> {
    Ok(store.asks(&Id::parse(project)?, &Id::parse(thread)?)?)
}

/// What the engine last reported this thread cost.
pub fn cost(
    store: &dyn ProjectStore,
    project: &str,
    thread: &str,
) -> Result<Option<Cost>, UseCaseError> {
    Ok(store.cost(&Id::parse(project)?, &Id::parse(thread)?)?)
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
