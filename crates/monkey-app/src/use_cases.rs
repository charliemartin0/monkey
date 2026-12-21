//! Use cases: what the daemon can be asked to do, in domain terms.
//!
//! No filesystem, no HTTP, no clock of its own: everything outside this crate is
//! a port.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey_domain::{
    Annotation, AnnotationKind, Ask, Avatar, Bot, BotKind, Dispatch, DispatchAcknowledgement,
    DispatchEngine, DispatchState,
    DomainError, Entry, Evidence, EvidenceSource, Gate, Id, Issue, IssueComment, IssuePriority,
    IssueStatus, Part,
    Plan, Project, Proposal, ProposalState, Role, RouteBackend, RouteRecord, Routine, SessionId,
    Thread, Timestamp, ToolStatus,
};
use sha2::{Digest, Sha256};

use crate::live::{self, Activity, Live, LiveView};
use crate::ports::{
    AcknowledgeOutcome, AttachmentRequest, BotRules, Clock, Cost, DispatchEvent, DispatchRequest, DispatchRun,
    Dispatcher, Engine, EngineEvent, EngineKind, EngineStatus, Landing, LandingError, ProjectStore,
    RosterEntry, SessionRequest, StoreError, ThreadRef, ThreadUnread, UseCaseError,
};
use crate::briefing;
use crate::root_answer::{self, RootAnswerStaging, StagedRootAnswer, SubmissionContext};
use crate::data::snapshots;
use crate::jev::{JevTrace, SystemOne, evaluate_with_jev};
use crate::route::{
    Budget, BudgetError, CandidateAssessment, EngineAssessment, EngineCandidate, QuotaProvider,
    RouteDecision, RouteMode, RoutePolicy, RouteRequest, Router, WorkClass, WorkNeeds,
    assess_candidates, assess_engines, build_engines, evaluate_rules, fit_engine_assessments,
};
use crate::prompt;
use crate::tail;

/// How long one turn may take, asks and tool calls included, before monkeyd
/// files it as interrupted instead of leaving the person waiting forever.
pub const TURN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// How long one automatic parent-answer turn may take. It is a background
/// answer, not the person waiting: short enough that a stuck parent escalates
/// instead of parking the question forever.
pub const PARENT_ANSWER_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// How long a turn waits on the engine in one go. A wake-up with nothing to fold
/// is what refreshes a live read during a silent stretch (a tool running, a
/// subagent working), so it stays short enough to notice and long enough to cost
/// nothing.
const LIVE_TICK: Duration = Duration::from_secs(1);

/// How often the engine's own state is asked for while a turn runs: the context
/// meter and the queue change mid-turn, and a poll every 100 ms should not turn
/// into a `get_state` every 100 ms.
const LIVE_REFRESH: Duration = Duration::from_millis(250);

/// How many resolved asks a project's ask list carries. Open asks are never cut.
pub const RECENT_ASKS: usize = 20;

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// An id from the clock and a counter: sortable, unique within a millisecond,
/// and never something a model gets to choose.
pub(crate) fn new_id(clock: &dyn Clock) -> Result<Id, DomainError> {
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

/// A fixed-length id derived from stable facts, so a retry lands on the same
/// record without assuming the caller's ids fit in a prefix plus suffix.
fn derived_id(prefix: &str, parts: &[&str]) -> Result<Id, DomainError> {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let hex: String = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Id::parse(format!("{prefix}-{hex}"))
}

/// The session a new thread speaks through. Minted here, once, and never from
/// anything the model says.
pub(crate) fn new_session() -> Result<SessionId, DomainError> {
    SessionId::parse(uuid::Uuid::new_v4().to_string())
}

/// The charter a project's own bot starts with: the folder it keeps.
pub fn project_charter(name: &str, root: &str) -> String {
    format!(
        "You are {name}, the bot for the {name} project at {root}. You keep this folder's \
         notes and issues, and answer the person on your threads. You do not act outside \
         this project's folders unless the \
         person hands you something there."
    )
}

/// The charter the root bot starts with: what Monkey is, and what it is not.
pub const ROOT_CHARTER: &str = "\
You are Monkey, the root bot of this Monkey install. You hold the person's attention: what \
needs them first, answered in place, and you triage whatever they bring and hand it to the bot \
that should own it. You propose a bot when you see the person repeat a process. You do not replace a \
project's own bot: that bot holds its folder's knowledge, and you route to it.";

/// Creates a project from a folder, with its own bot and that bot's first thread.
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
    let bot = Bot::start(
        new_id(clock)?,
        root.name.clone(),
        BotKind::Project,
        project_charter(&root.name, &root.path),
    )?;
    store.save_bot(&bot)?;
    let project = Project::start(
        new_id(clock)?,
        root.name,
        vec![root.path],
        clock.now(),
        vec![bot.id().clone()],
    )?;
    store.save_project(&project)?;
    let thread = Thread::start(
        new_id(clock)?,
        bot.id().clone(),
        Some(project.id().clone()),
        new_session()?,
    );
    store.save_thread(&thread)?;
    Ok(project)
}

pub fn projects(store: &dyn ProjectStore) -> Result<Vec<Project>, UseCaseError> {
    Ok(store.projects()?)
}

pub fn project(store: &dyn ProjectStore, project: &str) -> Result<Project, UseCaseError> {
    Ok(store.project(&Id::parse(project)?)?)
}

/// Every bot, the root bot first.
pub fn bots(store: &dyn ProjectStore) -> Result<Vec<Bot>, UseCaseError> {
    let mut bots = store.bots()?;
    bots.sort_by_key(|bot| !bot.is_root());
    Ok(bots)
}

pub fn bot(store: &dyn ProjectStore, bot: &str) -> Result<Bot, UseCaseError> {
    Ok(store.bot(&Id::parse(bot)?)?)
}

/// The bots `viewer` may see in its roster: one level down only. Each entry
/// carries its id, name, kind, charter and the projects where it may act.
pub fn visible_roster(viewer: &Bot, bots: &[Bot], projects: &[Project]) -> Vec<RosterEntry> {
    let mut roster: Vec<RosterEntry> = bots
        .iter()
        .filter(|other| viewer.sees_in_roster(other))
        .map(|other| RosterEntry {
            id: other.id().to_string(),
            name: other.name().to_string(),
            kind: other.kind().as_str().to_string(),
            charter: other.charter().to_string(),
            allowed_scope: projects
                .iter()
                .filter(|project| other.may_act_in(project))
                .map(|project| {
                    format!(
                        "{} [{}] ({})",
                        project.name(),
                        project.id(),
                        project.roots().join(", ")
                    )
                })
                .collect(),
        })
        .collect();
    roster.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    roster
}

/// The rules one turn reads: the store's files plus the bot's roster, read
/// fresh from the store when the turn is assembled. A specialist never reads a
/// roster, so it does not scan every bot and project for one.
fn turn_rules(
    store: &dyn ProjectStore,
    bot: &Bot,
    project: Option<&Project>,
) -> Result<BotRules, UseCaseError> {
    let mut rules = store.rules(bot, project)?;
    if bot.kind() != BotKind::Specialist {
        let bots = store.bots()?;
        let projects = store.projects()?;
        rules.roster = visible_roster(bot, &bots, &projects);
    }
    Ok(rules)
}

/// Creates a bot. A specialist carries a capability; nothing about it is scoped
/// until a project lists it.
pub fn create_bot(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    name: &str,
    kind: BotKind,
    charter: &str,
) -> Result<Bot, UseCaseError> {
    if kind == BotKind::Root {
        return Err(StoreError::Invalid {
            what: "bot",
            why: "there is exactly one root bot, and the store creates it".to_string(),
        }
        .into());
    }
    create_bot_with_id(store, new_id(clock)?, name, kind, charter)
}

fn create_bot_with_id(
    store: &dyn ProjectStore,
    id: Id,
    name: &str,
    kind: BotKind,
    charter: &str,
) -> Result<Bot, UseCaseError> {
    if kind == BotKind::Root {
        return Err(StoreError::Invalid {
            what: "bot",
            why: "there is exactly one root bot, and the store creates it".to_string(),
        }
        .into());
    }
    let bot = Bot::start(id, name, kind, charter)?;
    store.save_bot(&bot)?;
    Ok(bot)
}

/// Files a proposal from a root thread, citing distinct entries in that thread.
pub fn file_bot_proposal(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    thread: &str,
    pattern: &str,
    name: &str,
    charter: &str,
    entries: &[String],
) -> Result<Proposal, UseCaseError> {
    let root = store
        .bots()?
        .into_iter()
        .find(Bot::is_root)
        .ok_or_else(|| StoreError::Failed("root bot missing".into()))?;
    let thread_id = Id::parse(thread)?;
    let transcript = store.thread(root.id(), &thread_id)?;
    let mut seen = std::collections::HashSet::new();
    let mut evidence = Vec::new();
    for entry in entries {
        let citation = entry.trim();
        if citation.is_empty() {
            return Err(StoreError::Invalid {
                what: "proposal",
                why: "evidence cannot be empty".into(),
            }
            .into());
        }
        let found = transcript
            .entries()
            .iter()
            .find(|known| {
                !seen.contains(known.id())
                    && (known.id().as_str() == citation || known.text().contains(citation))
            })
            .ok_or_else(|| StoreError::Invalid {
                what: "proposal",
                why: "evidence must cite distinct text entries in the root thread".into(),
            })?;
        let entry_id = found.id().clone();
        seen.insert(entry_id.clone());
        evidence.push(Evidence::new(
            EvidenceSource::Thread {
                thread: thread_id.clone(),
                entry: entry_id,
            },
            found.at(),
            found.text(),
        )?);
    }
    let ask_id = new_id(clock)?;
    let proposal = Proposal::start(new_id(clock)?, pattern, evidence, charter, ask_id.clone())?
        .with_name(name)?
        .with_proposer(root.id().clone())
        .with_created(clock.now());
    let detail = format!(
        "{}\n\nEvidence:\n{}",
        proposal.charter(),
        proposal
            .evidence()
            .iter()
            .map(|row| {
                let EvidenceSource::Thread { thread, entry } = &row.source else {
                    unreachable!("a filed proposal cites thread entries")
                };
                format!("{thread}/{entry}: {}", row.line)
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    let ask = Ask::new(
        ask_id,
        clock.now(),
        format!("Create a bot: {}", proposal.name()),
        Some(detail),
        vec!["Accept".into()],
    )?;
    store.save_proposal(root.id(), &proposal)?;
    store.save_ask(root.id(), &thread_id, &ask)?;
    Ok(proposal)
}

static PROPOSAL_DECISION: Mutex<()> = Mutex::new(());

fn decide_proposal(
    store: &dyn ProjectStore,
    bot: &Id,
    thread: &Id,
    ask: &Id,
    accept: bool,
    at: Timestamp,
) -> Result<Option<Ask>, UseCaseError> {
    let _guard = PROPOSAL_DECISION.lock().expect("proposal lock poisoned");
    let Some(mut proposal) = store
        .proposals(bot)?
        .into_iter()
        .find(|item| item.ask() == ask)
    else {
        return Ok(None);
    };
    let mut stored = store.ask(bot, thread, ask)?;
    let desired = if accept {
        ProposalState::Accepted
    } else {
        ProposalState::Dismissed
    };
    if proposal.state() != ProposalState::Open && proposal.state() != desired {
        return Err(StoreError::Invalid {
            what: "proposal",
            why: "proposal already resolved differently".into(),
        }
        .into());
    }
    if !accept && proposal.state() == ProposalState::Open {
        match store.bot(proposal.id()) {
            Ok(_) => {
                return Err(StoreError::Invalid {
                    what: "proposal",
                    why: "acceptance is already in progress; retry accept".into(),
                }
                .into());
            }
            Err(StoreError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    if accept {
        match store.bot(proposal.id()) {
            Ok(existing)
                if existing.name() == proposal.name()
                    && existing.charter() == proposal.charter()
                    && existing.kind() == BotKind::Specialist => {}
            Ok(_) => {
                return Err(StoreError::Invalid {
                    what: "proposal",
                    why: "bot identity already in use".into(),
                }
                .into());
            }
            Err(StoreError::NotFound { .. }) => {
                create_bot_with_id(
                    store,
                    proposal.id().clone(),
                    proposal.name(),
                    BotKind::Specialist,
                    proposal.charter(),
                )?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    if proposal.state() == ProposalState::Open {
        proposal.resolve(desired)?;
        store.save_proposal(bot, &proposal)?;
    }
    if stored.resolution().is_open() {
        if accept {
            stored.answer("Accept", at)?;
        } else {
            stored.decline(at)?;
        }
        store.save_ask(bot, thread, &stored)?;
    }
    Ok(Some(stored))
}

pub fn threads(store: &dyn ProjectStore) -> Result<Vec<Thread>, UseCaseError> {
    let mut out = Vec::new();
    for named in store.threads()? {
        out.push(store.thread(&named.bot, &named.thread)?);
    }
    Ok(out)
}

pub fn thread(store: &dyn ProjectStore, bot: &str, thread: &str) -> Result<Thread, UseCaseError> {
    Ok(store.thread(&Id::parse(bot)?, &Id::parse(thread)?)?)
}

/// Moves a thread's seen cursor through `entry` (the last entry the window has
/// shown) or through the whole journal when none is named. The cursor only
/// moves forward and is persisted, so it survives a daemon restart.
pub fn mark_thread_seen(
    store: &dyn ProjectStore,
    bot: &str,
    thread: &str,
    entry: Option<&str>,
) -> Result<Thread, UseCaseError> {
    let bot_id = Id::parse(bot)?;
    let thread_id = Id::parse(thread)?;
    let entry = match entry {
        Some(entry) if !entry.trim().is_empty() => Some(Id::parse(entry.trim())?),
        _ => None,
    };
    let mut found = store.thread(&bot_id, &thread_id)?;
    found.mark_seen(entry.as_ref())?;
    store.save_thread_seen(&bot_id, &thread_id, found.seen().unwrap_or(0))?;
    Ok(found)
}

/// Opens a new thread for a bot, in a project folder when it is about one.
///
/// Who may act where has one source: the project's own bot list, with the root
/// bot implicitly allowed everywhere.
pub fn start_thread(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot: &str,
    project: Option<&str>,
) -> Result<Thread, UseCaseError> {
    let bot = store.bot(&Id::parse(bot)?)?;
    let project = match project {
        Some(id) => {
            let project = store.project(&Id::parse(id)?)?;
            if !bot.may_act_in(&project) {
                return Err(StoreError::Invalid {
                    what: "thread",
                    why: format!("bot {} may not act in project {}", bot.id(), project.id()),
                }
                .into());
            }
            Some(project)
        }
        None => None,
    };
    let thread = Thread::start(
        new_id(clock)?,
        bot.id().clone(),
        project.as_ref().map(|project| project.id().clone()),
        new_session()?,
    );
    store.save_thread(&thread)?;
    Ok(thread)
}

/// What one turn produced: the person's words, the bot's last reply, the asks it
/// raised, and what it cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub message: Entry,
    pub answer: Entry,
    pub asks: Vec<Ask>,
    pub cost: Option<Cost>,
}

/// Per-turn feature switches read from the daemon configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnOptions {
    /// Attach an optional validated structured root answer to a settled root
    /// person turn on a host-tool-capable engine. Default off.
    pub root_answer: bool,
}

impl TurnOptions {
    pub fn root_answer_enabled() -> TurnOptions {
        TurnOptions { root_answer: true }
    }
}

/// One bot turn: the person's message, the rules as they are right now, and the
/// bot's answer as the engine brings it.
///
/// The person's message is written before the engine is called, so a failed turn
/// leaves their words in the transcript and an entry that says what happened.
pub fn take_turn(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    bot: &str,
    thread: &str,
    text: &str,
) -> Result<Turn, UseCaseError> {
    take_turn_within(store, engine, clock, bot, thread, text, TURN_TIMEOUT)
}

/// [`take_turn`] with the deadline named, so a test can watch one expire.
pub fn take_turn_within(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    bot: &str,
    thread: &str,
    text: &str,
    timeout: Duration,
) -> Result<Turn, UseCaseError> {
    take_turn_within_with_options(
        store,
        engine,
        clock,
        bot,
        thread,
        text,
        timeout,
        TurnOptions::default(),
    )
}

/// [`take_turn_within`] with per-turn feature switches named.
#[allow(clippy::too_many_arguments)]
pub fn take_turn_within_with_options(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    bot: &str,
    thread: &str,
    text: &str,
    timeout: Duration,
    options: TurnOptions,
) -> Result<Turn, UseCaseError> {
    drive_turn(
        store,
        engine,
        clock,
        bot,
        thread,
        &MessageInput::text(text),
        timeout,
        TurnMode::Person,
        options,
    )
}

/// [`take_turn`], reporting the turn while it runs: the daemon polls the same
/// projection this writes, and drops it when the turn is over.
pub fn take_turn_live(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    live: &Live,
    bot: &str,
    thread: &str,
    text: &str,
) -> Result<Turn, UseCaseError> {
    drive_turn(
        store,
        engine,
        clock,
        bot,
        thread,
        &MessageInput::text(text),
        TURN_TIMEOUT,
        TurnMode::Live { live, routing: None },
        TurnOptions::default(),
    )
}

/// [`take_turn_live`], routing the thread session before the engine is opened.
/// A disabled policy is a no-op; a routed model rides on the session request
/// and the decision is carried on the turn's answer entry.
#[allow(clippy::too_many_arguments)]
pub fn take_turn_live_routed(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    live: &Live,
    routing: &SessionRouting,
    bot: &str,
    thread: &str,
    input: &MessageInput,
) -> Result<Turn, UseCaseError> {
    take_turn_live_routed_with_options(
        store,
        engine,
        clock,
        live,
        routing,
        bot,
        thread,
        input,
        TurnOptions::default(),
    )
}

/// [`take_turn_live_routed`] with per-turn feature switches read from config.
#[allow(clippy::too_many_arguments)]
pub fn take_turn_live_routed_with_options(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    live: &Live,
    routing: &SessionRouting,
    bot: &str,
    thread: &str,
    input: &MessageInput,
    options: TurnOptions,
) -> Result<Turn, UseCaseError> {
    drive_turn(
        store,
        engine,
        clock,
        bot,
        thread,
        input,
        TURN_TIMEOUT,
        TurnMode::Live {
            live,
            routing: Some(routing),
        },
        options,
    )
}

/// How one turn is run: a person's turn, a live turn, or an automatic
/// parent-answer turn that a routine wake owns and that stops at an ask rather
/// than waiting for a person who is not in this loop.
#[derive(Clone, Copy)]
enum TurnMode<'a> {
    Person,
    Live {
        live: &'a Live,
        routing: Option<&'a SessionRouting>,
    },
    ParentAnswer {
        live: Option<&'a Live>,
        routing: Option<&'a SessionRouting>,
    },
}

impl TurnMode<'_> {
    fn live(&self) -> Option<&Live> {
        match self {
            TurnMode::Person => None,
            TurnMode::Live { live, .. } => Some(live),
            TurnMode::ParentAnswer { live, .. } => *live,
        }
    }

    fn routing(&self) -> Option<&SessionRouting> {
        match self {
            TurnMode::Person => None,
            TurnMode::Live { routing, .. } | TurnMode::ParentAnswer { routing, .. } => *routing,
        }
    }

    fn role(&self) -> Role {
        match self {
            TurnMode::ParentAnswer { .. } => Role::Routine,
            _ => Role::Person,
        }
    }

    fn stop_on_ask(&self) -> bool {
        matches!(self, TurnMode::ParentAnswer { .. })
    }
}

/// One message the person sends: its text, files to copy into durable thread
/// storage as attachments, and an earlier entry in the same thread it replies
/// to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageInput {
    pub text: String,
    pub attachments: Vec<AttachmentRequest>,
    pub reply_to: Option<String>,
}

impl MessageInput {
    pub fn text(text: impl Into<String>) -> MessageInput {
        MessageInput {
            text: text.into(),
            ..MessageInput::default()
        }
    }
}

/// One turn, with somewhere to report it while it runs.
#[allow(clippy::too_many_arguments)]
fn drive_turn(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    bot_id: &str,
    thread_id: &str,
    input: &MessageInput,
    timeout: Duration,
    mode: TurnMode<'_>,
    options: TurnOptions,
) -> Result<Turn, UseCaseError> {
    let bot = store.bot(&Id::parse(bot_id)?)?;
    let id = bot.id().clone();
    let thread = Id::parse(thread_id)?;
    let stored = store.thread(&id, &thread).map_err(|error| match error {
        StoreError::NotFound { .. } => StoreError::NotFound {
            kind: "thread",
            id: thread_id.to_string(),
        },
        other => other,
    })?;
    let route = match mode.routing() {
        Some(routing) => route_thread_session(&stored, &input.text, routing, clock)?,
        None => None,
    };
    let live = mode.live();

    // A reply names an earlier entry that must already be in this thread.
    let reply_target = match &input.reply_to {
        Some(raw) => {
            let reply_id = Id::parse(raw.clone())?;
            let target = stored
                .entries()
                .iter()
                .find(|entry| entry.id() == &reply_id)
                .cloned()
                .ok_or_else(|| StoreError::NotFound {
                    kind: "entry",
                    id: raw.clone(),
                })?;
            Some(target)
        }
        None => None,
    };
    let project = match stored.project() {
        Some(project) => Some(store.project(project)?),
        None => None,
    };
    let roots: Vec<String> = project
        .as_ref()
        .map(|project| project.roots().to_vec())
        .unwrap_or_default();

    // The turn's start names every entry this turn writes: the live block's
    // message id carries it, so a store entry and its block can be one row.
    // Attachments are copied and checked before the entry is appended, so a
    // refused send stores nothing of the person's draft.
    let started = clock.now();
    let message_id = new_id(clock)?;
    let mut parts = Vec::new();
    if !input.text.is_empty() || input.attachments.is_empty() {
        parts.push(Part::text(input.text.clone()));
    }
    let mut total: u64 = 0;
    for (index, request) in input.attachments.iter().enumerate() {
        match store.store_attachment(&id, &thread, &message_id, index, request, &roots, total) {
            Ok(stored) => {
                total = total.saturating_add(stored.size);
                match Part::file(stored.name, stored.size, stored.path) {
                    Ok(part) => parts.push(part),
                    Err(error) => {
                        let _ = store.discard_attachments(&id, &thread, &message_id);
                        return Err(error.into());
                    }
                }
            }
            Err(error) => {
                let _ = store.discard_attachments(&id, &thread, &message_id);
                return Err(error.into());
            }
        }
    }
    let recorded = Entry::from_parts(message_id.clone(), started, mode.role(), parts)
        .map(|entry| entry.with_reply_to(reply_target.as_ref().map(|target| target.id().clone())));
    let message = match recorded {
        Ok(message) => message,
        Err(error) => {
            if !input.attachments.is_empty() {
                let _ = store.discard_attachments(&id, &thread, &message_id);
            }
            return Err(error.into());
        }
    };
    store.append_entry(&id, &thread, &message)?;

    let mut thread = store.thread(&id, &thread)?;
    // Saying something in a thread means the person has seen it through their
    // own message; what the bot writes afterwards is what counts as unread.
    if mode.role() == Role::Person {
        thread.mark_seen(Some(message.id()))?;
        store.save_thread_seen(
            &id,
            &thread.id().clone(),
            thread.seen().unwrap_or(0),
        )?;
    }
    let rules = turn_rules(store, &bot, project.as_ref())?;
    let root_turn = bot.is_root() && mode.role() == Role::Person;
    let structured_staging = if root_turn
        && options.root_answer
        && engine.capabilities().host_tools
    {
        engine.root_answer_staging()
    } else {
        None
    };
    let structured_root = structured_staging.is_some();
    let root_briefing = root_turn.then(|| {
        let fallback_live = Live::new();
        let live = mode.live().unwrap_or(&fallback_live);
        if structured_root {
            briefing::root_briefing_for_turn(store, live, clock)
        } else {
            let prompt = briefing::root_snapshot_for_turn(store, live, clock);
            briefing::RootBriefingRender {
                prompt,
                registry: crate::root_answer::RootAnswerRegistry::new(),
                read_at: clock.now(),
                coverage: crate::root_answer::RootBriefingCoverage::default(),
            }
        }
    });
    let root_snapshot = root_briefing.as_ref().map(|render| render.prompt.as_str());
    let mut prompt = prompt::prompt(&rules, &thread);
    if let Some(snapshot) = root_snapshot {
        prompt = prompt::with_context(prompt, snapshot);
    }
    let thread_route_engine = stored
        .entries()
        .iter()
        .rev()
        .find_map(|entry| entry.route())
        .and_then(|route| route.engine())
        .and_then(EngineKind::parse);
    let session_route_engine = route
        .as_ref()
        .and_then(|record| record.engine())
        .and_then(EngineKind::parse)
        .or(thread_route_engine);
    let session = engine.open(&SessionRequest {
        bot: &bot,
        project: project.as_ref(),
        thread: &thread,
        prompt: &prompt,
        model: route.as_ref().and_then(|record| record.model()),
        engine: session_route_engine,
    })?;
    // Whatever happens next, the live entry goes when this turn does: a failure
    // must not leave a turn that looks like it is still running, and a turn that
    // was replaced by a newer one leaves the newer entry alone.
    let _reported = live.map(|live| LiveEnd {
        live,
        bot: id.clone(),
        thread: thread.id().clone(),
        started: live.begin(&id, thread.id(), started),
    });
    let mut root_answer_guard: Option<RootAnswerTurnGuard> = None;
    if let Some(staging) = structured_staging
        && let Some(render) = root_briefing.as_ref()
        && render.coverage.available()
    {
        let context = SubmissionContext {
            person_entry_id: message.id().clone(),
            registry: render.registry.clone(),
            observed_at: render.read_at,
            coverage: render.coverage.clone(),
        };
        if let Some(generation) =
            staging.begin(id.clone(), thread.id().clone(), message.id().clone(), context)
        {
            if session.begin_host_turn(&generation).is_ok() {
                root_answer_guard = Some(RootAnswerTurnGuard {
                    staging,
                    session: Arc::clone(&session),
                    thread: thread.id().clone(),
                    generation,
                    settled: false,
                });
            } else {
                staging.discard(thread.id(), &generation);
            }
        }
    }
    let root_answer_guidance = root_answer_guard
        .as_ref()
        .map(|_| root_answer::ROOT_ANSWER_GUIDANCE);
    let reports = prompt::new_parent_reports(&thread, message.id());
    let outgoing = prompt::session_prompt_with_snapshot_and_guidance(
        root_snapshot,
        root_answer_guidance,
        &reports,
        &message,
        reply_target.as_ref(),
        &input.text,
    );
    session.prompt(&outgoing)?;

    let deadline = Instant::now() + timeout;
    let mut last_refresh = None;
    let mut asks = Vec::new();
    let mut cost = None;
    let mut answer: Option<Entry> = None;
    let mut finished = false;
    let mut stopped_on_ask = false;

    while !finished {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let entry = interrupted(
                store,
                clock,
                &id,
                &thread,
                "the turn ran past its deadline",
                route.as_ref(),
                started,
            )?;
            answer = Some(entry);
            break;
        }
        let wait = remaining.min(LIVE_TICK);
        let event = match session.next(wait) {
            Ok(Some(event)) => event,
            Ok(None) => {
                // Nothing to fold: the engine is quiet but the turn is not over.
                refreshed(live, session.as_ref(), &id, thread.id(), &mut last_refresh);
                continue;
            }
            Err(error) => {
                let entry = interrupted(
                    store,
                    clock,
                    &id,
                    &thread,
                    &format!("the engine stopped ({error})"),
                    route.as_ref(),
                    started,
                )?;
                answer = Some(entry);
                break;
            }
        };
        if let Some(live) = live {
            live.observe(&id, thread.id(), &event, clock.now());
        }
        match event {
            EngineEvent::Started
            | EngineEvent::TextDelta { .. }
            | EngineEvent::ThinkingDelta { .. }
            | EngineEvent::Thinking { .. }
            | EngineEvent::ToolStarted { .. }
            | EngineEvent::ToolUpdate { .. } => {}
            EngineEvent::Subagents(_) => {}
            EngineEvent::Text {
                id: engine_id,
                text,
            } => {
                if text.trim().is_empty() {
                    continue;
                }
                // The entry takes the id the live block carried for this
                // message, so settling re-keys nothing.
                let entry_id = live::message_id(&engine_id, started).unwrap_or(new_id(clock)?);
                let at = clock.now();
                let entry = Entry::new(entry_id, at, Role::Captain, text)?
                    .with_route(route.clone())
                    .with_duration_ms(Some(at.millis().saturating_sub(started.millis())));
                store.append_entry(&id, thread.id(), &entry)?;
                answer = Some(entry);
            }
            EngineEvent::Tool {
                call,
                name,
                command,
                output,
                is_error,
                duration_ms,
                exit_code,
            } => {
                let part = Part::Tool {
                    call: call.clone(),
                    name: name.clone(),
                    command: command.clone(),
                    output: tail::lines(&output),
                    duration_ms,
                    exit_code,
                    status: Some(if is_error {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Ok
                    }),
                };
                let entry =
                    Entry::from_parts(new_id(clock)?, clock.now(), Role::Captain, vec![part])?;
                store.append_entry(&id, thread.id(), &entry)?;
            }
            EngineEvent::Ask(draft) => {
                let ask = Ask::new(
                    draft.id,
                    clock.now(),
                    draft.title,
                    draft.detail,
                    draft.options,
                )?;
                if mode.stop_on_ask() {
                    asks.push(ask);
                    stopped_on_ask = true;
                    break;
                }
                store.save_ask(&id, thread.id(), &ask)?;
                if !bot.is_root()
                    && let Some((parent_bot, parent_thread)) =
                        parent_conversation(store, &bot, thread.project())?
                {
                    record_child_question_to_parent(
                        store,
                        clock,
                        thread.id(),
                        &parent_bot,
                        &parent_thread,
                        &ask,
                    )?;
                }
                asks.push(ask);
            }
            EngineEvent::Settled => {
                cost = session.cost().ok().flatten();
                if let Some(report) = &cost {
                    store.save_cost(&id, thread.id(), report)?;
                }
                // The catch-up is rewritten where the turn settles: it is the
                // durable record of what changed, composed from facts only.
                catch_up(store, clock, id.as_str())?;
                if let Some(guard) = root_answer_guard.as_mut()
                    && let Some(staged) = guard.settle()
                {
                    let at = clock.now();
                    let entry_id =
                        derived_id("root-answer", &[id.as_str(), thread.id().as_str(), message.id().as_str()])?;
                    let entry = Entry::new(entry_id.clone(), at, Role::Captain, staged.summary)?
                        .with_route(route.clone())
                        .with_duration_ms(Some(at.millis().saturating_sub(started.millis())))
                        .with_root_answer(Some(staged.answer));
                    let stored = if store.append_entry_once(&id, thread.id(), &entry)? {
                        entry
                    } else {
                        store
                            .thread(&id, thread.id())?
                            .entry(&entry_id)
                            .cloned()
                            .unwrap_or(entry)
                    };
                    answer = Some(stored);
                }
                finished = true;
            }
            EngineEvent::Interrupted { reason } => {
                let entry = interrupted(store, clock, &id, &thread, &reason, route.as_ref(), started)?;
                answer = Some(entry);
                finished = true;
            }
            EngineEvent::Failed { message } => {
                let entry = interrupted(store, clock, &id, &thread, &message, route.as_ref(), started)?;
                answer = Some(entry);
                finished = true;
            }
        }
        refreshed(live, session.as_ref(), &id, thread.id(), &mut last_refresh);
    }

    if stopped_on_ask {
        session.park();
    }
    let answer = match answer {
        Some(answer) => answer,
        None if stopped_on_ask => {
            let at = clock.now();
            Entry::new(
                new_id(clock)?,
                at,
                Role::System,
                "the parent asked a question back",
            )?
            .with_duration_ms(Some(at.millis().saturating_sub(started.millis())))
        }
        None => interrupted(
            store,
            clock,
            &id,
            &thread,
            "the engine answered nothing",
            route.as_ref(),
            started,
        )?,
    };
    Ok(Turn {
        message,
        answer,
        asks,
        cost,
    })
}

/// Takes the engine's own state, no more often than [`LIVE_REFRESH`]. A session
/// that cannot report it costs the live read nothing.
fn refreshed(
    live: Option<&Live>,
    session: &dyn crate::ports::Session,
    bot: &Id,
    thread: &Id,
    last: &mut Option<Instant>,
) {
    let Some(live) = live else {
        return;
    };
    if let Some(at) = *last
        && at.elapsed() < LIVE_REFRESH
    {
        return;
    }
    *last = Some(Instant::now());
    if let Ok(state) = session.state() {
        live.refresh(bot, thread, state);
    }
}

/// Drops a turn's live entry when the turn is over, however it ended.
struct LiveEnd<'a> {
    live: &'a Live,
    bot: Id,
    thread: Id,
    started: Timestamp,
}

impl Drop for LiveEnd<'_> {
    fn drop(&mut self) {
        self.live.end(&self.bot, &self.thread, self.started);
    }
}

/// Holds one root person turn's staging open until settlement or any other
/// exit. Only settlement closes and takes the candidate; every other exit
/// discards it and parks the session so a delayed host callback cannot land in
/// the next turn.
struct RootAnswerTurnGuard {
    staging: Arc<RootAnswerStaging>,
    session: Arc<dyn crate::ports::Session>,
    thread: Id,
    generation: String,
    settled: bool,
}

impl RootAnswerTurnGuard {
    fn settle(&mut self) -> Option<StagedRootAnswer> {
        let staged = self.staging.close(&self.thread, &self.generation);
        self.settled = true;
        staged
    }
}

impl Drop for RootAnswerTurnGuard {
    fn drop(&mut self) {
        if !self.settled {
            self.staging.discard(&self.thread, &self.generation);
        }
        let _ = self.session.end_host_turn(&self.generation);
        if !self.settled {
            self.session.park();
        }
    }
}

/// Files the entry a turn leaves when it did not finish: the person is told the
/// turn was interrupted rather than left with silence.
fn interrupted(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot: &Id,
    thread: &Thread,
    why: &str,
    route: Option<&RouteRecord>,
    started: Timestamp,
) -> Result<Entry, UseCaseError> {
    let text = format!("this turn was interrupted: {why}");
    let at = clock.now();
    let entry = Entry::new(new_id(clock)?, at, Role::System, text)?
        .with_route(route.cloned())
        .with_duration_ms(Some(at.millis().saturating_sub(started.millis())));
    store.append_entry(bot, thread.id(), &entry)?;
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
    for named in store.threads()? {
        let bot = store.bot(&named.bot)?;
        let thread = store.thread(&named.bot, &named.thread)?;
        let waiting = matches!(
            thread.entries().last().map(Entry::role),
            Some(Role::Person | Role::Routine)
        );
        if !waiting {
            continue;
        }
        let why = match engine {
            Some(engine) => {
                match session_for(store, engine, &bot, thread.id())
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
                    Ok(_) => "the daemon stopped before the bot answered".to_string(),
                    Err(_) => {
                        "the daemon stopped before the bot answered, and the engine could not be reopened"
                            .to_string()
                    }
                }
            }
            None => "the daemon stopped before the bot answered".to_string(),
        };
        let entry = Entry::new(
            new_id(clock)?,
            clock.now(),
            Role::System,
            format!("this turn was interrupted: {why}"),
        )?;
        store.append_entry(&bot.id().clone(), thread.id(), &entry)?;
        filed += 1;
    }
    Ok(filed)
}

/// Answers an ask the engine is blocked on, and records the answer.
pub fn answer_ask(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    bot: &str,
    thread: &str,
    ask: &str,
    value: &str,
) -> Result<Ask, UseCaseError> {
    let bot_id = Id::parse(bot)?;
    let thread_id = Id::parse(thread)?;
    let ask_id = Id::parse(ask)?;
    if value == "Accept"
        && let Some(decided) =
            decide_proposal(store, &bot_id, &thread_id, &ask_id, true, clock.now())?
    {
        return Ok(decided);
    }
    if store
        .proposals(&bot_id)?
        .iter()
        .any(|proposal| proposal.ask() == &ask_id)
    {
        return Err(StoreError::Invalid {
            what: "proposal",
            why: "answer must be Accept or decline".into(),
        }
        .into());
    }
    let mut stored = store.ask(&bot_id, &thread_id, &ask_id)?;
    stored.answer(value, clock.now())?;
    let value = stored
        .resolution()
        .answer()
        .expect("an answered ask carries its answer")
        .to_string();
    if !is_status_ask(&stored) {
        let session = session_for(store, engine, &store.bot(&bot_id)?, &thread_id)?;
        session.answer(stored.id(), &value)?;
    }
    store.save_ask(&bot_id, &thread_id, &stored)?;
    Ok(stored)
}

/// Turns an ask down: the engine does not run what it asked about.
pub fn decline_ask(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    bot: &str,
    thread: &str,
    ask: &str,
) -> Result<Ask, UseCaseError> {
    let bot_id = Id::parse(bot)?;
    let thread_id = Id::parse(thread)?;
    let ask_id = Id::parse(ask)?;
    if let Some(decided) =
        decide_proposal(store, &bot_id, &thread_id, &ask_id, false, clock.now())?
    {
        return Ok(decided);
    }
    let mut stored = store.ask(&bot_id, &thread_id, &ask_id)?;
    stored.decline(clock.now())?;
    if !is_status_ask(&stored) {
        let session = session_for(store, engine, &store.bot(&bot_id)?, &thread_id)?;
        session.decline(stored.id())?;
    }
    store.save_ask(&bot_id, &thread_id, &stored)?;
    Ok(stored)
}

fn is_status_ask(ask: &Ask) -> bool {
    ask.id().as_str().starts_with("home-issue-")
        || ask.id().as_str().starts_with("child-escalation-")
        || ask
            .detail()
            .is_some_and(|detail| detail.lines().any(|line| line.starts_with("watch:")))
}

/// The session a thread already speaks through, without prompting it.
fn session_for(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    bot: &Bot,
    thread: &Id,
) -> Result<std::sync::Arc<dyn crate::ports::Session>, UseCaseError> {
    let thread = store.thread(bot.id(), thread)?;
    let project = match thread.project() {
        Some(project) => Some(store.project(project)?),
        None => None,
    };
    let rules = turn_rules(store, bot, project.as_ref())?;
    let prompt = prompt::prompt(&rules, &thread);
    let route = thread.entries().iter().rev().find_map(|entry| entry.route());
    let model = route.and_then(|route| route.model());
    let engine_kind = route
        .and_then(|route| route.engine())
        .and_then(EngineKind::parse);
    Ok(engine.open(&SessionRequest {
        bot,
        project: project.as_ref(),
        thread: &thread,
        prompt: &prompt,
        model,
        engine: engine_kind,
    })?)
}

/// An ask still waiting for the person, with where it lives.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenAsk {
    pub bot: Id,
    pub project: Option<Id>,
    pub thread: Id,
    pub ask: Ask,
}

/// Every person-addressed ask still waiting, across the root conversation.
/// An ask filed in a child bot's conversation is addressed to its parent, not
/// the person: it reaches this list only after the parent cannot resolve it
/// and the daemon files an escalation ask in the root thread.
pub fn open_asks(store: &dyn ProjectStore) -> Result<Vec<OpenAsk>, UseCaseError> {
    let mut open = Vec::new();
    for named in store.threads()? {
        if !store.bot(&named.bot)?.is_root() {
            continue;
        }
        for ask in store.asks(&named.bot, &named.thread)? {
            if ask.resolution().is_open() {
                open.push(OpenAsk {
                    bot: named.bot.clone(),
                    project: named.project.clone(),
                    thread: named.thread.clone(),
                    ask,
                });
            }
        }
    }
    open.sort_by_key(|item| item.ask.at());
    Ok(open)
}

/// Who an ask in a bot's inbox is addressed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxAudience {
    /// A root-owned ask is addressed to the person.
    Person,
    /// A child-owned ask is addressed to its parent bot, not the person.
    Parent,
}

impl InboxAudience {
    pub fn as_str(self) -> &'static str {
        match self {
            InboxAudience::Person => "person",
            InboxAudience::Parent => "parent",
        }
    }
}

/// One open ask in a bot's inbox, with the thread and project that own it.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxAsk {
    pub bot: Id,
    pub thread: Id,
    pub project: Option<Id>,
    pub ask: Ask,
    pub audience: InboxAudience,
    /// Whether the person may answer this row. Child-owned asks are not
    /// person-answerable in this projection: they belong to the parent bot.
    pub actionable: bool,
}

/// One settled dispatch in a bot's inbox: its typed result, evidence and
/// recorded draft details, paired with the exact content revision observed.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxCompletion {
    pub bot: Id,
    pub dispatch: Dispatch,
    pub revision: u64,
}

/// A bot's inbox: every open ask on the bot's own threads, across projects,
/// plus every settled dispatch the person has not yet acknowledged at its
/// current content revision.
#[derive(Debug, Clone, PartialEq)]
pub struct BotInbox {
    pub bot: Bot,
    pub asks: Vec<InboxAsk>,
    pub completions: Vec<InboxCompletion>,
}

/// Reads one bot's inbox from persisted asks and settled dispatches. Only open
/// asks and unacknowledged revisions of settled dispatches owned by this bot
/// are included; asks are oldest first and completions newest first with stable
/// tie-breaks. Nothing is written.
pub fn bot_inbox(store: &dyn ProjectStore, bot_id: &str) -> Result<BotInbox, UseCaseError> {
    let bot = bot(store, bot_id)?;
    let root = bot.is_root();
    let mut asks = Vec::new();
    for named in store.threads()? {
        if &named.bot != bot.id() {
            continue;
        }
        for ask in store.asks(&named.bot, &named.thread)? {
            if !ask.resolution().is_open() {
                continue;
            }
            asks.push(InboxAsk {
                bot: named.bot.clone(),
                thread: named.thread.clone(),
                project: named.project.clone(),
                ask,
                audience: if root {
                    InboxAudience::Person
                } else {
                    InboxAudience::Parent
                },
                actionable: root,
            });
        }
    }
    asks.sort_by(|a, b| {
        a.ask
            .at()
            .cmp(&b.ask.at())
            .then_with(|| a.thread.as_str().cmp(b.thread.as_str()))
            .then_with(|| a.ask.id().as_str().cmp(b.ask.id().as_str()))
    });
    let acknowledged = store.dispatch_acknowledgements(bot.id())?;
    let mut completions = Vec::new();
    for dispatch in store.dispatches()? {
        if dispatch.bot() != bot.id() || dispatch.state() != DispatchState::Settled {
            continue;
        }
        let hidden = acknowledged.iter().any(|ack| {
            ack.bot() == bot.id()
                && ack.dispatch() == dispatch.id()
                && ack.revision() == dispatch.revision()
        });
        if hidden {
            continue;
        }
        completions.push(InboxCompletion {
            bot: dispatch.bot().clone(),
            revision: dispatch.revision(),
            dispatch,
        });
    }
    completions.sort_by(|a, b| {
        b.dispatch
            .at()
            .cmp(&a.dispatch.at())
            .then_with(|| a.dispatch.id().cmp(b.dispatch.id()))
    });
    Ok(BotInbox {
        bot,
        asks,
        completions,
    })
}

/// What acknowledging a completion did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcknowledgedCompletion {
    /// The acknowledgement record was written.
    Acknowledged(DispatchAcknowledgement),
    /// This exact revision was already acknowledged; the stored record stands.
    AlreadyAcknowledged(DispatchAcknowledgement),
    /// The completion moved to another revision; nothing was written.
    Stale { current_revision: u64 },
    /// The dispatch is not settled; there is no completion to acknowledge.
    NotSettled { state: DispatchState },
}

/// Records the person's explicit acknowledgement of one observed completion
/// revision for a dispatch owned by `bot_id`. Only the acknowledgement record is
/// written: dispatch, issue, pull request, asks/questions and landing state stay
/// untouched.
pub fn acknowledge_completion(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot_id: &str,
    dispatch_id: &str,
    revision: u64,
) -> Result<AcknowledgedCompletion, UseCaseError> {
    let bot = bot(store, bot_id)?;
    let dispatch = Id::parse(dispatch_id)?;
    let acknowledgement = DispatchAcknowledgement::new(
        bot.id().clone(),
        dispatch,
        revision,
        clock.now(),
    );
    match store.acknowledge_dispatch(&acknowledgement)? {
        AcknowledgeOutcome::Recorded(record) => {
            Ok(AcknowledgedCompletion::Acknowledged(record))
        }
        AcknowledgeOutcome::AlreadyAcknowledged(record) => {
            Ok(AcknowledgedCompletion::AlreadyAcknowledged(record))
        }
        AcknowledgeOutcome::Stale { current_revision } => {
            Ok(AcknowledgedCompletion::Stale { current_revision })
        }
        AcknowledgeOutcome::NotSettled { state } => {
            Ok(AcknowledgedCompletion::NotSettled { state })
        }
    }
}

/// A project's asks, ready for the person: what is blocking first, then what was
/// recently settled.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectAsks {
    /// Still open, longest wait first: the thing the bot is blocked on leads.
    pub open: Vec<OpenAsk>,
    /// Settled, most recent first, at most [`RECENT_ASKS`] of them.
    pub resolved: Vec<OpenAsk>,
}

/// Every ask one project raised, open first.
pub fn project_asks(store: &dyn ProjectStore, project: &str) -> Result<ProjectAsks, UseCaseError> {
    let id = Id::parse(project)?;
    let mut asks = ProjectAsks::default();
    for entry in store.roster(&id)? {
        for ask in store.asks(&entry.bot, &entry.thread)? {
            let item = OpenAsk {
                bot: entry.bot.clone(),
                project: Some(id.clone()),
                thread: entry.thread.clone(),
                ask,
            };
            if item.ask.resolution().is_open() {
                asks.open.push(item);
            } else {
                asks.resolved.push(item);
            }
        }
    }
    asks.open.sort_by_key(|item| item.ask.at());
    asks.resolved
        .sort_by_key(|item| std::cmp::Reverse(item.ask.at()));
    asks.resolved.truncate(RECENT_ASKS);
    Ok(asks)
}

/// Where an ask lives: the bot and thread that raised it. Answering is given the
/// ask, not the thread, and goes through the same path the command line takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskOwner {
    pub bot: Id,
    pub project: Option<Id>,
    pub thread: Id,
}

/// The owner of an ask on one project.
pub fn ask_thread(
    store: &dyn ProjectStore,
    project: &str,
    ask: &str,
) -> Result<AskOwner, UseCaseError> {
    let id = Id::parse(project)?;
    let ask_id = Id::parse(ask)?;
    for entry in store.roster(&id)? {
        let found = store
            .asks(&entry.bot, &entry.thread)?
            .iter()
            .any(|known| known.id() == &ask_id);
        if found {
            return Ok(AskOwner {
                bot: entry.bot,
                project: Some(id),
                thread: entry.thread,
            });
        }
    }
    Err(StoreError::NotFound {
        kind: "ask",
        id: ask.to_string(),
    }
    .into())
}

/// The owner of an ask anywhere: the answer route needs no project in its URL,
/// because an ask already names its own thread.
pub fn ask_owner(store: &dyn ProjectStore, ask: &str) -> Result<AskOwner, UseCaseError> {
    let ask_id = Id::parse(ask)?;
    for named in store.threads()? {
        let found = store
            .asks(&named.bot, &named.thread)?
            .iter()
            .any(|known| known.id() == &ask_id);
        if found {
            return Ok(AskOwner {
                bot: named.bot,
                project: named.project,
                thread: named.thread,
            });
        }
    }
    Err(StoreError::NotFound {
        kind: "ask",
        id: ask.to_string(),
    }
    .into())
}

/// One thread as a live read names it.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveThread {
    pub bot: Id,
    pub thread: Id,
    pub status: Activity,
    /// Asks this thread is blocked on.
    pub open_asks: usize,
    /// Entries landed since the person last saw the thread.
    pub unread: ThreadUnread,
    pub view: LiveView,
    pub works: Vec<LiveView>,
}

/// One bot's status, rolled up from its threads.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveBot {
    pub bot: Id,
    pub status: Activity,
    pub open_asks: usize,
}

/// Everything the window needs to draw what is happening right now: one
/// projection of the engine, plus the two durable facts it is read against
/// (which threads exist, which asks are open).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveProject {
    pub project: Id,
    pub bots: Vec<LiveBot>,
    pub threads: Vec<LiveThread>,
}

/// The project's live view. A thread with no turn in flight reads as settled and
/// empty rather than missing or failing, so one poll can draw the whole rail.
pub fn live_project(
    store: &dyn ProjectStore,
    live: &Live,
    project: &str,
) -> Result<LiveProject, UseCaseError> {
    let id = Id::parse(project)?;
    let mut threads: Vec<LiveThread> = Vec::new();
    let mut bots: Vec<LiveBot> = Vec::new();
    for entry in store.roster(&id)? {
        let open_asks = store
            .asks(&entry.bot, &entry.thread)?
            .iter()
            .filter(|ask| ask.resolution().is_open())
            .count();
        let unread = store.thread_unread(&entry.bot, &entry.thread)?;
        let view = live.view(&entry.bot, &entry.thread);
        let status = crate::live::activity(&view, open_asks);
        match bots.iter_mut().find(|known| known.bot == entry.bot) {
            Some(bot) => {
                bot.status = bot.status.worst(status);
                bot.open_asks += open_asks;
            }
            None => bots.push(LiveBot {
                bot: entry.bot.clone(),
                status,
                open_asks,
            }),
        }
        threads.push(LiveThread {
            works: live.views(&entry.bot, &entry.thread),
            bot: entry.bot,
            thread: entry.thread,
            status,
            open_asks,
            unread,
            view,
        });
    }
    Ok(LiveProject {
        project: id,
        bots,
        threads,
    })
}

/// One stored thread's live projection, whether or not it belongs to a project.
pub fn live_thread(
    store: &dyn ProjectStore,
    live: &Live,
    bot: &str,
    thread: &str,
) -> Result<LiveThread, UseCaseError> {
    let found = store.thread(&Id::parse(bot)?, &Id::parse(thread)?)?;
    let open_asks = store
        .asks(found.bot(), found.id())?
        .iter()
        .filter(|ask| ask.resolution().is_open())
        .count();
    let view = live.view(found.bot(), found.id());
    let unread = ThreadUnread {
        seen: found.seen(),
        unread_count: found.unread_count(),
    };
    Ok(LiveThread {
        works: live.views(found.bot(), found.id()),
        bot: found.bot().clone(),
        thread: found.id().clone(),
        status: crate::live::activity(&view, open_asks),
        open_asks,
        unread,
        view,
    })
}

/// The transcript row that holds one tool call's output.
///
/// Once a turn settles the live projection is gone, so a fetch of a call's
/// output is answered with where it now lives rather than with the output: the
/// store is the only truth after the settle.
pub fn tool_entry(
    store: &dyn ProjectStore,
    bot: &str,
    thread: &str,
    call: &str,
) -> Result<Option<Id>, UseCaseError> {
    let bot = Id::parse(bot)?;
    let thread = Id::parse(thread)?;
    let found = store.thread(&bot, &thread).map_err(|error| match error {
        StoreError::NotFound { .. } => StoreError::NotFound {
            kind: "thread",
            id: thread.as_str().to_string(),
        },
        other => other,
    })?;
    Ok(found.entries().iter().find_map(|entry| {
        entry
            .parts()
            .iter()
            .any(|part| matches!(part, Part::Tool { call: named, .. } if named == call))
            .then(|| entry.id().clone())
    }))
}

/// Every ask a thread raised, oldest first.
pub fn asks(store: &dyn ProjectStore, bot: &str, thread: &str) -> Result<Vec<Ask>, UseCaseError> {
    Ok(store.asks(&Id::parse(bot)?, &Id::parse(thread)?)?)
}

/// What the engine last reported this thread cost.
pub fn cost(
    store: &dyn ProjectStore,
    bot: &str,
    thread: &str,
) -> Result<Option<Cost>, UseCaseError> {
    Ok(store.cost(&Id::parse(bot)?, &Id::parse(thread)?)?)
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

/// A routine waking its project's bot: the transcript entry it left, and the
/// routine as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct Fired {
    pub project: Id,
    pub routine: Routine,
    pub entry: Entry,
}

/// The thread a project's routines wake: the default bot's oldest thread here.
fn default_thread(store: &dyn ProjectStore, project: &Project) -> Result<Option<Id>, UseCaseError> {
    Ok(store
        .roster(project.id())?
        .into_iter()
        .find(|entry| &entry.bot == project.default_bot())
        .map(|entry| entry.thread))
}

/// Wakes every project whose routine has come due, across every project.
///
/// A wake-up is a transcript entry, not a model call: the bot answers it on its
/// next turn. The run is recorded before the entry is visible, so a daemon that
/// stops between the two cannot wake the same routine twice on the restart.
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
            let Some(thread) = default_thread(store, &project)? else {
                continue;
            };
            let entry = Entry::new(new_id(clock)?, now, Role::Routine, routine.prompt())?;
            let mut fired_routine = routine.clone();
            fired_routine.fired(now);
            store.save_routine(project.id(), &fired_routine)?;
            store.append_entry(project.default_bot(), &thread, &entry)?;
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

/// Every issue across every project, oldest first, each with the project that
/// holds it.
pub fn all_issues(store: &dyn ProjectStore) -> Result<Vec<(Id, Issue)>, UseCaseError> {
    let mut out = Vec::new();
    for project in store.projects()? {
        for issue in store.issues(project.id())? {
            out.push((project.id().clone(), issue));
        }
    }
    out.sort_by(|(left_project, left), (right_project, right)| {
        left.id()
            .cmp(right.id())
            .then_with(|| left_project.cmp(right_project))
    });
    Ok(out)
}

/// Every issue filed by one bot, across every project, oldest first.
pub fn issues_for_bot(
    store: &dyn ProjectStore,
    bot: &str,
) -> Result<Vec<(Id, Issue)>, UseCaseError> {
    let bot = Id::parse(bot)?;
    Ok(all_issues(store)?
        .into_iter()
        .filter(|(_, issue)| issue.captain() == &bot)
        .collect())
}

pub fn issue(store: &dyn ProjectStore, project: &str, issue: &str) -> Result<Issue, UseCaseError> {
    Ok(store.issue(&Id::parse(project)?, &Id::parse(issue)?)?)
}

/// Everything a create can carry besides its project and filing bot.
#[derive(Debug, Clone)]
pub struct NewIssue {
    pub title: String,
    pub description: String,
    pub status: IssueStatus,
    pub external_ticket: Option<String>,
    pub priority: Option<IssuePriority>,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    pub pull_request: Option<String>,
    pub dispatch: Option<String>,
    pub thread: Option<String>,
}

impl NewIssue {
    pub fn new(title: impl Into<String>, description: impl Into<String>) -> NewIssue {
        NewIssue {
            title: title.into(),
            description: description.into(),
            status: IssueStatus::Todo,
            external_ticket: None,
            priority: None,
            labels: Vec::new(),
            assignee: None,
            pull_request: None,
            dispatch: None,
            thread: None,
        }
    }
}

/// A partial edit. The outer `None` means "leave this alone"; `Some(None)`
/// clears a nullable field.
#[derive(Debug, Clone, Default)]
pub struct IssueChanges {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<IssueStatus>,
    pub external_ticket: Option<Option<String>>,
    pub priority: Option<Option<IssuePriority>>,
    pub labels: Option<Vec<String>>,
    pub assignee: Option<Option<String>>,
    pub pull_request: Option<Option<String>>,
    pub dispatch: Option<Option<String>>,
    pub thread: Option<Option<String>>,
}

/// An issue is filed by a bot that may act in the project, and starts in Todo.
pub fn create_issue(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    bot: &str,
    title: &str,
    body: &str,
) -> Result<Issue, UseCaseError> {
    file_issue(store, clock, project, bot, title, body, IssueStatus::Todo)
}

/// Files an issue with a title, a description, and a state. The bot that files
/// it must be allowed in the project. The assignee starts empty.
pub fn file_issue(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    bot: &str,
    title: &str,
    description: &str,
    status: IssueStatus,
) -> Result<Issue, UseCaseError> {
    let mut new = NewIssue::new(title, description);
    new.status = status;
    file_issue_with(store, clock, project, bot, new)
}

/// Files an issue with every field the domain can carry. The bot that files it
/// must be allowed in the project; every link is resolved before anything is
/// stored, so a bad link leaves no issue behind.
pub fn file_issue_with(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    bot: &str,
    new: NewIssue,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let bot_id = Id::parse(bot)?;
    let stored = store.project(&project_id)?;
    let record = store.bot(&bot_id)?;
    if !record.may_act_in(&stored) {
        return Err(StoreError::NotFound {
            kind: "bot",
            id: bot_id.to_string(),
        }
        .into());
    }
    let mut issue = Issue::new(new_id(clock)?, bot_id, &new.title, &new.description)?;
    issue.set_status(new.status, clock.now());
    issue.set_external_ticket(new.external_ticket);
    issue.set_priority(new.priority);
    issue.set_labels(new.labels);
    if let Some(assignee) = nonempty(new.assignee.as_deref()) {
        let assignee = may_act_in(store, &stored, assignee)?;
        issue.set_assignee(Some(assignee));
    }
    if let Some(url) = nonempty(new.pull_request.as_deref()) {
        issue.link_pull_request(url)?;
    }
    if let Some(dispatch) = nonempty(new.dispatch.as_deref()) {
        let dispatch = linked_dispatch(store, &project_id, dispatch)?;
        issue.set_dispatch(Some(dispatch));
    }
    if let Some(thread) = nonempty(new.thread.as_deref()) {
        let thread = linked_thread(store, thread)?;
        issue.set_thread(Some(thread));
    }
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Edits an issue in place. Only the named fields change; validation happens
/// before the single save, so a refused edit changes nothing.
pub fn update_issue(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    issue: &str,
    changes: &IssueChanges,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let stored = store.project(&project_id)?;
    let mut found = store.issue(&project_id, &Id::parse(issue)?)?;
    if let Some(title) = &changes.title {
        found.set_title(title)?;
    }
    if let Some(description) = &changes.description {
        found.set_description(description);
    }
    if let Some(status) = changes.status {
        found.set_status(status, clock.now());
    }
    if let Some(ticket) = &changes.external_ticket {
        found.set_external_ticket(ticket.clone());
    }
    if let Some(priority) = changes.priority {
        found.set_priority(priority);
    }
    if let Some(labels) = &changes.labels {
        found.set_labels(labels.clone());
    }
    if let Some(assignee) = &changes.assignee {
        match nonempty(assignee.as_deref()) {
            Some(bot) => {
                let bot = may_act_in(store, &stored, bot)?;
                found.set_assignee(Some(bot));
            }
            None => found.set_assignee(None),
        }
    }
    if let Some(pull) = &changes.pull_request {
        match nonempty(pull.as_deref()) {
            Some(url) => found.link_pull_request(url)?,
            None => found.clear_pull_request(),
        }
    }
    if let Some(dispatch) = &changes.dispatch {
        match nonempty(dispatch.as_deref()) {
            Some(id) => {
                let id = linked_dispatch(store, &project_id, id)?;
                found.set_dispatch(Some(id));
            }
            None => found.set_dispatch(None),
        }
    }
    if let Some(thread) = &changes.thread {
        match nonempty(thread.as_deref()) {
            Some(id) => {
                let id = linked_thread(store, id)?;
                found.set_thread(Some(id));
            }
            None => found.set_thread(None),
        }
    }
    store.save_issue(&project_id, &found)?;
    Ok(found)
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn may_act_in(
    store: &dyn ProjectStore,
    project: &Project,
    bot: &str,
) -> Result<Id, UseCaseError> {
    let bot_id = Id::parse(bot)?;
    let record = store.bot(&bot_id)?;
    if !record.may_act_in(project) {
        return Err(StoreError::NotFound {
            kind: "bot",
            id: bot_id.to_string(),
        }
        .into());
    }
    Ok(bot_id)
}

fn linked_dispatch(
    store: &dyn ProjectStore,
    project: &Id,
    dispatch: &str,
) -> Result<Id, UseCaseError> {
    let id = Id::parse(dispatch)?;
    let record = store.dispatch(&id)?;
    if record.project() != Some(project) {
        return Err(DomainError::Invalid(format!(
            "dispatch {id} is not in project {project}"
        ))
        .into());
    }
    Ok(id)
}

fn linked_thread(store: &dyn ProjectStore, thread: &str) -> Result<Id, UseCaseError> {
    let id = Id::parse(thread)?;
    if !store.threads()?.iter().any(|named| named.thread == id) {
        return Err(StoreError::NotFound {
            kind: "thread",
            id: id.to_string(),
        }
        .into());
    }
    Ok(id)
}

/// The root bot's id when `thread` is a thread owned by the root bot. Root-only
/// host tools call this with the thread bound from the session, never a
/// model-supplied id.
pub fn require_root_thread(store: &dyn ProjectStore, thread: &str) -> Result<Id, UseCaseError> {
    let root = store
        .bots()?
        .into_iter()
        .find(Bot::is_root)
        .ok_or_else(|| StoreError::Failed("root bot missing".into()))?;
    let thread_id = Id::parse(thread)?;
    store.thread(root.id(), &thread_id)?;
    Ok(root.id().clone())
}

/// Files an issue from the root bot's own thread. A project bot's turn cannot
/// file through this path; it uses [`file_issue`] with its own id.
pub fn file_issue_from_root(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    thread: &str,
    project: &str,
    title: &str,
    description: &str,
    status: &str,
) -> Result<Issue, UseCaseError> {
    let root = require_root_thread(store, thread)?;
    file_issue(
        store,
        clock,
        project,
        root.as_str(),
        title,
        description,
        IssueStatus::parse(status)?,
    )
}

/// Appends what a bot did. The author is a bot id; a person cannot comment.
pub fn comment_on_issue(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    issue: &str,
    bot: &str,
    body: &str,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let bot_id = Id::parse(bot)?;
    let stored = store.project(&project_id)?;
    let record = store.bot(&bot_id)?;
    if !record.may_act_in(&stored) {
        return Err(StoreError::NotFound {
            kind: "bot",
            id: bot_id.to_string(),
        }
        .into());
    }
    let mut issue = store.issue(&project_id, &Id::parse(issue)?)?;
    let comment = IssueComment::new(new_id(clock)?, bot_id, clock.now(), body)?;
    issue.comment(comment)?;
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Appends a comment as the bot that owns the thread. There is no person field.
pub fn comment_from_thread(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    thread: &str,
    project: &str,
    issue: &str,
    body: &str,
) -> Result<Issue, UseCaseError> {
    let thread_id = Id::parse(thread)?;
    let owner = store
        .threads()?
        .into_iter()
        .find(|named| named.thread == thread_id)
        .ok_or_else(|| StoreError::NotFound {
            kind: "thread",
            id: thread_id.to_string(),
        })?;
    comment_on_issue(store, clock, project, issue, owner.bot.as_str(), body)
}

/// Stores a ticket key on the issue. Nothing is called.
pub fn set_external_ticket(
    store: &dyn ProjectStore,
    project: &str,
    issue: &str,
    ticket: Option<&str>,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut issue = store.issue(&project_id, &Id::parse(issue)?)?;
    issue.set_external_ticket(ticket.map(str::to_string));
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Stores the pull request URL on the issue. The dispatch keeps the issue id;
/// this is the other side of that link, for a later slice to fill.
pub fn link_issue_pull_request(
    store: &dyn ProjectStore,
    project: &str,
    issue: &str,
    url: &str,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut issue = store.issue(&project_id, &Id::parse(issue)?)?;
    issue.link_pull_request(url)?;
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Moves an issue between Todo, In progress and Done. Entering Done stamps the
/// completion time from the injected clock; leaving Done clears it.
pub fn set_issue_status(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &str,
    issue: &str,
    status: IssueStatus,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let mut issue = store.issue(&project_id, &Id::parse(issue)?)?;
    issue.set_status(status, clock.now());
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Assigns an issue to a bot that may act in its project. Nothing else about
/// the issue changes.
pub fn assign_issue(
    store: &dyn ProjectStore,
    project: &str,
    issue: &str,
    bot: &str,
) -> Result<Issue, UseCaseError> {
    let project_id = Id::parse(project)?;
    let bot_id = Id::parse(bot)?;
    let stored = store.project(&project_id)?;
    let record = store.bot(&bot_id)?;
    if !record.may_act_in(&stored) {
        return Err(StoreError::NotFound {
            kind: "bot",
            id: bot_id.to_string(),
        }
        .into());
    }
    let mut issue = store.issue(&project_id, &Id::parse(issue)?)?;
    issue.assign(bot_id);
    store.save_issue(&project_id, &issue)?;
    Ok(issue)
}

/// Default dispatch wall-clock budget passed to omp as `task.maxRuntimeMs`.
pub const DISPATCH_BUDGET: Duration = Duration::from_secs(30 * 60);

/// How long a dispatch may run before the daemon stops it. The daemon gives the
/// engine budget a short grace so the engine's own stop and retained work report first.
pub const DISPATCH_TIMEOUT: Duration = Duration::from_secs(30 * 60 + 30);

/// How long one dispatch event wait lasts: short enough to notice a cancellation
/// written to the store, long enough to cost nothing.
const DISPATCH_TICK: Duration = Duration::from_secs(1);

/// What filing a dispatch produced: its record, and the handle the daemon keeps
/// to steer or cancel the work. The handle is `None` when the engine refused to
/// start it, in which case the record is already failed and says why.
pub struct Created {
    pub dispatch: Dispatch,
    pub run: Option<Arc<dyn DispatchRun>>,
}

/// What routing one dispatch needs: the policy read from `[route]`, the rules
/// router, the quota provider and the probed engine kinds with their configured
/// models.
pub struct DispatchRouting<'a> {
    pub clock: &'a dyn Clock,
    pub router: &'a dyn Router,
    pub policy: &'a RoutePolicy,
    pub quota: &'a dyn QuotaProvider,
    pub jev: &'a dyn SystemOne,
    pub engines: &'a [EngineCandidate],
}

/// What routing a thread turn or a preview needs: the policy read from
/// [route], the rules router, the quota provider and the probed engines.
pub struct SessionRouting {
    pub policy: RoutePolicy,
    pub router: Arc<dyn Router>,
    pub quota: Arc<dyn QuotaProvider>,
    pub jev: Arc<dyn SystemOne>,
    pub engines: Vec<EngineCandidate>,
}

/// What the preview endpoint explains: the decision, every configured
/// candidate with its notes, every engine kind candidate, and the budget
/// reading used (or why it failed).
pub struct RoutePreview {
    pub enabled: bool,
    pub work: WorkClass,
    pub engine_kind: EngineKind,
    /// The final decision (rules, or Jev when it refined the rules shortlist).
    pub decision: RouteDecision,
    /// What the deterministic rules decided before any Jev refinement.
    pub rules: RouteDecision,
    /// What the Jev backend did, when `backend = "jev"`.
    pub jev: Option<JevTrace>,
    pub candidates: Vec<CandidateAssessment>,
    pub engines: Vec<EngineAssessment>,
    pub budget: Option<Budget>,
    pub budget_error: Option<BudgetError>,
}

/// Decides one route under the inactive-backend guard, the quota read and the
/// rules router. Disabled policies are handled by the callers.
#[allow(clippy::too_many_arguments)]
fn decide_request(
    policy: &RoutePolicy,
    router: &dyn Router,
    quota: &dyn QuotaProvider,
    jev: &dyn SystemOne,
    engines: &[EngineCandidate],
    locked_engine: Option<EngineKind>,
    work: WorkClass,
    instruction: &str,
    context_tokens: Option<u32>,
    previous: Option<&RouteRecord>,
    now: monkey_domain::Timestamp,
) -> RouteDecision {
    if !policy.backend_valid {
        return RouteDecision::leave_default(
            "backend_unavailable: [route] backend is not implemented in this build; left to the engine default",
            "backend_unavailable",
        );
    }
    let data = snapshots();
    let prices = data.prices.with_overrides(&policy.price_overrides);
    let (budget, budget_error) = if policy.mode == RouteMode::Subscription {
        match quota.read_quotas() {
            Ok(budget) => (Some(budget), None),
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let request = RouteRequest {
        work,
        instruction,
        context_tokens,
        needs: WorkNeeds::default(),
        engines: engines.to_vec(),
        budget: budget.as_ref(),
        budget_error: budget_error.as_ref(),
        reserve_pct: policy.reserve_pct,
        spend_down_hours: policy.spend_down_hours,
        now,
        previous,
        mode: policy.mode,
        prices: &prices,
        abilities: &data.abilities,
        ability_floor: policy.ability_floor,
        locked_engine,
    };
    if policy.backend == RouteBackend::Rules {
        router.route(&request)
    } else {
        evaluate_with_jev(&request, &policy.jev, jev).decision
    }
}

fn decision_record(decision: RouteDecision) -> RouteRecord {
    let (abilities_version, prices_version) = crate::data::snapshot_versions();
    let record = decision.into_record().unwrap_or_else(|error| {
        RouteRecord::new(
            None,
            format!("route_failed: {error}"),
            RouteBackend::Rules,
            Some("route_failed".to_string()),
        )
        .expect("a route failure record always has a reason")
    });
    record.with_snapshot_versions(abilities_version, prices_version)
}

/// Routes one queued dispatch before the engine is spawned, recording the
/// decision on the dispatch and persisting it so a failed spawn still shows why.
/// A disabled policy is a no-op; every provider or configuration problem
/// degrades to the engine default with a recorded reason.
pub fn route_dispatch(
    store: &dyn ProjectStore,
    dispatch: &mut Dispatch,
    routing: &DispatchRouting<'_>,
) -> Result<(), UseCaseError> {
    let policy = routing.policy;
    if !policy.enabled {
        return Ok(());
    }
    let decision = decide_request(
        policy,
        routing.router,
        routing.quota,
        routing.jev,
        routing.engines,
        None,
        WorkClass::Dispatch,
        dispatch.assignment(),
        None,
        None,
        routing.clock.now(),
    );
    dispatch.record_route(decision_record(decision))?;
    *dispatch = store.save_dispatch(dispatch)?;
    Ok(())
}

/// The thread's route on a session (re)open: the last recorded route is the
/// sticky previous target, the latest user instruction is the excerpt and the
/// transcript gives a context-size hint. An existing thread is locked to its
/// engine kind because its session and native resume history live there; only
/// a new (empty) thread may select another kind. A disabled policy records
/// nothing.
pub fn route_thread_session(
    thread: &Thread,
    instruction: &str,
    routing: &SessionRouting,
    clock: &dyn Clock,
) -> Result<Option<RouteRecord>, UseCaseError> {
    if !routing.policy.enabled {
        return Ok(None);
    }
    let previous = thread.entries().iter().rev().find_map(|entry| entry.route());
    let locked_engine = if thread.entries().is_empty() {
        None
    } else {
        Some(
            previous
                .and_then(|route| route.engine())
                .and_then(EngineKind::parse)
                .unwrap_or_else(|| {
                    routing
                        .engines
                        .iter()
                        .find(|engine| engine.configured_default)
                        .map(|engine| engine.kind)
                        .unwrap_or(EngineKind::Omp)
                }),
        )
    };
    let context_tokens = Some(estimate_context_tokens(thread, instruction));
    let decision = decide_request(
        &routing.policy,
        &*routing.router,
        &*routing.quota,
        &*routing.jev,
        &routing.engines,
        locked_engine,
        WorkClass::ConversationTurn,
        instruction,
        context_tokens,
        previous,
        clock.now(),
    );
    Ok(Some(decision_record(decision)))
}

/// Explains what the rules would decide for a previewed request without
/// opening a session or dispatch. Rules mode reads the quota provider; an
/// unsupported backend or mode degrades like real routing without a quota read.
/// The preview's engine kind is treated as the configured default so a client
/// can ask "what would routing do on this kind"; all probed kinds are still
/// evaluated as cross-kind candidates.
pub fn preview_route(
    routing: &SessionRouting,
    clock: &dyn Clock,
    work: WorkClass,
    instruction: &str,
    context_tokens: Option<u32>,
    engine_kind: EngineKind,
    needs: WorkNeeds,
) -> RoutePreview {
    let policy = &routing.policy;
    let statuses: Vec<(EngineKind, EngineStatus)> = routing
        .engines
        .iter()
        .map(|engine| (engine.kind, engine.status))
        .collect();
    let engines = build_engines(policy, engine_kind, |kind| {
        statuses
            .iter()
            .find(|(probed, _)| *probed == kind)
            .map(|(_, status)| *status)
            .unwrap_or(EngineStatus::Unchecked)
    });
    let data = snapshots();
    let prices = data.prices.with_overrides(&policy.price_overrides);
    if !policy.backend_valid {
        let request = RouteRequest {
            work,
            instruction,
            context_tokens,
            needs,
            engines: engines.clone(),
            budget: None,
            budget_error: None,
            reserve_pct: policy.reserve_pct,
            spend_down_hours: policy.spend_down_hours,
            now: clock.now(),
            previous: None,
            mode: policy.mode,
            prices: &prices,
            abilities: &data.abilities,
            ability_floor: policy.ability_floor,
            locked_engine: None,
        };
        let candidates = assess_candidates(&request);
        let mut engine_assessments = assess_engines(&request);
        fit_engine_assessments(&mut engine_assessments, &candidates);
        let decision = RouteDecision::leave_default(
            "backend_unavailable: [route] backend is not implemented in this build; left to the engine default",
            "backend_unavailable",
        );
        return RoutePreview {
            enabled: policy.enabled,
            work,
            engine_kind,
            rules: decision.clone(),
            decision,
            jev: None,
            candidates,
            engines: engine_assessments,
            budget: None,
            budget_error: None,
        };
    }
    let (budget, budget_error) = if policy.mode == RouteMode::Subscription {
        match routing.quota.read_quotas() {
            Ok(budget) => (Some(budget), None),
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let request = RouteRequest {
        work,
        instruction,
        context_tokens,
        needs,
        engines,
        budget: budget.as_ref(),
        budget_error: budget_error.as_ref(),
        reserve_pct: policy.reserve_pct,
        spend_down_hours: policy.spend_down_hours,
        now: clock.now(),
        previous: None,
        mode: policy.mode,
        prices: &prices,
        abilities: &data.abilities,
        ability_floor: policy.ability_floor,
        locked_engine: None,
    };
    if policy.backend == RouteBackend::Jev {
        let evaluation = evaluate_with_jev(&request, &policy.jev, &*routing.jev);
        return RoutePreview {
            enabled: policy.enabled,
            work,
            engine_kind,
            decision: evaluation.decision,
            rules: evaluation.rules.decision.clone(),
            jev: Some(evaluation.trace),
            candidates: evaluation.rules.candidates,
            engines: evaluation.rules.engines,
            budget,
            budget_error,
        };
    }
    let evaluation = evaluate_rules(&request);
    RoutePreview {
        enabled: policy.enabled,
        work,
        engine_kind,
        rules: evaluation.decision.clone(),
        decision: evaluation.decision,
        jev: None,
        candidates: evaluation.candidates,
        engines: evaluation.engines,
        budget,
        budget_error,
    }
}

fn estimate_context_tokens(thread: &Thread, instruction: &str) -> u32 {
    let chars: usize = thread
        .entries()
        .iter()
        .map(|entry| entry.text().chars().count())
        .sum::<usize>()
        .saturating_add(instruction.chars().count());
    u32::try_from((chars / 4).max(1)).unwrap_or(u32::MAX)
}

/// Files a dispatch and hands it to the engine.
///
/// A dispatch is one engine `task` item against the bot's own agent definition,
/// run isolated in a worktree, with the typed result the record promises. It
/// never asks the person: the questions it yields in its typed result reach its
/// parent through the durable parent report (the handing thread, or the parent
/// thread mirrored by the daemon when there is no handing thread) and only a
/// question the parent cannot answer becomes an ask for the person.
#[allow(clippy::too_many_arguments)]
pub fn create_dispatch(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatcher: &dyn Dispatcher,
    bot: &str,
    project: &str,
    instruction: &str,
    thread: Option<&str>,
) -> Result<Created, UseCaseError> {
    let dispatch = file_dispatch(store, clock, bot, project, instruction, thread)?;
    launch_dispatch(store, dispatcher, dispatch)
}

pub fn file_dispatch(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot: &str,
    project: &str,
    instruction: &str,
    thread: Option<&str>,
) -> Result<Dispatch, UseCaseError> {
    file_dispatch_linked(store, clock, bot, project, instruction, thread, None)
}

/// Files a dispatch and, when it names an issue, assigns that issue to the
/// executing bot and moves it to In progress. The dispatch stores the issue
/// id; the pull request URL stays on the issue for a later slice to fill.
#[allow(clippy::too_many_arguments)]
pub fn file_dispatch_linked(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot: &str,
    project: &str,
    instruction: &str,
    thread: Option<&str>,
    issue: Option<&str>,
) -> Result<Dispatch, UseCaseError> {
    file_dispatch_linked_with_retry(store, clock, bot, project, instruction, thread, issue, false)
}

#[allow(clippy::too_many_arguments)]
pub fn file_dispatch_linked_with_retry(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot: &str,
    project: &str,
    instruction: &str,
    thread: Option<&str>,
    issue: Option<&str>,
    retry_fresh: bool,
) -> Result<Dispatch, UseCaseError> {
    let bot = store.bot(&Id::parse(bot)?)?;
    let project = store.project(&Id::parse(project)?)?;
    if !bot.may_act_in(&project) {
        return Err(StoreError::Invalid {
            what: "dispatch",
            why: format!("bot {} may not act in project {}", bot.id(), project.id()),
        }
        .into());
    }
    // The conversation that handed the work over, when there was one. It may
    // belong to the bot that handed it rather than the bot that takes it.
    let handing = match thread {
        Some(thread) => {
            let thread = Id::parse(thread)?;
            let known = store
                .threads()?
                .into_iter()
                .find(|named| named.thread == thread);
            match known {
                Some(named) => Some(named.thread),
                None => {
                    return Err(StoreError::NotFound {
                        kind: "thread",
                        id: thread.to_string(),
                    }
                    .into());
                }
            }
        }
        None => None,
    };

    let issue_id = issue.map(str::trim).filter(|issue| !issue.is_empty())
        .map(Id::parse).transpose()?;
    if !retry_fresh {
        let previous = store.dispatches()?.into_iter().filter(|dispatch| {
            if dispatch.project() != Some(project.id()) {
                return false;
            }
            match &issue_id {
                Some(issue) => dispatch.issue() == Some(issue),
                None => dispatch.issue().is_none()
                    && dispatch.bot() == bot.id()
                    && dispatch.thread() == handing.as_ref()
                    && dispatch.assignment() == instruction.trim(),
            }
        }).max_by_key(|dispatch| (dispatch.at(), dispatch.id().to_string()));
        if let Some(previous) = previous.filter(Dispatch::timed_out) {
            return Err(DomainError::Invalid(format!(
                "dispatch {} timed out; inspect its recovery options or explicitly retry fresh",
                previous.id()
            )).into());
        }
    }

    let mut dispatch = Dispatch::start(
        new_id(clock)?,
        bot.id().clone(),
        handing,
        Some(project.id().clone()),
        instruction,
        clock.now(),
    )?;
    if let Some(issue_id) = issue_id {
        let mut record = store.issue(project.id(), &issue_id)?;
        record.assign(bot.id().clone());
        record.set_status(IssueStatus::InProgress, clock.now());
        store.save_issue(project.id(), &record)?;
        dispatch.tie(issue_id)?;
    }
    let dispatch = store.save_dispatch(&dispatch)?;
    Ok(dispatch)
}

/// Files a dispatch that works an issue, and hands it to the engine.
#[allow(clippy::too_many_arguments)]
pub fn create_linked_dispatch(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatcher: &dyn Dispatcher,
    bot: &str,
    project: &str,
    instruction: &str,
    thread: Option<&str>,
    issue: &str,
) -> Result<Created, UseCaseError> {
    let dispatch =
        file_dispatch_linked(store, clock, bot, project, instruction, thread, Some(issue))?;
    launch_dispatch(store, dispatcher, dispatch)
}

pub fn launch_dispatch(
    store: &dyn ProjectStore,
    dispatcher: &dyn Dispatcher,
    mut dispatch: Dispatch,
) -> Result<Created, UseCaseError> {
    if store.dispatch(dispatch.id())?.state().is_terminal() {
        let terminal = store.dispatch(dispatch.id())?;
        report_terminal_at(store, None, &terminal)?;
        return Ok(Created {
            dispatch: terminal,
            run: None,
        });
    }
    let bot = store.bot(dispatch.bot())?;
    let project_id = dispatch.project().ok_or_else(|| StoreError::Invalid {
        what: "dispatch",
        why: "dispatch has no project".to_string(),
    })?;
    let project = store.project(project_id)?;
    let rules = store.rules(&bot, Some(&project))?;
    let issue = dispatch
        .issue()
        .map(|id| store.issue(project.id(), id))
        .transpose()?;
    let run = match dispatcher.start_with_issue(
        &DispatchRequest {
            dispatch: &dispatch,
            bot: &bot,
            project: &project,
            rules: &rules,
            evidence_dir: None,
        },
        issue.as_ref(),
    ) {
        Ok(run) => run,
        Err(error) => {
            // The record is the answer: a dispatch the engine would not start is
            // failed with the reason, not a missing row.
            dispatch.fail(format!("the engine did not start it: {error}"), None)?;
            dispatch = store.save_live_dispatch(&dispatch)?;
            report_terminal_at(store, None, &dispatch)?;
            return Ok(Created {
                dispatch,
                run: None,
            });
        }
    };
    match DispatchEngine::new(run.session()) {
        Ok(engine) => {
            dispatch.begin(engine)?;
            dispatch = store.save_live_dispatch(&dispatch)?;
            if dispatch.state().is_terminal() {
                run.park();
                report_terminal_at(store, None, &dispatch)?;
                return Ok(Created {
                    dispatch,
                    run: None,
                });
            }
        }
        Err(error) => {
            run.park();
            dispatch.fail(format!("the engine named no session: {error}"), None)?;
            dispatch = store.save_live_dispatch(&dispatch)?;
            report_terminal_at(store, None, &dispatch)?;
            return Ok(Created {
                dispatch,
                run: None,
            });
        }
    }
    Ok(Created {
        dispatch,
        run: Some(run),
    })
}

/// Drives one dispatch to a terminal state and returns the record it ended on.
///
/// Every step on the way is written where it happened, so a daemon that stops
/// mid-dispatch leaves a record that says what the engine was doing.
pub fn drive_dispatch(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
    run: &dyn DispatchRun,
    timeout: Duration,
) -> Result<Dispatch, UseCaseError> {
    let mut live = dispatch.clone();
    let deadline = Instant::now() + timeout;
    while !live.state().is_terminal() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let reason = format!(
                "{} after {}: it ran past its deadline",
                Dispatch::TIMEOUT_REASON_PREFIX,
                budget_label(timeout)
            );
            let branch = run.timeout(&reason).ok().flatten();
            live.fail_with_branch(reason, None, branch)?;
            let elapsed = clock.now().millis().saturating_sub(live.at().millis());
            live = live.with_duration_ms(Some(elapsed));
            live = store.save_live_dispatch(&live)?;
            break;
        }
        let event = match run.next(remaining.min(DISPATCH_TICK)) {
            Ok(Some(event)) => event,
            Ok(None) => {
                // A cancel written by another connection ends the wait even if
                // the engine is silent.
                let current = store.dispatch(live.id())?;
                if current.state().is_terminal() {
                    live = current;
                }
                continue;
            }
            Err(error) => {
                let current = store.dispatch(live.id())?;
                if current.state().is_terminal() {
                    live = current;
                    break;
                }
                live.fail(format!("the engine stopped ({error})"), None)?;
                let elapsed = clock.now().millis().saturating_sub(live.at().millis());
                live = live.with_duration_ms(Some(elapsed));
                live = store.save_live_dispatch(&live)?;
                break;
            }
        };
        match event {
            DispatchEvent::Progress(_) => {}
            DispatchEvent::Spawned {
                agent,
                session_file,
            } => {
                if live.state() == DispatchState::Running {
                    live.bind(agent, session_file)?;
                    live = store.save_live_dispatch(&live)?;
                }
            }
            DispatchEvent::Settled {
                result,
                branch,
                artifact,
                cost,
            } => {
                live.settle(result, cost, branch, artifact)?;
                let elapsed = clock.now().millis().saturating_sub(live.at().millis());
                live = live.with_duration_ms(Some(elapsed));
                live = store.save_live_dispatch(&live)?;
            }
            DispatchEvent::Failed { reason, branch } => {
                live.fail_with_branch(reason, None, branch)?;
                let elapsed = clock.now().millis().saturating_sub(live.at().millis());
                live = live.with_duration_ms(Some(elapsed));
                live = store.save_live_dispatch(&live)?;
            }
            DispatchEvent::Cancelled => {
                live.cancel("the engine stopped it")?;
                let elapsed = clock.now().millis().saturating_sub(live.at().millis());
                live = live.with_duration_ms(Some(elapsed));
                live = store.save_live_dispatch(&live)?;
            }
        }
    }
    run.park();
    finish_terminal_dispatch(store, clock, &live)?;
    Ok(live)
}

fn budget_label(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis >= 60_000 && millis.is_multiple_of(60_000) {
        format!("{}m", millis / 60_000)
    } else if millis >= 1_000 && millis.is_multiple_of(1_000) {
        format!("{}s", millis / 1_000)
    } else {
        format!("{millis}ms")
    }
}

/// What every terminal dispatch owes its conversation: a durable parent
/// report. A settled dispatch's questions are read from that report as child
/// questions and answered by the parent first; only a question the parent
/// cannot answer is escalated to the person. A dispatch with no handing thread
/// still mirrors its settled report into its parent's thread when it carries
/// questions, so the same ladder sees them. Runs again at boot through
/// reconciliation and does not write twice.
fn finish_terminal_dispatch(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
) -> Result<(), UseCaseError> {
    if !dispatch.state().is_terminal() {
        return Ok(());
    }
    report_dispatch_terminal(store, clock, dispatch)?;
    record_what_it_did(store, clock, dispatch)?;
    Ok(())
}

/// Reports a terminal dispatch into the conversation that handed it over
/// (`dispatch.thread()`), once. The entry is identified by the dispatch's work
/// id and terminal state so a restart or a retry cannot duplicate it. The role
/// is Routine so the parent bot reads the report in its next prompt turn; the
/// executing bot's own thread is untouched and no parent transcript is exposed
/// to the child.
pub fn report_dispatch_terminal(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
) -> Result<bool, UseCaseError> {
    report_terminal_at(store, Some(clock.now()), dispatch)
}

fn report_terminal_at(
    store: &dyn ProjectStore,
    now: Option<Timestamp>,
    dispatch: &Dispatch,
) -> Result<bool, UseCaseError> {
    if !dispatch.state().is_terminal() {
        return Ok(false);
    }
    let (bot, thread) = match handing_thread(store, dispatch)? {
        Some(handing) => handing,
        None => {
            if !mirrors_settled_questions(dispatch) {
                return Ok(false);
            }
            let Some(parent) = dispatch_parent_conversation(store, dispatch)? else {
                return Ok(false);
            };
            parent
        }
    };
    let record = store.thread(&bot, &thread)?;
    let state = dispatch.state().as_str();
    if record.entries().iter().any(|entry| {
        entry.role() == Role::Routine
            && entry.work() == Some(dispatch.id())
            && entry.work_state() == Some(state)
    }) {
        return Ok(false);
    }
    let at = now.unwrap_or_else(|| {
        record
            .entries()
            .last()
            .map(|entry| entry.at().max(dispatch.at()))
            .unwrap_or(dispatch.at())
    });
    let id = terminal_report_id(dispatch, state)?;
    let entry = Entry::new(id, at, Role::Routine, terminal_report_text(dispatch))?
        .with_work(Some(dispatch.id().clone()))
        .with_work_state(Some(state.to_string()))
        .with_dispatch_result(dispatch.result().cloned())
        .with_duration_ms(Some(at.millis().saturating_sub(dispatch.at().millis())));
    Ok(store.append_entry_once(&bot, &thread, &entry)?)
}

/// A dispatch with no handing thread is only mirrored to its parent when it
/// settled with at least one non-empty typed question; routine results and
/// failures without a handing conversation stay out of the parent transcript.
fn mirrors_settled_questions(dispatch: &Dispatch) -> bool {
    dispatch.state() == DispatchState::Settled
        && dispatch.result().is_some_and(|result| {
            result
                .questions()
                .iter()
                .any(|question| !question.trim().is_empty())
        })
}

fn dispatch_parent_conversation(
    store: &dyn ProjectStore,
    dispatch: &Dispatch,
) -> Result<Option<(Id, Id)>, UseCaseError> {
    let bot = store.bot(dispatch.bot())?;
    parent_conversation(store, &bot, dispatch.project())
}

fn terminal_report_id(dispatch: &Dispatch, state: &str) -> Result<Id, DomainError> {
    derived_id("dispatch-report", &[dispatch.id().as_str(), state])
}

fn terminal_report_text(dispatch: &Dispatch) -> String {
    match dispatch.state() {
        DispatchState::Settled => {
            let result = dispatch.result().expect("a settled dispatch carries its result");
            let mut text = format!(
                "Dispatch {} settled: {}",
                dispatch.id(),
                result.summary()
            );
            if !result.findings().is_empty() {
                text.push_str("\nFindings: ");
                text.push_str(&result.findings().join("; "));
            }
            if !result.changed().is_empty() {
                text.push_str("\nChanged: ");
                text.push_str(&result.changed().join(", "));
            }
            if let Some(report) = result.report() {
                text.push_str("\nReport: ");
                text.push_str(report);
            }
            text
        }
        DispatchState::Failed => format!(
            "Dispatch {} failed: {}",
            dispatch.id(),
            dispatch.reason().unwrap_or("no reason given")
        ),
        DispatchState::Cancelled => format!(
            "Dispatch {} cancelled: {}",
            dispatch.id(),
            dispatch.reason().unwrap_or("no reason given")
        ),
        _ => String::new(),
    }
}

/// Reports from a child's own thread into the conversation that handed the
/// dispatch over. The caller's thread must be owned by the bot that ran the
/// dispatch, the dispatch must have a handing thread, and status is the child's
/// own `stuck` or `finished` report. The entry lands in the parent thread with
/// the dispatch's work id; the child's thread is left alone and the parent
/// thread's transcript is never read back into the answer.
pub fn report_from_thread(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    thread: &str,
    dispatch_id: &str,
    status: &str,
    body: &str,
) -> Result<Entry, UseCaseError> {
    let thread_id = Id::parse(thread)?;
    let dispatch_id = Id::parse(dispatch_id)?;
    let status = status.trim();
    if status != "stuck" && status != "finished" {
        return Err(DomainError::Invalid(format!(
            "a dispatch report status is stuck or finished, not {status:?}"
        ))
        .into());
    }
    let body = body.trim();
    if body.is_empty() {
        return Err(DomainError::Invalid("a dispatch report needs something to say".into()).into());
    }
    let dispatch = store.dispatch(&dispatch_id)?;
    let named = store.threads()?;
    let caller = named
        .iter()
        .find(|known| known.thread == thread_id)
        .ok_or_else(|| StoreError::NotFound {
            kind: "thread",
            id: thread.to_string(),
        })?;
    if caller.bot != *dispatch.bot() {
        return Err(DomainError::Invalid(format!(
            "thread {thread} does not belong to the bot that ran dispatch {dispatch_id}"
        ))
        .into());
    }
    let Some(handing) = dispatch.thread() else {
        return Err(DomainError::Invalid(format!(
            "dispatch {dispatch_id} has no handing thread to report to"
        ))
        .into());
    };
    let parent = named
        .iter()
        .find(|known| known.thread == *handing)
        .ok_or_else(|| StoreError::NotFound {
            kind: "thread",
            id: handing.to_string(),
        })?
        .clone();
    let parent_record = store.thread(&parent.bot, &parent.thread)?;
    if let Some(existing) = parent_record.entries().iter().rev().find(|entry| {
        entry.work() == Some(&dispatch_id)
            && entry.work_state() == Some(status)
            && entry.text() == body
    }) {
        return Ok(existing.clone());
    }
    let id = derived_id(
        "dispatch-report",
        &[dispatch_id.as_str(), status, body],
    )?;
    let entry = Entry::new(id, clock.now(), Role::Routine, body)?
        .with_work(Some(dispatch_id))
        .with_work_state(Some(status.to_string()));
    store.append_entry_once(&parent.bot, &parent.thread, &entry)?;
    Ok(entry)
}

/// A question a child bot asked its parent, read from the durable parent-report
/// entries in the parent's thread. No separate question record exists: the
/// dispatch result's typed questions, a stuck report, and an ask filed in a
/// child conversation all become durable parent-report entries first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildQuestion {
    /// A stable id derived from the report entry and question, so one question
    /// is attempted at most once across retries and restarts.
    pub id: Id,
    pub parent_bot: Id,
    /// The parent thread the durable report entry lives in.
    pub parent_thread: Id,
    /// The bot that asked the question.
    pub origin_bot: Id,
    /// The dispatch that carried the question, when one did.
    pub dispatch: Option<Id>,
    /// The child conversation the question came from, when one did.
    pub thread: Option<Id>,
    pub question: String,
}

/// Every child question recorded in one parent thread, oldest first.
pub fn child_questions_in_thread(
    store: &dyn ProjectStore,
    parent_bot: &Id,
    parent_thread: &Id,
) -> Result<Vec<ChildQuestion>, UseCaseError> {
    let record = store.thread(parent_bot, parent_thread)?;
    let named = store.threads()?;
    let mut out = Vec::new();
    for entry in record.entries() {
        if entry.role() != Role::Routine {
            continue;
        }
        if let Some(result) = entry.dispatch_result() {
            let Some(work) = entry.work() else {
                continue;
            };
            let Ok(dispatch) = store.dispatch(work) else {
                continue;
            };
            for (index, question) in result.questions().iter().enumerate() {
                let question = question.trim();
                if question.is_empty() {
                    continue;
                }
                let id = derived_id(
                    "child-question",
                    &[
                        parent_bot.as_str(),
                        parent_thread.as_str(),
                        entry.id().as_str(),
                        &index.to_string(),
                        question,
                    ],
                )?;
                out.push(ChildQuestion {
                    id,
                    parent_bot: parent_bot.clone(),
                    parent_thread: parent_thread.clone(),
                    origin_bot: dispatch.bot().clone(),
                    dispatch: Some(dispatch.id().clone()),
                    thread: None,
                    question: question.to_string(),
                });
            }
            continue;
        }
        let state = entry.work_state();
        if state != Some("stuck") && state != Some("question") {
            continue;
        }
        let Some(work) = entry.work() else {
            continue;
        };
        let question = entry.text().trim().to_string();
        if question.is_empty() {
            continue;
        }
        let (origin_bot, dispatch, child_thread) = match store.dispatch(work) {
            Ok(dispatch) if state == Some("stuck") => {
                (dispatch.bot().clone(), Some(dispatch.id().clone()), None)
            }
            _ => {
                let Some(child) = named.iter().find(|known| known.thread == *work) else {
                    continue;
                };
                (child.bot.clone(), None, Some(child.thread.clone()))
            }
        };
        let index = if dispatch.is_some() { "stuck" } else { "question" };
        let id = derived_id(
            "child-question",
            &[
                parent_bot.as_str(),
                parent_thread.as_str(),
                entry.id().as_str(),
                index,
                &question,
            ],
        )?;
        out.push(ChildQuestion {
            id,
            parent_bot: parent_bot.clone(),
            parent_thread: parent_thread.clone(),
            origin_bot,
            dispatch,
            thread: child_thread,
            question,
        });
    }
    Ok(out)
}

/// Every child question recorded in the store's parent threads.
pub fn all_child_questions(store: &dyn ProjectStore) -> Result<Vec<ChildQuestion>, UseCaseError> {
    let mut out = Vec::new();
    for named in store.threads()? {
        out.extend(child_questions_in_thread(
            store,
            &named.bot,
            &named.thread,
        )?);
    }
    Ok(out)
}

/// Child questions with no parent-answer attempt on disk yet. The attempt
/// marker is the once-only gate; a question that has one is never attempted a
/// second time, including after a restart.
pub fn pending_child_questions(
    store: &dyn ProjectStore,
) -> Result<Vec<ChildQuestion>, UseCaseError> {
    let mut out = Vec::new();
    for question in all_child_questions(store)? {
        let attempt = parent_attempt_id(&question.id)?;
        let record = store.thread(&question.parent_bot, &question.parent_thread)?;
        if !record.entries().iter().any(|entry| entry.id() == &attempt) {
            out.push(question);
        }
    }
    Ok(out)
}

fn parent_attempt_id(question: &Id) -> Result<Id, DomainError> {
    derived_id("child-answer", &[question.as_str(), "attempt"])
}

fn parent_outcome_id(question: &Id, state: &str) -> Result<Id, DomainError> {
    derived_id("child-answer", &[question.as_str(), state])
}

/// A hard cap on concurrent parent turns: at most one per parent bot. Keyed by
/// the parent bot id; the daemon slot table and the use-case tests share it.
#[derive(Default)]
pub struct ParentSlots {
    active: Mutex<HashSet<Id>>,
}

impl ParentSlots {
    pub fn new() -> ParentSlots {
        ParentSlots::default()
    }

    /// Enters a parent's turn when no other turn for that parent is running.
    pub fn try_enter(&self, parent: &Id) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(parent.clone())
    }

    pub fn leave(&self, parent: &Id) {
        self.active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(parent);
    }

    pub fn busy(&self, parent: &Id) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(parent)
    }
}

/// What the one automatic parent-answer attempt produced.
#[derive(Debug, Clone, PartialEq)]
pub enum ParentAnswer {
    /// The parent answered in its own thread; no person-facing ask was filed.
    Answered(Box<Entry>),
    /// The parent could not answer (it asked back or its turn failed/timed
    /// out); one escalation ask is filed to the person with the attempt attached.
    Escalated { ask: Ask, reason: String },
    /// The question already had its one attempt; nothing was called.
    AlreadyAttempted,
}

/// Runs at most one automatic parent-answer attempt for a question without
/// holding a parent slot across a busy parent. This is the app-level entry the
/// tests use; the daemon worker also uses [`ParentSlots`] around
/// [`answer_child_question`].
#[allow(clippy::too_many_arguments)]
pub fn answer_child_question_once(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    live: Option<&Live>,
    routing: Option<&SessionRouting>,
    slots: &ParentSlots,
    question: &ChildQuestion,
    timeout: Duration,
) -> Result<Option<ParentAnswer>, UseCaseError> {
    if !slots.try_enter(&question.parent_bot) {
        return Ok(None);
    }
    let result = answer_child_question(store, engine, clock, live, routing, question, timeout);
    slots.leave(&question.parent_bot);
    match result? {
        ParentAnswer::AlreadyAttempted => Ok(None),
        other => Ok(Some(other)),
    }
}

/// The one automatic attempt to answer a child question from the parent's own
/// context. It claims a durable attempt marker before opening the engine, so a
/// second caller — concurrent or after a restart — returns
/// [`ParentAnswer::AlreadyAttempted`] and opens no session. If the parent turn
/// asks back, fails, or times out, the question escalates as an ask to the
/// person with the parent's attempt attached; there is no retry loop.
pub fn answer_child_question(
    store: &dyn ProjectStore,
    engine: &dyn Engine,
    clock: &dyn Clock,
    live: Option<&Live>,
    routing: Option<&SessionRouting>,
    question: &ChildQuestion,
    timeout: Duration,
) -> Result<ParentAnswer, UseCaseError> {
    let attempt = Entry::new(
        parent_attempt_id(&question.id)?,
        clock.now(),
        Role::System,
        format!("parent answer attempted for child question {}", question.id),
    )?
    .with_work(Some(question.id.clone()))
    .with_work_state(Some("parent-attempt".to_string()));
    if !store.append_entry_once(&question.parent_bot, &question.parent_thread, &attempt)? {
        return Ok(ParentAnswer::AlreadyAttempted);
    }
    let parent = store.bot(&question.parent_bot)?;
    let answer_thread = main_thread_for(store, &parent, &question.parent_thread)?;
    let text = child_question_prompt(store, question)?;
    let outcome = drive_turn(
        store,
        engine,
        clock,
        parent.id().as_str(),
        answer_thread.as_str(),
        &MessageInput::text(&text),
        timeout,
        TurnMode::ParentAnswer { live, routing },
        TurnOptions::default(),
    );
    match outcome {
        Ok(turn) => {
            if !turn.asks.is_empty() {
                let asked = turn
                    .asks
                    .iter()
                    .map(ask_question_text)
                    .collect::<Vec<_>>()
                    .join("\n");
                let reason = format!("the parent asked a question back: {asked}");
                let ask = escalate_child_question(store, clock, question, &reason)?;
                record_parent_outcome(store, clock, question, "parent-escalated", &reason)?;
                Ok(ParentAnswer::Escalated { ask, reason })
            } else if turn.answer.role() == Role::Captain {
                let answer = format!("answered: {}", turn.answer.text());
                record_parent_outcome(store, clock, question, "parent-answered", &answer)?;
                Ok(ParentAnswer::Answered(Box::new(turn.answer)))
            } else {
                let reason = turn.answer.text().trim().to_string();
                let attempt = format!("the parent could not answer: {reason}");
                let ask = escalate_child_question(store, clock, question, &attempt)?;
                record_parent_outcome(store, clock, question, "parent-escalated", &attempt)?;
                Ok(ParentAnswer::Escalated { ask, reason })
            }
        }
        Err(error) => {
            let reason = error.to_string();
            let attempt = format!("the parent turn failed: {reason}");
            let ask = escalate_child_question(store, clock, question, &attempt)?;
            let _ = record_parent_outcome(store, clock, question, "parent-escalated", &attempt);
            Ok(ParentAnswer::Escalated { ask, reason })
        }
    }
}

/// Reconciles an attempt a previous daemon left without an outcome: the
/// question escalates with the interruption reason instead of retrying.
pub fn reconcile_parent_answers(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
) -> Result<usize, UseCaseError> {
    let mut escalated = 0;
    for question in all_child_questions(store)? {
        let attempt = parent_attempt_id(&question.id)?;
        let answered = parent_outcome_id(&question.id, "parent-answered")?;
        let escalated_id = parent_outcome_id(&question.id, "parent-escalated")?;
        let record = store.thread(&question.parent_bot, &question.parent_thread)?;
        let attempted = record.entries().iter().any(|entry| entry.id() == &attempt);
        let settled = record
            .entries()
            .iter()
            .any(|entry| entry.id() == &answered || entry.id() == &escalated_id);
        if !attempted || settled {
            continue;
        }
        let reason = "the parent answer attempt was interrupted before it settled";
        escalate_child_question(store, clock, &question, reason)?;
        record_parent_outcome(store, clock, &question, "parent-escalated", reason)?;
        escalated += 1;
    }
    Ok(escalated)
}

fn record_parent_outcome(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    question: &ChildQuestion,
    state: &str,
    text: &str,
) -> Result<(), UseCaseError> {
    let entry = Entry::new(
        parent_outcome_id(&question.id, state)?,
        clock.now(),
        Role::System,
        format!("child question {} {state}: {text}", question.id),
    )?
    .with_work(Some(question.id.clone()))
    .with_work_state(Some(state.to_string()));
    store.append_entry_once(&question.parent_bot, &question.parent_thread, &entry)?;
    Ok(())
}

fn escalate_child_question(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    question: &ChildQuestion,
    attempt: &str,
) -> Result<Ask, UseCaseError> {
    let (bot, thread) = match root_thread(store)? {
        Some(root) => root,
        None => (question.parent_bot.clone(), question.parent_thread.clone()),
    };
    let id = derived_id("child-escalation", &[question.id.as_str()])?;
    if let Some(existing) = store
        .asks(&bot, &thread)?
        .into_iter()
        .find(|ask| ask.id() == &id)
    {
        return Ok(existing);
    }
    let mut detail = question.question.trim().to_string();
    if let Some(dispatch) = &question.dispatch {
        detail.push_str(&format!("\n\nDispatch: {dispatch}"));
    }
    detail.push_str(&format!("\nBot: {}", question.origin_bot));
    if let Some(child_thread) = &question.thread {
        detail.push_str(&format!("\nThread: {child_thread}"));
    }
    detail.push_str(&format!("\nParent attempt: {}", attempt.trim()));
    let ask = Ask::new(
        id,
        clock.now(),
        first_line(&question.question),
        Some(detail),
        Vec::new(),
    )?;
    store.save_ask(&bot, &thread, &ask)?;
    Ok(ask)
}

fn child_question_prompt(
    store: &dyn ProjectStore,
    question: &ChildQuestion,
) -> Result<String, UseCaseError> {
    let origin = store
        .bot(&question.origin_bot)
        .map(|bot| format!("{} ({})", bot.name(), bot.id()))
        .unwrap_or_else(|_| question.origin_bot.to_string());
    let mut text = String::from(
        "A child bot left this question in its settled result. Answer it from your own context and tools when you can; if only the person can decide, raise an ask and it will be escalated to the person. The settled dispatch does not resume: if follow-up work is needed after your answer, file a new dispatch.",
    );
    text.push_str(&format!("\n\nChild bot: {origin}"));
    if let Some(dispatch_id) = &question.dispatch {
        match store.dispatch(dispatch_id) {
            Ok(dispatch) => {
                text.push_str(&format!(
                    "\nDispatch: {} ({})\nAssignment: {}",
                    dispatch.id(),
                    dispatch.state().as_str(),
                    dispatch.assignment()
                ));
                if let Some(result) = dispatch.result() {
                    text.push_str(&format!("\nDispatch summary: {}", result.summary()));
                    if !result.findings().is_empty() {
                        text.push_str(&format!("\nFindings: {}", result.findings().join("; ")));
                    }
                }
            }
            Err(_) => text.push_str(&format!("\nDispatch: {dispatch_id}")),
        }
    }
    if let Some(thread) = &question.thread {
        text.push_str(&format!("\nChild thread: {thread}"));
    }
    text.push_str(&format!("\nQuestion: {}", question.question.trim()));
    Ok(text)
}

fn ask_question_text(ask: &Ask) -> String {
    let mut text = ask.title().trim().to_string();
    if let Some(detail) = ask.detail()
        && !detail.trim().is_empty()
    {
        text.push_str("\n\n");
        text.push_str(detail.trim());
    }
    if !ask.options().is_empty() {
        text.push_str("\nOptions: ");
        text.push_str(&ask.options().join(" | "));
    }
    text
}

/// Files a child conversation's question into its parent thread as a durable
/// parent-report entry, reusing the same shape as dispatch reports. The child's
/// own thread and ask stay where they are; the parent is the one addressed.
fn record_child_question_to_parent(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    child_thread: &Id,
    parent_bot: &Id,
    parent_thread: &Id,
    ask: &Ask,
) -> Result<Entry, UseCaseError> {
    let question = ask_question_text(ask);
    let id = derived_id(
        "child-report",
        &[
            child_thread.as_str(),
            ask.id().as_str(),
            question.as_str(),
        ],
    )?;
    let entry = Entry::new(id, clock.now(), Role::Routine, question)?
        .with_work(Some(child_thread.clone()))
        .with_work_state(Some("question".to_string()));
    store.append_entry_once(parent_bot, parent_thread, &entry)?;
    Ok(entry)
}

/// Where a child bot asks its parent: a project bot's parent is the root bot;
/// a specialist's parent is the project's bot when the thread runs in a
/// project, else the root bot. Root has no parent.
fn parent_conversation(
    store: &dyn ProjectStore,
    bot: &Bot,
    project: Option<&Id>,
) -> Result<Option<(Id, Id)>, UseCaseError> {
    match bot.kind() {
        BotKind::Root => Ok(None),
        BotKind::Project => Ok(root_thread(store)?),
        BotKind::Specialist => {
            if let Some(project_id) = project {
                let project = store.project(project_id)?;
                let parent_bot = project.default_bot().clone();
                let parent_thread = store
                    .roster(project_id)?
                    .into_iter()
                    .find(|entry| entry.bot == parent_bot)
                    .map(|entry| entry.thread)
                    .or_else(|| {
                        store
                            .threads()
                            .ok()?
                            .into_iter()
                            .find(|known| {
                                known.bot == parent_bot
                                    && known.project.as_ref() == Some(project_id)
                            })
                            .map(|known| known.thread)
                    });
                if let Some(parent_thread) = parent_thread {
                    return Ok(Some((parent_bot, parent_thread)));
                }
            }
            Ok(root_thread(store)?)
        }
    }
}

/// The parent's main thread: the root conversation for the root bot, else the
/// bot's first thread. Falls back to the parent thread the report landed in
/// when the bot has no other thread record.
fn main_thread_for(
    store: &dyn ProjectStore,
    bot: &Bot,
    fallback: &Id,
) -> Result<Id, UseCaseError> {
    if bot.is_root() {
        if let Some((_, thread)) = root_thread(store)? {
            return Ok(thread);
        }
        return Ok(fallback.clone());
    }
    let named = store.threads()?;
    if let Some(found) = named.into_iter().find(|known| known.bot == *bot.id()) {
        return Ok(found.thread);
    }
    Ok(fallback.clone())
}

/// Appends what a linked dispatch did onto its issue. A second call for the
/// same dispatch does not append a second comment.
fn record_what_it_did(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
) -> Result<(), UseCaseError> {
    let (Some(issue_id), Some(project)) = (dispatch.issue(), dispatch.project()) else {
        return Ok(());
    };
    if !dispatch.state().is_terminal() {
        return Ok(());
    }
    let review = dispatch.state() == DispatchState::Settled
        && dispatch.result().is_some_and(|result| result.questions().is_empty());
    let body = match dispatch.state() {
        DispatchState::Settled => dispatch.result().expect("a settled dispatch carries its result").summary().to_string(),
        DispatchState::Failed | DispatchState::Cancelled => {
            format!(
                "stopped: {}",
                dispatch.reason().unwrap_or("no reason given")
            )
        }
        _ => return Ok(()),
    };
    let comment = IssueComment::new(new_id(clock)?, dispatch.bot().clone(), clock.now(), body)?
        .for_dispatch(dispatch.id().clone());
    loop {
        let expected = store.issue(project, issue_id)?;
        if expected.comments().iter().any(|comment| comment.dispatch() == Some(dispatch.id())) {
            return Ok(());
        }
        let mut issue = expected.clone();
        if review {
            issue.begin_review(clock.now());
        }
        issue.comment(comment.clone())?;
        if store.save_issue_if_unchanged(project, &expected, &issue)? {
            return Ok(());
        }
    }
}

/// Fails every dispatch a stopped daemon left live. Work does not survive a
/// crash: the record says so instead of looking alive forever.
pub fn reconcile_dispatches(store: &dyn ProjectStore) -> Result<usize, UseCaseError> {
    let mut filed = 0;
    for mut dispatch in store.dispatches()? {
        if dispatch.state().is_terminal() {
            continue;
        }
        dispatch.fail("the daemon stopped before it settled", None)?;
        dispatch = store.save_dispatch(&dispatch)?;
        report_terminal_at(store, None, &dispatch)?;
        filed += 1;
    }
    Ok(filed)
}

fn root_thread(store: &dyn ProjectStore) -> Result<Option<(Id, Id)>, UseCaseError> {
    let Some(root) = store.bots()?.into_iter().find(Bot::is_root) else {
        return Ok(None);
    };
    let named = store.threads()?;
    let thread = named
        .iter()
        .find(|named| named.bot == *root.id() && named.project.is_none())
        .or_else(|| named.iter().find(|named| named.bot == *root.id()));
    Ok(thread.map(|named| (root.id().clone(), named.thread.clone())))
}

/// The owner and id of the conversation that handed the dispatch over, when
/// `dispatch.thread()` names one the store knows.
fn handing_thread(
    store: &dyn ProjectStore,
    dispatch: &Dispatch,
) -> Result<Option<(Id, Id)>, UseCaseError> {
    let Some(thread) = dispatch.thread() else {
        return Ok(None);
    };
    Ok(store
        .threads()?
        .into_iter()
        .find(|named| named.thread == *thread)
        .map(|named| (named.bot, named.thread)))
}

/// The issue-specific execution thread ID, separate from the handing thread.
pub fn issue_execution_thread_id(dispatch: &Dispatch) -> Result<Option<Id>, DomainError> {
    match (dispatch.project(), dispatch.issue()) {
        (Some(project), Some(issue)) => derived_id(
            "issue-thread",
            &[project.as_str(), issue.as_str(), dispatch.bot().as_str()],
        ).map(Some),
        _ => Ok(None),
    }
}

pub fn dispatch_belongs_to_thread(store: &dyn ProjectStore, dispatch: &Dispatch, thread: &Id) -> bool {
    dispatch.thread() == Some(thread)
        || issue_execution_thread_id(dispatch).is_ok_and(|id| id.as_ref() == Some(thread))
            && store.thread(dispatch.bot(), thread).is_ok_and(|found| {
                found.entries().iter().any(|entry| entry.work() == Some(dispatch.id()) && entry.role() == Role::Person)
            })
}

/// Where the executing bot journals its own work.
fn executing_thread(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
) -> Result<Id, UseCaseError> {
    let bot = store.bot(dispatch.bot())?;
    if let (Some(project), Some(id)) = (dispatch.project(), issue_execution_thread_id(dispatch)?) {
        for named in store.threads()?.into_iter().filter(|named| named.bot == *dispatch.bot()) {
            let known = store.thread(dispatch.bot(), &named.thread)?;
            if known.entries().iter().any(|entry| entry.work() == Some(dispatch.id()) && entry.role() == Role::Person) {
                return Ok(named.thread);
            }
        }
        let thread = Thread::start(
            id.clone(),
            bot.id().clone(),
            Some(project.clone()),
            new_session()?,
        );
        store.create_thread_if_missing(&thread)?;
        return Ok(id);
    }
    let named = store.threads()?;
    let owned: Vec<ThreadRef> = named
        .into_iter()
        .filter(|named| named.bot == *dispatch.bot())
        .collect();
    if let Some(thread) = dispatch.thread()
        && owned.iter().any(|known| known.thread == *thread)
    {
        return Ok(thread.clone());
    }
    let in_project = owned
        .iter()
        .find(|known| known.project == dispatch.project().cloned());
    if let Some(known) = in_project.or_else(|| owned.first()) {
        return Ok(known.thread.clone());
    }
    let project = dispatch
        .project()
        .map(|project| project.as_str().to_string());
    let thread = start_thread(store, clock, bot.id().as_str(), project.as_deref())?;
    Ok(thread.id().clone())
}

pub fn dispatch_execution_start(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
) -> Result<Id, UseCaseError> {
    let thread = executing_thread(store, clock, dispatch)?;
    let message = Entry::new(new_id(clock)?, clock.now(), Role::Person, dispatch.assignment())?
        .with_work(Some(dispatch.id().clone()));
    store.append_entry(dispatch.bot(), &thread, &message)?;
    let queued = Entry::new(new_id(clock)?, clock.now(), Role::System, "Dispatch queued")?
        .with_work(Some(dispatch.id().clone()))
        .with_work_state(Some("queued".to_string()));
    store.append_entry(dispatch.bot(), &thread, &queued)?;
    if dispatch.state().as_str() != "queued" {
        dispatch_execution_status(store, clock, dispatch, &thread)?;
    }
    Ok(thread)
}

pub fn dispatch_execution_status(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
    thread: &Id,
) -> Result<(), UseCaseError> {
    let state = dispatch.state().as_str();
    let text = dispatch.result().map(|result| result.summary().to_string())
        .unwrap_or_else(|| format!("Dispatch {state}"));
    let role = if dispatch.result().is_some() { Role::Captain } else { Role::System };
    let at = clock.now();
    let started = store
        .thread(dispatch.bot(), thread)?
        .entries()
        .iter()
        .filter(|entry| entry.work() == Some(dispatch.id()))
        .map(Entry::at)
        .min()
        .unwrap_or_else(|| dispatch.at());
    let duration_ms = dispatch
        .state()
        .is_terminal()
        .then(|| at.millis().saturating_sub(started.millis()));
    let entry = Entry::new(new_id(clock)?, at, role, text)?
        .with_work(Some(dispatch.id().clone()))
        .with_work_state(Some(state.to_string()))
        .with_dispatch_result(dispatch.result().cloned())
        .with_duration_ms(duration_ms);
    store.append_entry(dispatch.bot(), thread, &entry)?;
    Ok(())
}

pub fn reconcile_dispatch_journals(store: &dyn ProjectStore, clock: &dyn Clock) -> Result<(), UseCaseError> {
    for dispatch in store.dispatches()?.into_iter().filter(|dispatch| dispatch.state().is_terminal()) {
        for named in store.threads()?.into_iter().filter(|thread| thread.bot == *dispatch.bot()) {
            let thread = store.thread(&named.bot, &named.thread)?;
            let last = thread.entries().iter().rev().find(|entry| {
                entry.work() == Some(dispatch.id())
                    && matches!(entry.work_state(), Some("queued" | "running" | "settled" | "failed" | "cancelled"))
            });
            if let Some(last) = last && last.work_state() != Some(dispatch.state().as_str()) {
                dispatch_execution_status(store, clock, &dispatch, &named.thread)?;
            }
        }
        finish_terminal_dispatch(store, clock, &dispatch)?;
    }
    Ok(())
}

/// Every dispatch, newest first.
pub fn dispatches(store: &dyn ProjectStore) -> Result<Vec<Dispatch>, UseCaseError> {
    let mut out = store.dispatches()?;
    out.sort_by_key(|dispatch| std::cmp::Reverse(dispatch.at()));
    Ok(out)
}

/// One dispatch in full.
pub fn dispatch(store: &dyn ProjectStore, id: &str) -> Result<Dispatch, UseCaseError> {
    Ok(store.dispatch(&Id::parse(id)?)?)
}

/// Copies a settled dispatch's branch into its project folder.
///
/// The branch stays. A dispatch that did not settle, one already applied, and
/// one whose paths are dirty are refused, and nothing is written. A failed or
/// cancelled dispatch is not settled, so it cannot land.
pub fn apply_dispatch(
    store: &dyn ProjectStore,
    landing: &dyn Landing,
    id: &str,
) -> Result<Dispatch, UseCaseError> {
    let mut dispatch = store.dispatch(&Id::parse(id)?)?;
    ensure_settled(&dispatch, "applied")?;
    if dispatch.applied() {
        return Err(LandingError::AlreadyApplied {
            id: dispatch.id().to_string(),
        }
        .into());
    }
    let branch = branch_of(&dispatch, "apply")?;
    let project = project_of(store, &dispatch)?;
    landing.apply(project.roots(), branch)?;
    dispatch.mark_applied()?;
    let dispatch = store.save_dispatch(&dispatch)?;
    Ok(dispatch)
}

/// What a dispatch's branch changed, and where it diverged: the read an agent
/// reviews before it decides to land the work.
#[derive(Debug, Clone, PartialEq)]
pub struct DispatchChanges {
    pub dispatch: Dispatch,
    pub branch: String,
    pub base: String,
    pub changes: Vec<crate::ports::ChangedPath>,
}

/// A dispatch's unified diff, cut at [`crate::ports::DIFF_LIMIT`] bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct DispatchDiff {
    pub dispatch: Dispatch,
    pub branch: String,
    pub base: String,
    pub text: String,
    pub truncated: bool,
}

/// The branch a dispatch left its work on, or why there is nothing to read.
fn readable_branch(dispatch: &Dispatch) -> Result<&str, DomainError> {
    dispatch.branch().ok_or_else(|| {
        DomainError::Invalid(format!(
            "dispatch {} has no branch to read: it has not settled, or the engine recorded none",
            dispatch.id()
        ))
    })
}

/// Reads the paths a dispatch's branch changed. Read-only; nothing is landed.
pub fn dispatch_changes(
    store: &dyn ProjectStore,
    landing: &dyn Landing,
    id: &str,
) -> Result<DispatchChanges, UseCaseError> {
    let dispatch = store.dispatch(&Id::parse(id)?)?;
    let branch = readable_branch(&dispatch)?.to_string();
    let project = project_of(store, &dispatch)?;
    let changes = landing.changes(project.roots(), &branch)?;
    let base = landing.base(project.roots(), &branch)?;
    Ok(DispatchChanges {
        dispatch,
        branch,
        base,
        changes,
    })
}

/// Reads the unified diff of a dispatch's branch. Read-only; nothing is landed.
pub fn dispatch_diff(
    store: &dyn ProjectStore,
    landing: &dyn Landing,
    id: &str,
) -> Result<DispatchDiff, UseCaseError> {
    let dispatch = store.dispatch(&Id::parse(id)?)?;
    let branch = readable_branch(&dispatch)?.to_string();
    let project = project_of(store, &dispatch)?;
    let read = landing.diff(project.roots(), &branch)?;
    let base = landing.base(project.roots(), &branch)?;
    Ok(DispatchDiff {
        dispatch,
        branch,
        base,
        text: read.text,
        truncated: read.truncated,
    })
}

/// Opens a draft pull request from a settled dispatch's branch.
///
/// The work is an issue. A dispatch already tied to one keeps it; otherwise
/// the issue is filed from the instruction and assigned to the executing bot,
/// and only after the branch has been pushed. A push the account cannot do
/// returns the error and leaves the dispatch, the issues, and git config
/// untouched. A retry returns the recorded draft and does not open another,
/// and does not file a second issue.
pub fn open_dispatch_pull(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    landing: &dyn Landing,
    id: &str,
) -> Result<Dispatch, UseCaseError> {
    let mut dispatch = store.dispatch(&Id::parse(id)?)?;
    if dispatch.pull().is_some() {
        return Ok(dispatch);
    }
    ensure_settled(&dispatch, "opened as a pull request")?;
    let branch = branch_of(&dispatch, "open a pull request from")?.to_string();
    let project = project_of(store, &dispatch)?;
    if let Some(issue) = dispatch.issue() {
        store.issue(project.id(), issue).map_err(|_| {
            DomainError::Invalid(format!(
                "dispatch {} is tied to issue {issue}, which is not in the project",
                dispatch.id()
            ))
        })?;
    }
    let bot = store.bot(dispatch.bot())?;
    if !bot.may_act_in(&project) {
        return Err(DomainError::Invalid(format!(
            "bot {} may not file an issue in project {}",
            bot.id(),
            project.id()
        ))
        .into());
    }
    landing.push(project.roots(), &branch)?;
    let issue = issue_for_pull(store, clock, &project, &dispatch)?;
    let title = issue_title(dispatch.assignment());
    let body = pull_body(&dispatch, issue.id().as_str());
    let opened = landing.open_draft(project.roots(), &branch, &title, &body)?;
    dispatch.tie(issue.id().clone())?;
    dispatch.record_pull(opened.url, opened.number)?;
    let dispatch = store.save_dispatch(&dispatch)?;
    Ok(dispatch)
}

fn ensure_settled(dispatch: &Dispatch, verb: &str) -> Result<(), DomainError> {
    if dispatch.state() != DispatchState::Settled {
        return Err(DomainError::Invalid(format!(
            "dispatch {} is {}, so it cannot be {verb}",
            dispatch.id(),
            dispatch.state().as_str()
        )));
    }
    Ok(())
}

fn branch_of<'a>(dispatch: &'a Dispatch, verb: &str) -> Result<&'a str, DomainError> {
    dispatch.branch().ok_or_else(|| {
        DomainError::Invalid(format!(
            "dispatch {} settled without a branch, so there is nothing to {verb}",
            dispatch.id()
        ))
    })
}

fn project_of(store: &dyn ProjectStore, dispatch: &Dispatch) -> Result<Project, UseCaseError> {
    let project = dispatch.project().ok_or_else(|| {
        DomainError::Invalid(format!(
            "dispatch {} has no project to land in",
            dispatch.id()
        ))
    })?;
    Ok(store.project(project)?)
}

/// The issue the draft belongs to. An existing tie is kept. An issue this
/// dispatch already filed, found by the marker in its body, is kept too, so a
/// retry after a crash does not file a second one. Otherwise the instruction
/// becomes a new issue, assigned to the bot that did the work.
fn issue_for_pull(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    project: &Project,
    dispatch: &Dispatch,
) -> Result<Issue, UseCaseError> {
    if let Some(issue) = dispatch.issue() {
        return Ok(store.issue(project.id(), issue)?);
    }
    let marker = dispatch_marker(dispatch.id());
    if let Some(found) = store
        .issues(project.id())?
        .into_iter()
        .find(|issue| issue.body().lines().any(|line| line.trim() == marker))
    {
        return Ok(found);
    }
    let title = issue_title(dispatch.assignment());
    let body = format!("{}\n\n{marker}", dispatch.assignment().trim());
    create_issue(
        store,
        clock,
        project.id().as_str(),
        dispatch.bot().as_str(),
        &title,
        &body,
    )
}

fn dispatch_marker(id: &Id) -> String {
    format!("Dispatch: {id}")
}

fn issue_title(assignment: &str) -> String {
    let line = assignment
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(assignment);
    let mut cut: String = line.chars().take(80).collect();
    if cut.chars().count() < line.chars().count() {
        cut.push('…');
    }
    cut
}

/// What a dispatch that settled with changes owes the person right away: the
/// branch is pushed and a draft pull request is opened through the landing
/// port, recorded on the dispatch and linked on its issue, with a journal
/// entry in the executing bot's thread. Questions do not prevent a draft;
/// an investigation that changed nothing has nothing to open. A push or `gh` the machine
/// refuses degrades honestly: the settle stands, nothing is recorded on the
/// dispatch, the typed reason lands in the journal, and the retry belongs to
/// the person through the landing routes. The draft is never marked ready
/// and never merged; only the person decides that.
pub fn settle_dispatch_changes(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    landing: &dyn Landing,
    dispatch: &Dispatch,
) -> Result<Option<Dispatch>, UseCaseError> {
    let Some(result) = dispatch.result() else {
        return Ok(None);
    };
    if dispatch.state() != DispatchState::Settled
        || result.changed().is_empty()
    {
        return Ok(None);
    }
    let opened = match open_dispatch_pull(store, clock, landing, dispatch.id().as_str()) {
        Ok(opened) => opened,
        Err(error) => {
            let kind = match &error {
                UseCaseError::Landing(LandingError::GitHub(crate::GitHubError::GhMissing)) => "gh_missing",
                UseCaseError::Landing(LandingError::GitHub(crate::GitHubError::NotLoggedIn)) => "gh_not_logged_in",
                UseCaseError::Landing(LandingError::GitHub(crate::GitHubError::NotFound)) => "github_not_found",
                UseCaseError::Landing(LandingError::GitHub(crate::GitHubError::Refused(_))) => "github_refused",
                UseCaseError::Landing(LandingError::Refused(_)) => "landing_refused",
                _ => "dispatch_error",
            };
            journal_dispatch_pull(store, clock, dispatch, None, &format!("{kind}: {error}"))?;
            return Ok(None);
        }
    };
    link_dispatch_pull(store, clock, &opened)?;
    Ok(Some(opened))
}

fn link_dispatch_pull(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    opened: &Dispatch,
) -> Result<(), UseCaseError> {
    if let (Some(project), Some(issue), Some(pull)) =
        (opened.project(), opened.issue(), opened.pull())
    {
        loop {
            let expected = store.issue(project, issue)?;
            let mut record = expected.clone();
            record.link_pull_request(pull.url())?;
            if store.save_issue_if_unchanged(project, &expected, &record)? {
                break;
            }
        }
        journal_dispatch_pull(store, clock, opened, Some(pull.url()), "")?;
    }
    Ok(())
}

/// Reconciles already-open drafts without pushing or creating a new pull.
pub fn reconcile_dispatch_pulls(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    landing: &dyn Landing,
) -> Result<(), UseCaseError> {
    for mut dispatch in store.dispatches()? {
        if dispatch.state() != DispatchState::Settled
            || !dispatch.result().is_some_and(|result| !result.changed().is_empty())
        {
            continue;
        }
        if dispatch.pull().is_none() {
            let (Some(branch), Some(project)) = (dispatch.branch(), dispatch.project()) else {
                continue;
            };
            let project = store.project(project)?;
            let Ok(Some(pull)) = landing.find_draft(project.roots(), branch) else {
                continue;
            };
            let issue = issue_for_pull(store, clock, &project, &dispatch)?;
            dispatch.tie(issue.id().clone())?;
            dispatch.record_pull(pull.url, pull.number)?;
            dispatch = store.save_dispatch(&dispatch)?;
        }
        link_dispatch_pull(store, clock, &dispatch)?;
    }
    Ok(())
}

/// The journal entry a settle owes its dispatch's conversation for its draft:
/// the pull request that was opened, or the typed reason none could be.
/// Appended once per dispatch and outcome, so a restart cannot duplicate it.
fn journal_dispatch_pull(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    dispatch: &Dispatch,
    opened: Option<&str>,
    refused: &str,
) -> Result<(), UseCaseError> {
    let thread = executing_thread(store, clock, dispatch)?;
    let (prefix, state, text) = match opened {
        Some(url) => (
            "dispatch-pull",
            "pull_opened",
            format!("Draft pull request opened: {url}"),
        ),
        None => (
            "dispatch-pull-refused",
            "pull_refused",
            format!("Draft pull request not opened: {refused}"),
        ),
    };
    let id = derived_id(prefix, &[dispatch.id().as_str()])?;
    let entry = Entry::new(id, clock.now(), Role::System, &text)?
        .with_work(Some(dispatch.id().clone()))
        .with_work_state(Some(state.to_string()));
    store.append_entry_once(dispatch.bot(), &thread, &entry)?;
    Ok(())
}

fn pull_body(dispatch: &Dispatch, issue: &str) -> String {
    let mut body = format!("Issue: {issue}\n");
    if let Some(result) = dispatch.result() {
        body.push('\n');
        body.push_str(result.summary());
        body.push('\n');
    }
    body.push_str(&format!(
        "\nDispatch {} on {}.\nDraft only: not marked ready, not merged.\n",
        dispatch.id(),
        dispatch.branch().unwrap_or("")
    ));
    body
}

/// Marks a dispatch cancelled. The engine handle, when the daemon still has one,
/// is stopped by the caller; this record is what the person reads afterwards.
pub fn cancel_dispatch(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    id: &str,
    reason: &str,
) -> Result<Dispatch, UseCaseError> {
    let mut dispatch = store.dispatch(&Id::parse(id)?)?;
    dispatch.cancel(if reason.trim().is_empty() {
        "cancelled by the person"
    } else {
        reason
    })?;
    let elapsed = clock
        .now()
        .millis()
        .saturating_sub(dispatch.at().millis());
    let dispatch = dispatch.with_duration_ms(Some(elapsed));
    let dispatch = store.save_dispatch(&dispatch)?;
    report_terminal_at(store, None, &dispatch)?;
    Ok(dispatch)
}

/// Rewrites one bot's catch-up from durable facts and returns what it says.
///
/// Nothing model-written: what changed since the last catch-up (the newest line),
/// what is still waiting, and what is filed. The line on home costs nothing and
/// cannot flatter itself.
pub fn catch_up(
    store: &dyn ProjectStore,
    clock: &dyn Clock,
    bot: &str,
) -> Result<String, UseCaseError> {
    let bot = store.bot(&Id::parse(bot)?)?;
    let since = store.catch_up(bot.id())?.and_then(|known| known.at);
    let named = store.threads()?;
    let mut entries = 0usize;
    let mut newest: Option<Entry> = None;
    let mut open: Vec<Ask> = Vec::new();
    for thread in named.iter().filter(|named| named.bot == *bot.id()) {
        for entry in store.thread(&thread.bot, &thread.thread)?.entries() {
            if since.is_none_or(|at| entry.at() > at) {
                entries += 1;
                if newest.as_ref().is_none_or(|known| entry.at() >= known.at()) {
                    newest = Some(entry.clone());
                }
            }
        }
        open.extend(
            store
                .asks(&thread.bot, &thread.thread)?
                .into_iter()
                .filter(|ask| ask.resolution().is_open()),
        );
    }
    open.sort_by_key(|ask| ask.at());

    let mut lines: Vec<String> = Vec::new();
    if entries > 0 {
        let newest = newest.map(|entry| {
            let text = entry.text();
            let text = if text.trim().is_empty() {
                entry.parts().first().map(Part::summary).unwrap_or_default()
            } else {
                text
            };
            first_line(&text)
        });
        lines.push(match newest {
            Some(line) => format!(
                "{entries} new {} since you were last here; newest: {line}",
                if entries == 1 { "entry" } else { "entries" }
            ),
            None => format!("{entries} new entries since you were last here"),
        });
    }
    if let Some(oldest) = open.first() {
        lines.push(format!(
            "{} {} waiting, oldest {}: {}",
            open.len(),
            if open.len() == 1 { "ask" } else { "asks" },
            age(clock.now(), oldest.at()),
            first_line(oldest.title())
        ));
    }
    let mut open_issues = 0usize;
    for project in store.projects()? {
        if !bot.may_act_in(&project) {
            continue;
        }
        open_issues += store
            .issues(project.id())?
            .iter()
            .filter(|issue| issue.status().is_open())
            .count();
    }
    if open_issues > 0 {
        lines.push(format!(
            "{open_issues} {} open",
            if open_issues == 1 { "issue" } else { "issues" }
        ));
    }
    let finished: Vec<Dispatch> = store
        .dispatches()?
        .into_iter()
        .filter(|dispatch| dispatch.bot() == bot.id() && dispatch.state().is_terminal())
        .collect();
    if !finished.is_empty() {
        lines.push(format!("{} dispatches finished", finished.len()));
    }
    if lines.is_empty() {
        lines.push(NOTHING_CHANGED.to_string());
    }
    let text = lines.join("\n");
    store.save_catch_up(bot.id(), &text)?;
    Ok(text)
}

/// What a catch-up says when its facts hold nothing: the sentence every catch-up
/// starts with. It is a claim of stillness, not news.
pub const NOTHING_CHANGED: &str = "Nothing has changed since you were last here.";

fn is_news(catch_up: &str) -> bool {
    let catch_up = catch_up.trim();
    !catch_up.is_empty() && catch_up != NOTHING_CHANGED
}

/// The line home opens with, made to agree with the band beneath it.
///
/// A bot's catch-up is rewritten when one of its own turns settles, so a project
/// bot's turn leaves the root's file behind, still saying
/// nothing has changed while the band under it holds rows. The band is composed
/// on this read and is the newer truth: a still line takes the band's count.
fn change_line(stored: String, changed: &HomeChanged) -> String {
    if is_news(&stored) {
        return stored;
    }
    let bots = changed
        .bots
        .iter()
        .filter(|bot| is_news(&bot.catch_up))
        .count();
    let dispatches = changed.dispatches.len();
    if bots + dispatches == 0 {
        return stored;
    }
    let mut parts: Vec<String> = Vec::new();
    if bots > 0 {
        parts.push(format!("{bots} {} with news", counted(bots, "bot", "bots")));
    }
    if dispatches > 0 {
        parts.push(format!(
            "{dispatches} {}",
            counted(dispatches, "dispatch", "dispatches")
        ));
    }
    format!("{} since you were last here.", joined(&parts))
}

fn counted<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

fn joined(parts: &[String]) -> String {
    match parts.len() {
        0 => String::new(),
        1 => parts[0].clone(),
        n => format!("{} and {}", parts[..n - 1].join(", "), parts[n - 1]),
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let mut cut: String = line.chars().take(160).collect();
    if cut.len() < line.len() {
        cut.push('…');
    }
    cut
}

fn age(now: Timestamp, then: Timestamp) -> String {
    let millis = now.millis().saturating_sub(then.millis());
    let minutes = millis / 60_000;
    match minutes {
        0 => "less than a minute".to_string(),
        1 => "a minute".to_string(),
        minutes if minutes < 60 => format!("{minutes} minutes"),
        _ => {
            let hours = minutes / 60;
            if hours == 1 {
                "an hour".to_string()
            } else {
                format!("{hours} hours")
            }
        }
    }
}

/// One band of home: the root bot's own line.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeRoot {
    pub bot: Id,
    pub catch_up: String,
    pub updated_at: Option<Timestamp>,
}

/// What needs the person: asks answerable in place, and proposals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HomeNeeds {
    pub asks: Vec<OpenAsk>,
    pub proposals: Vec<Proposal>,
}

/// One bot with its catch-up, as the "what changed" band shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeBot {
    pub bot: Id,
    pub name: String,
    pub kind: BotKind,
    /// The fact of its avatar, never the bytes: whether there is one, and what
    /// it is. The bytes are one route away.
    pub avatar: Option<Avatar>,
    pub catch_up: String,
    pub updated_at: Option<Timestamp>,
}

/// A plan waiting on a decision.
#[derive(Debug, Clone, PartialEq)]
pub struct HomePlan {
    pub project: Id,
    pub plan: Id,
    pub title: String,
    pub gate: Gate,
}

/// What changed: per-bot catch-ups, dispatches and plan gates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HomeChanged {
    pub bots: Vec<HomeBot>,
    pub dispatches: Vec<Dispatch>,
    pub plans: Vec<HomePlan>,
}

/// One conversation row: which bot holds it, where it runs, and how it read last.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeThread {
    pub thread: Id,
    pub bot: Id,
    pub bot_kind: BotKind,
    pub project: Option<Id>,
    pub status: Activity,
    pub open_asks: usize,
    /// Entries landed since the person last saw the thread.
    pub unread: ThreadUnread,
    /// The newest entry: when, who, and its first line.
    pub last: Option<(Timestamp, Role, String)>,
}

/// Home: everything the person needs in one read. Three bands, composed from
/// durable facts and the live projection; no model call and no new truth.
#[derive(Debug, Clone, PartialEq)]
pub struct Home {
    pub root: Option<HomeRoot>,
    pub needs: HomeNeeds,
    pub changed: HomeChanged,
    pub threads: Vec<HomeThread>,
    pub projects: Vec<HomeProject>,
    pub suggestions: Vec<HomeSuggestion>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HomeProject {
    pub project: Project,
    pub issues: Vec<HomeIssue>,
    /// The project's Done issues, newest completion first, capped per project.
    pub recently_completed: Vec<Issue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HomeIssue {
    pub issue: Issue,
    pub dispatch_running: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HomeSuggestion {
    pub kind: &'static str,
    pub project: Id,
    pub issue: Id,
    pub ask: OpenAsk,
}

static HOME_ASK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn mission_home(
    store: &dyn ProjectStore,
    live: &Live,
    clock: &dyn Clock,
) -> Result<Home, UseCaseError> {
    let _guard = HOME_ASK_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut home = home(store, live)?;
    let Some(root) = home.root.as_ref() else {
        return Ok(home);
    };
    let root_id = root.bot.clone();
    let threads = store.threads()?;
    let Some(thread) = threads
        .iter()
        .find(|thread| thread.bot == root_id && thread.project.is_none())
        .or_else(|| threads.iter().find(|thread| thread.bot == root_id))
    else {
        return Ok(home);
    };
    let mut existing = store.asks(&root_id, &thread.thread)?;
    home.needs
        .asks
        .retain(|ask| ask.bot != root_id || !ask.ask.id().as_str().starts_with("home-issue-"));
    let mut seen = std::collections::HashSet::new();
    for project in &home.projects {
        for row in &project.issues {
            let issue = &row.issue;
            let busy = home.changed.dispatches.iter().any(|dispatch| {
                dispatch.project() == Some(project.project.id())
                    && dispatch.issue() == Some(issue.id())
                    && !dispatch.state().is_terminal()
            });
            if issue.assignee().is_none() && !busy {
                let mut hash = 0x6c62272e07bb014262b821756295c58du128;
                for byte in project
                    .project
                    .id()
                    .as_str()
                    .bytes()
                    .chain([0])
                    .chain(issue.id().as_str().bytes())
                {
                    hash ^= u128::from(byte);
                    hash = hash.wrapping_mul(0x0000000001000000000000000000013bu128);
                }
                let id = Id::parse(format!("home-issue-{hash:032x}"))?;
                let ask = if let Some(ask) = existing.iter().find(|ask| ask.id() == &id) {
                    ask.clone()
                } else {
                    let ask = Ask::new(
                        id,
                        clock.now(),
                        "Who should work on this issue?",
                        Some(issue.title().to_string()),
                        vec!["Assign a bot".into(), "Leave it".into()],
                    )?;
                    store.save_ask(&root_id, &thread.thread, &ask)?;
                    existing.push(ask.clone());
                    ask
                };
                if ask.resolution().is_open() {
                    let open = OpenAsk {
                        bot: root_id.clone(),
                        project: thread.project.clone(),
                        thread: thread.thread.clone(),
                        ask,
                    };
                    if !home
                        .needs
                        .asks
                        .iter()
                        .any(|known| known.bot == open.bot && known.ask.id() == open.ask.id())
                    {
                        home.needs.asks.push(open.clone());
                    }
                    home.suggestions.push(HomeSuggestion {
                        kind: "unworked_issue",
                        project: project.project.id().clone(),
                        issue: issue.id().clone(),
                        ask: open,
                    });
                }
            }
            for notice in issue
                .notices()
                .iter()
                .filter(|notice| notice.key().starts_with("check:"))
            {
                if let Some(ask) = home
                    .needs
                    .asks
                    .iter()
                    .find(|ask| ask.bot == root_id && ask.ask.id() == notice.ask())
                    && seen.insert(notice.ask().clone())
                {
                    home.suggestions.push(HomeSuggestion {
                        kind: "failing_check",
                        project: project.project.id().clone(),
                        issue: issue.id().clone(),
                        ask: ask.clone(),
                    });
                }
            }
        }
    }
    if let Some(row) = home
        .threads
        .iter_mut()
        .find(|row| row.bot == root_id && row.thread == thread.thread)
    {
        row.open_asks = store
            .asks(&root_id, &thread.thread)?
            .iter()
            .filter(|ask| ask.resolution().is_open())
            .count();
        row.status = live::activity(&live.view(&root_id, &thread.thread), row.open_asks);
    }
    Ok(home)
}

/// How many recently completed issues each project shows on home.
const RECENTLY_COMPLETED_LIMIT: usize = 10;

/// A project's Done issues, newest completion first, ties by id; legacy Done
/// issues with no completion time sort last by id. Canceled issues are not
/// completions.
fn recently_completed_issues(issues: &[Issue]) -> Vec<Issue> {
    let mut done: Vec<Issue> = issues
        .iter()
        .filter(|issue| issue.status() == IssueStatus::Done)
        .cloned()
        .collect();
    done.sort_by(|a, b| match (a.completed_at(), b.completed_at()) {
        (Some(left), Some(right)) => right.cmp(&left).then_with(|| a.id().cmp(b.id())),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.id().cmp(b.id()),
    });
    done.truncate(RECENTLY_COMPLETED_LIMIT);
    done
}

/// Composes home.
pub fn home(store: &dyn ProjectStore, live: &Live) -> Result<Home, UseCaseError> {
    let bots = bots(store)?;
    let root = bots.iter().find(|bot| bot.is_root()).cloned();

    let mut needs = HomeNeeds {
        asks: open_asks(store)?,
        proposals: Vec::new(),
    };
    if let Some(root) = &root {
        needs.proposals = store.proposals(root.id())?;
    }

    let mut changed = HomeChanged::default();
    for bot in bots.iter().filter(|bot| !bot.is_root()) {
        let known = store.catch_up(bot.id())?;
        let catch_up = known
            .as_ref()
            .map(|known| known.text.clone())
            .unwrap_or_default();
        changed.bots.push(HomeBot {
            bot: bot.id().clone(),
            name: bot.name().to_string(),
            kind: bot.kind(),
            avatar: store.avatar(bot.id())?,
            // A bot with nothing to report is not a row: the window draws a row
            // per non-empty catch-up, and a row that says nothing changed would
            // put the band's own list against its summary.
            catch_up: if is_news(&catch_up) {
                catch_up
            } else {
                String::new()
            },
            updated_at: known.and_then(|known| known.at),
        });
    }
    changed
        .bots
        .sort_by_key(|bot| std::cmp::Reverse(bot.updated_at));
    changed.dispatches = store.dispatches()?;
    changed
        .dispatches
        .sort_by_key(|dispatch| std::cmp::Reverse(dispatch.at()));
    let mut projects = Vec::new();
    for project in store.projects()? {
        for plan in store.plans(project.id())? {
            if plan.gate() == Gate::Open {
                changed.plans.push(HomePlan {
                    project: project.id().clone(),
                    plan: plan.id().clone(),
                    title: plan.title().to_string(),
                    gate: plan.gate(),
                });
            }
        }
        let all_issues = store.issues(project.id())?;
        let recently_completed = recently_completed_issues(&all_issues);
        let issues = all_issues
            .into_iter()
            .filter(|issue| issue.status().is_open())
            .map(|issue| {
                let dispatch_running = changed.dispatches.iter().any(|dispatch| {
                    dispatch.project() == Some(project.id())
                        && dispatch.issue() == Some(issue.id())
                        && dispatch.state() == monkey_domain::DispatchState::Running
                });
                HomeIssue {
                    issue,
                    dispatch_running,
                }
            })
            .collect();
        projects.push(HomeProject {
            project,
            issues,
            recently_completed,
        });
    }

    let mut rows: Vec<HomeThread> = Vec::new();
    for named in store.threads()? {
        let bot = bots.iter().find(|bot| bot.id() == &named.bot);
        let open_asks = store
            .asks(&named.bot, &named.thread)?
            .iter()
            .filter(|ask| ask.resolution().is_open())
            .count();
        let status = live::activity(&live.view(&named.bot, &named.thread), open_asks);
        let unread = store.thread_unread(&named.bot, &named.thread)?;
        let last = None;
        rows.push(HomeThread {
            bot: named.bot,
            bot_kind: bot.map(Bot::kind).unwrap_or(BotKind::Specialist),
            project: named.project,
            thread: named.thread,
            status,
            open_asks,
            unread,
            last,
        });
    }
    // Grouped by bot with the root bot's conversation first: the person's one
    // conversation is a keystroke away.
    let order = |bot: &Id| -> usize {
        bots.iter()
            .position(|known| known.id() == bot)
            .unwrap_or(usize::MAX)
    };
    rows.sort_by_key(|row| {
        (
            row.bot_kind != BotKind::Root,
            order(&row.bot),
            row.last.as_ref().map(|last| last.0.millis()).unwrap_or(0),
        )
    });

    let root_line = root.as_ref().map(|root| {
        let known = store.catch_up(root.id()).ok().flatten();
        HomeRoot {
            bot: root.id().clone(),
            catch_up: change_line(NOTHING_CHANGED.to_string(), &changed),
            updated_at: known.and_then(|known| known.at),
        }
    });

    Ok(Home {
        root: root_line,
        needs,
        changed,
        threads: rows,
        projects,
        suggestions: Vec::new(),
    })
}

/// The rules a turn is built from, as the daemon can print them.
pub fn rules(
    store: &dyn ProjectStore,
    bot: &str,
    project: Option<&str>,
) -> Result<BotRules, UseCaseError> {
    let bot = store.bot(&Id::parse(bot)?)?;
    let project = match project {
        Some(id) => Some(store.project(&Id::parse(id)?)?),
        None => None,
    };
    turn_rules(store, &bot, project.as_ref())
}

/// Sets the bot's own `AGENTS.md`. The person asked for this write, so text
/// that is already there is replaced. Creating a bot does not do that.
pub fn set_bot_agents(store: &dyn ProjectStore, bot: &str, text: &str) -> Result<(), UseCaseError> {
    let id = Id::parse(bot)?;
    store.bot(&id)?;
    store.save_agents(&id, text)?;
    Ok(())
}

/// Whether a plan may be implemented: only an approved plan may.
pub fn may_implement(plan: &Plan) -> bool {
    matches!(plan.gate(), Gate::Approved)
}

pub fn now(clock: &dyn Clock) -> Timestamp {
    clock.now()
}
