//! A dispatch: background work handed to a bot, with a terminal state.
//!
//! A dispatch is one engine `task` item — an assignment, a typed result, and no
//! conversation. It never asks the person anything, and once it is finished
//! nothing in the app may make it live again.

use crate::{DomainError, Id, RouteRecord, Timestamp};

/// Where a dispatch stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchState {
    /// Filed, not yet handed to the engine.
    Queued,
    /// The engine is working on it.
    Running,
    /// It yielded its result.
    Settled,
    /// It failed.
    Failed,
    /// The person or the daemon stopped it.
    Cancelled,
}

impl DispatchState {
    pub fn as_str(self) -> &'static str {
        match self {
            DispatchState::Queued => "queued",
            DispatchState::Running => "running",
            DispatchState::Settled => "settled",
            DispatchState::Failed => "failed",
            DispatchState::Cancelled => "cancelled",
        }
    }

    /// The two words an earlier build wrote for this state are read as the
    /// states they became: `pending` is `queued`, `done` is `settled`.
    pub fn parse(value: &str) -> Option<DispatchState> {
        match value.trim() {
            "queued" | "pending" => Some(DispatchState::Queued),
            "running" => Some(DispatchState::Running),
            "settled" | "done" => Some(DispatchState::Settled),
            "failed" => Some(DispatchState::Failed),
            "cancelled" | "canceled" => Some(DispatchState::Cancelled),
            _ => None,
        }
    }

    /// A dispatch is over when it will never do anything again.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            DispatchState::Settled | DispatchState::Failed | DispatchState::Cancelled
        )
    }
}

/// The engine's own handles on a dispatch: the session the work ran in, the
/// subagent that did it, and where the engine keeps that subagent's transcript.
///
/// They point at omp's records; they are never read as domain truth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchEngine {
    session: String,
    agent: Option<String>,
    session_file: Option<String>,
}

impl DispatchEngine {
    /// Names the engine session before the subagent exists: a dispatch is
    /// running the moment its harness is spawned, and the agent id follows.
    pub fn new(session: impl Into<String>) -> Result<DispatchEngine, DomainError> {
        let session = session.into().trim().to_string();
        if session.is_empty() {
            return Err(DomainError::invalid(
                "a dispatch's engine session cannot be empty",
            ));
        }
        Ok(DispatchEngine {
            session,
            agent: None,
            session_file: None,
        })
    }

    /// Rebuilds an engine reference read from storage.
    pub fn restore(
        session: impl Into<String>,
        agent: Option<String>,
        session_file: Option<String>,
    ) -> Result<DispatchEngine, DomainError> {
        let mut engine = DispatchEngine::new(session)?;
        engine.agent = agent.filter(|agent| !agent.trim().is_empty());
        engine.session_file = session_file.filter(|file| !file.trim().is_empty());
        Ok(engine)
    }

    /// Records the subagent the engine actually spawned, once it says.
    pub fn with_agent(mut self, agent: impl Into<String>, session_file: Option<String>) -> Self {
        let agent = agent.into().trim().to_string();
        if !agent.is_empty() {
            self.agent = Some(agent);
        }
        self.session_file = session_file.filter(|file| !file.trim().is_empty());
        self
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    pub fn session_file(&self) -> Option<&str> {
        self.session_file.as_deref()
    }
}

/// What a piece of dispatch evidence shows: before and after images for
/// visual work, before and after diagrams for backend work, before and after
/// proof for a bug fix, or a typed note the daemon writes when an artifact was
/// absent or cut by a cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    ImageBefore,
    ImageAfter,
    DiagramBefore,
    DiagramAfter,
    ProofBefore,
    ProofAfter,
    Note,
}

impl EvidenceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EvidenceKind::ImageBefore => "image_before",
            EvidenceKind::ImageAfter => "image_after",
            EvidenceKind::DiagramBefore => "diagram_before",
            EvidenceKind::DiagramAfter => "diagram_after",
            EvidenceKind::ProofBefore => "proof_before",
            EvidenceKind::ProofAfter => "proof_after",
            EvidenceKind::Note => "note",
        }
    }

    pub fn parse(value: &str) -> Option<EvidenceKind> {
        match value.trim() {
            "image_before" => Some(EvidenceKind::ImageBefore),
            "image_after" => Some(EvidenceKind::ImageAfter),
            "diagram_before" => Some(EvidenceKind::DiagramBefore),
            "diagram_after" => Some(EvidenceKind::DiagramAfter),
            "proof_before" => Some(EvidenceKind::ProofBefore),
            "proof_after" => Some(EvidenceKind::ProofAfter),
            "note" => Some(EvidenceKind::Note),
            _ => None,
        }
    }

    /// Image kinds name a file artifact; diagrams, proof and notes are inline.
    pub fn is_image(self) -> bool {
        matches!(self, EvidenceKind::ImageBefore | EvidenceKind::ImageAfter)
    }
}

/// Where an evidence item's content lives: a relative file path inside the
/// state root, or inline text for diagrams and proof excerpts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceContent {
    File(String),
    Text(String),
}

/// One piece of evidence attached to a dispatch's typed result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchEvidence {
    kind: EvidenceKind,
    label: String,
    content: EvidenceContent,
}

impl DispatchEvidence {
    pub fn new(
        kind: EvidenceKind,
        label: impl Into<String>,
        content: EvidenceContent,
    ) -> Result<DispatchEvidence, DomainError> {
        let label = label.into().trim().to_string();
        if label.is_empty() {
            return Err(DomainError::invalid("a piece of evidence needs a label"));
        }
        match (&content, kind.is_image()) {
            (EvidenceContent::File(_), false) => {
                return Err(DomainError::invalid(format!(
                    "{} evidence is inline text, not a file path",
                    kind.as_str()
                )));
            }
            (EvidenceContent::Text(_), true) => {
                return Err(DomainError::invalid(format!(
                    "{} evidence needs a file path",
                    kind.as_str()
                )));
            }
            _ => {}
        }
        let content = match content {
            EvidenceContent::File(path) => {
                let path = path.trim().to_string();
                if !is_relative_path(&path) {
                    return Err(DomainError::invalid(format!(
                        "evidence path must stay inside the state root: {path:?}"
                    )));
                }
                EvidenceContent::File(path)
            }
            EvidenceContent::Text(text) => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    return Err(DomainError::invalid("evidence text cannot be empty"));
                }
                EvidenceContent::Text(text)
            }
        };
        Ok(DispatchEvidence {
            kind,
            label,
            content,
        })
    }

    /// A file artifact (image before or after), named relative to the worktree
    /// until the daemon captures it into the state root.
    pub fn file(
        kind: EvidenceKind,
        label: impl Into<String>,
        path: impl Into<String>,
    ) -> Result<DispatchEvidence, DomainError> {
        DispatchEvidence::new(kind, label, EvidenceContent::File(path.into()))
    }

    /// Inline diagram or proof text, or a typed daemon note.
    pub fn text(
        kind: EvidenceKind,
        label: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<DispatchEvidence, DomainError> {
        DispatchEvidence::new(kind, label, EvidenceContent::Text(text.into()))
    }

    pub fn kind(&self) -> EvidenceKind {
        self.kind
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn content(&self) -> &EvidenceContent {
        &self.content
    }
}

/// A state-relative path with no traversal, root or empty component.
fn is_relative_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('\0')
    {
        return false;
    }
    path.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// What a settled dispatch yields: a record, not prose.
///
/// The shape is this record's, not the engine's: the engine is handed the
/// matching schema and the projection reads nothing it was not promised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchResult {
    summary: String,
    changed: Vec<String>,
    findings: Vec<String>,
    questions: Vec<String>,
    report: Option<String>,
    evidence: Vec<DispatchEvidence>,
}

impl DispatchResult {
    /// A result is a summary, what it changed, what it found, what it needs a
    /// person for, and where its own report lives.
    pub fn new(
        summary: impl Into<String>,
        changed: Vec<String>,
        findings: Vec<String>,
        questions: Vec<String>,
        report: Option<String>,
    ) -> Result<DispatchResult, DomainError> {
        let summary = summary.into().trim().to_string();
        if summary.is_empty() {
            return Err(DomainError::invalid(
                "a settled dispatch needs a summary of what it did",
            ));
        }
        Ok(DispatchResult {
            summary,
            changed: clean(changed),
            findings: clean(findings),
            questions: clean(questions),
            report: report
                .map(|report| report.trim().to_string())
                .filter(|report| !report.is_empty()),
            evidence: Vec::new(),
        })
    }

    /// Attaches the before/after evidence the result carries, if any.
    pub fn with_evidence(mut self, evidence: Vec<DispatchEvidence>) -> DispatchResult {
        self.evidence = evidence;
        self
    }

    pub fn evidence(&self) -> &[DispatchEvidence] {
        &self.evidence
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// The summary's first line, cut to 160 characters: one row on home.
    pub fn summary_line(&self) -> String {
        let line = self
            .summary
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default();
        let mut cut: String = line.chars().take(160).collect();
        if cut.chars().count() < line.chars().count() {
            cut.push('…');
        }
        cut
    }

    pub fn changed(&self) -> &[String] {
        &self.changed
    }

    pub fn findings(&self) -> &[String] {
        &self.findings
    }

    /// What the agent needed a person for. A dispatch never asks mid-flight, so
    /// its questions arrive here and become asks in the owning bot's thread.
    pub fn questions(&self) -> &[String] {
        &self.questions
    }

    /// The report the agent wrote for itself, when it named one.
    pub fn report(&self) -> Option<&str> {
        self.report.as_deref()
    }
}

/// Trims the entries and drops the blank ones: an empty bullet is noise, not a
/// finding, and rejecting the whole dispatch over one would waste the work.
fn clean(entries: Vec<String>) -> Vec<String> {
    entries
        .into_iter()
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect()
}

/// A draft pull request opened from a dispatch's branch. The number is GitHub's,
/// and the url is the one `gh` printed. Neither is invented here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchPull {
    url: String,
    number: u64,
}

impl DispatchPull {
    pub fn new(url: impl Into<String>, number: u64) -> Result<DispatchPull, DomainError> {
        let url = url.into().trim().to_string();
        if url.is_empty() {
            return Err(DomainError::invalid("a pull request needs a url"));
        }
        if number == 0 {
            return Err(DomainError::invalid("a pull request number starts at 1"));
        }
        Ok(DispatchPull { url, number })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn number(&self) -> u64 {
        self.number
    }
}

/// A remembered person acknowledgement of one exact completion revision.
///
/// It sits beside the dispatch as audit evidence: recording it changes no
/// dispatch state, issue, pull request, ask or branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchAcknowledgement {
    bot: Id,
    dispatch: Id,
    revision: u64,
    acknowledged_at: Timestamp,
}

impl DispatchAcknowledgement {
    pub fn new(
        bot: Id,
        dispatch: Id,
        revision: u64,
        acknowledged_at: Timestamp,
    ) -> DispatchAcknowledgement {
        DispatchAcknowledgement {
            bot,
            dispatch,
            revision,
            acknowledged_at,
        }
    }

    pub fn bot(&self) -> &Id {
        &self.bot
    }

    pub fn dispatch(&self) -> &Id {
        &self.dispatch
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn acknowledged_at(&self) -> Timestamp {
        self.acknowledged_at
    }
}

/// One piece of background work: who took it, from which conversation, and what
/// came back.
///
/// Landing is a later choice, not a state change. The work stays on its branch.
/// `applied` records that those changes were copied into the project folder.
/// `issue` is the unit of work the draft pull request belongs to, when one has
/// been tied. `pull` is that draft, once it has been opened. A finished
/// dispatch never becomes live again because of either.
#[derive(Debug, Clone, PartialEq)]
pub struct Dispatch {
    id: Id,
    bot: Id,
    thread: Option<Id>,
    project: Option<Id>,
    assignment: String,
    state: DispatchState,
    at: Timestamp,
    engine: Option<DispatchEngine>,
    branch: Option<String>,
    artifact: Option<String>,
    cost: Option<f64>,
    result: Option<DispatchResult>,
    reason: Option<String>,
    issue: Option<Id>,
    applied: bool,
    pull: Option<DispatchPull>,
    route: Option<RouteRecord>,
    duration_ms: Option<u64>,
    /// Monotonic revision of this record's persisted content. The store bumps
    /// it whenever a save changes any content field, so an acknowledgement can
    /// name the exact completion the person saw without relying on a hash.
    revision: u64,
}

impl Dispatch {
    pub const TIMEOUT_REASON_PREFIX: &'static str = "dispatch timed out";

    /// Files a dispatch. It starts queued and has nothing to show yet.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        id: Id,
        bot: Id,
        thread: Option<Id>,
        project: Option<Id>,
        assignment: impl Into<String>,
        at: Timestamp,
    ) -> Result<Dispatch, DomainError> {
        let assignment = assignment.into().trim().to_string();
        if assignment.is_empty() {
            return Err(DomainError::invalid("a dispatch needs an assignment"));
        }
        Ok(Dispatch {
            id,
            bot,
            thread,
            project,
            assignment,
            state: DispatchState::Queued,
            at,
            engine: None,
            branch: None,
            artifact: None,
            cost: None,
            result: None,
            reason: None,
            issue: None,
            applied: false,
            pull: None,
            route: None,
            duration_ms: None,
            revision: 0,
        })
    }

    /// Rebuilds a dispatch read from storage, checking the same invariants.
    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        id: Id,
        bot: Id,
        thread: Option<Id>,
        project: Option<Id>,
        assignment: impl Into<String>,
        state: DispatchState,
        at: Timestamp,
        engine: Option<DispatchEngine>,
        branch: Option<String>,
        artifact: Option<String>,
        cost: Option<f64>,
        result: Option<DispatchResult>,
        reason: Option<String>,
    ) -> Result<Dispatch, DomainError> {
        let mut dispatch = Dispatch::start(id, bot, thread, project, assignment, at)?;
        if state.is_terminal() && result.is_some() && state != DispatchState::Settled {
            return Err(DomainError::invalid(format!(
                "a {} dispatch cannot carry a result",
                state.as_str()
            )));
        }
        if state == DispatchState::Settled && result.is_none() {
            return Err(DomainError::invalid(
                "a settled dispatch must carry the result it yielded",
            ));
        }
        dispatch.state = state;
        dispatch.engine = engine;
        dispatch.branch = branch.filter(|branch| !branch.trim().is_empty());
        dispatch.artifact = artifact.filter(|artifact| !artifact.trim().is_empty());
        dispatch.cost = cost;
        dispatch.result = result;
        dispatch.reason = reason.filter(|reason| !reason.trim().is_empty());
        Ok(dispatch)
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn bot(&self) -> &Id {
        &self.bot
    }

    /// The conversation that handed the work over, when a person was behind it.
    pub fn thread(&self) -> Option<&Id> {
        self.thread.as_ref()
    }

    pub fn project(&self) -> Option<&Id> {
        self.project.as_ref()
    }

    pub fn assignment(&self) -> &str {
        &self.assignment
    }

    pub fn state(&self) -> DispatchState {
        self.state
    }

    pub fn at(&self) -> Timestamp {
        self.at
    }

    /// The engine session and subagent that carried it, once they exist.
    pub fn engine(&self) -> Option<&DispatchEngine> {
        self.engine.as_ref()
    }

    /// The worktree branch holding what the dispatch changed.
    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    /// Where the engine wrote the agent's own report file.
    pub fn artifact(&self) -> Option<&str> {
        self.artifact.as_deref()
    }

    pub fn cost(&self) -> Option<f64> {
        self.cost
    }

    pub fn result(&self) -> Option<&DispatchResult> {
        self.result.as_ref()
    }

    /// Why it failed or was cancelled.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Whether this dispatch ended because its configured time budget ran out.
    pub fn timed_out(&self) -> bool {
        self.state == DispatchState::Failed
            && self
                .reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with(Self::TIMEOUT_REASON_PREFIX))
    }

    pub fn recovery_choices(&self) -> Vec<&'static str> {
        if !self.timed_out() {
            return Vec::new();
        }
        let mut choices = Vec::new();
        if self.branch().is_some() {
            choices.push("review");
        }
        choices.push("retry_fresh");
        choices
    }

    /// The issue this work belongs to, when one has been tied. Absent until a
    /// person lands a draft, or until a caller tied one first.
    pub fn issue(&self) -> Option<&Id> {
        self.issue.as_ref()
    }

    /// Whether the branch's changes have been copied into the project folder.
    pub fn applied(&self) -> bool {
        self.applied
    }

    /// The draft pull request opened from the branch, once there is one.
    pub fn pull(&self) -> Option<&DispatchPull> {
        self.pull.as_ref()
    }

    /// Ties the work to an issue. A second tie to the same issue is the same
    /// fact. A different issue is a different piece of work, and is refused.
    pub fn tie(&mut self, issue: Id) -> Result<(), DomainError> {
        if let Some(existing) = &self.issue {
            if existing != &issue {
                return Err(DomainError::invalid(format!(
                    "dispatch {} is already tied to issue {existing}",
                    self.id
                )));
            }
            return Ok(());
        }
        self.issue = Some(issue);
        Ok(())
    }

    /// Records that the branch's changes were copied into the project folder.
    /// Only a settled dispatch has changes to copy, and a second copy is refused
    /// so a retry cannot write them twice.
    pub fn mark_applied(&mut self) -> Result<(), DomainError> {
        self.require_settled("applied")?;
        if self.applied {
            return Err(DomainError::invalid(format!(
                "dispatch {} was already applied",
                self.id
            )));
        }
        self.applied = true;
        Ok(())
    }

    /// Records the draft that was opened. The same url and number again is the
    /// record we already have. A different one is a second pull request, which
    /// a dispatch does not open.
    pub fn record_pull(&mut self, url: impl Into<String>, number: u64) -> Result<(), DomainError> {
        self.require_settled("opened as a pull request")?;
        let pull = DispatchPull::new(url, number)?;
        if let Some(existing) = &self.pull {
            if existing == &pull {
                return Ok(());
            }
            return Err(DomainError::invalid(format!(
                "dispatch {} already has pull request {}",
                self.id,
                existing.url()
            )));
        }
        self.pull = Some(pull);
        Ok(())
    }

    /// Rebuilds the landing a file stored. An old file has none of it. A
    /// dispatch that did not settle cannot claim it did.
    pub fn with_landing(
        mut self,
        applied: bool,
        pull: Option<DispatchPull>,
    ) -> Result<Dispatch, DomainError> {
        if self.state != DispatchState::Settled && (applied || pull.is_some()) {
            return Err(DomainError::invalid(format!(
                "a {} dispatch cannot carry a landing",
                self.state.as_str()
            )));
        }
        self.applied = applied;
        self.pull = pull;
        Ok(self)
    }

    /// Rebuilds an issue tie read from storage. Any state may carry one: the
    /// tie is not a landing, and landing still refuses work that did not settle.
    pub fn with_issue(mut self, issue: Option<Id>) -> Dispatch {
        self.issue = issue;
        self
    }

    /// Rebuilds the route record a file stored. An old file has none.
    pub fn with_route(mut self, route: Option<RouteRecord>) -> Dispatch {
        self.route = route;
        self
    }

    /// How routing chose the model for this dispatch, when routing was enabled.
    pub fn route(&self) -> Option<&RouteRecord> {
        self.route.as_ref()
    }

    /// How long the dispatch ran from filing to its terminal state. `None` while
    /// it is still live and on records written before durations were recorded.
    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Rebuilds the duration a file stored. An old file has none.
    pub fn with_duration_ms(mut self, duration_ms: Option<u64>) -> Dispatch {
        self.duration_ms = duration_ms;
        self
    }

    /// The persisted content revision, starting at 0 on records written before
    /// revisions were recorded and never reused after a content change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Rebuilds the content revision a file stored.
    pub fn with_revision(mut self, revision: u64) -> Dispatch {
        self.revision = revision;
        self
    }

    /// Whether two records hold the same product content. The content
    /// revision is storage metadata, so a change to any other field makes
    /// this false even when a stale copy carries the old revision.
    pub fn same_content(&self, other: &Dispatch) -> bool {
        self.id == other.id
            && self.bot == other.bot
            && self.thread == other.thread
            && self.project == other.project
            && self.assignment == other.assignment
            && self.state == other.state
            && self.at == other.at
            && self.engine == other.engine
            && self.branch == other.branch
            && self.artifact == other.artifact
            && self.cost == other.cost
            && self.result == other.result
            && self.reason == other.reason
            && self.issue == other.issue
            && self.applied == other.applied
            && self.pull == other.pull
            && self.route == other.route
            && self.duration_ms == other.duration_ms
    }

    /// Records the route decision before the engine is spawned.
    pub fn record_route(&mut self, route: RouteRecord) -> Result<(), DomainError> {
        if self.state.is_terminal() {
            return Err(DomainError::invalid(format!(
                "dispatch {} is {}, so it cannot be routed",
                self.id,
                self.state.as_str()
            )));
        }
        self.route = Some(route);
        Ok(())
    }

    fn require_settled(&self, verb: &str) -> Result<(), DomainError> {
        if self.state != DispatchState::Settled {
            return Err(DomainError::invalid(format!(
                "dispatch {} is {}, so it cannot be {verb}",
                self.id,
                self.state.as_str()
            )));
        }
        Ok(())
    }

    /// Hands the work to the engine: queued becomes running.
    pub fn begin(&mut self, engine: DispatchEngine) -> Result<(), DomainError> {
        self.move_to(DispatchState::Running, &[DispatchState::Queued])?;
        self.engine = Some(engine);
        Ok(())
    }

    /// Records the subagent the engine spawned for it. Only meaningful while
    /// running; a finished dispatch keeps what it ended with.
    pub fn bind(
        &mut self,
        agent: impl Into<String>,
        session_file: Option<String>,
    ) -> Result<(), DomainError> {
        let agent = agent.into().trim().to_string();
        if agent.is_empty() {
            return Err(DomainError::invalid("a dispatch's agent cannot be empty"));
        }
        if self.state != DispatchState::Running {
            return Err(DomainError::invalid(format!(
                "dispatch {} is {}, so it cannot bind an agent",
                self.id,
                self.state.as_str()
            )));
        }
        let session = self
            .engine
            .as_ref()
            .map(|engine| engine.session().to_string())
            .ok_or_else(|| {
                DomainError::invalid(format!(
                    "dispatch {} bound an agent before its session",
                    self.id
                ))
            })?;
        self.engine = Some(
            DispatchEngine::restore(session, Some(agent), session_file)
                .expect("a session that was already checked"),
        );
        Ok(())
    }

    /// Finishes a running dispatch with what it yielded.
    pub fn settle(
        &mut self,
        result: DispatchResult,
        cost: Option<f64>,
        branch: Option<String>,
        artifact: Option<String>,
    ) -> Result<(), DomainError> {
        self.move_to(DispatchState::Settled, &[DispatchState::Running])?;
        self.result = Some(result);
        self.branch = branch.filter(|branch| !branch.trim().is_empty());
        self.artifact = artifact.filter(|artifact| !artifact.trim().is_empty());
        if cost.is_some() {
            self.cost = cost;
        }
        Ok(())
    }

    /// Ends a dispatch that never settled, with the reason it did not.
    pub fn fail(
        &mut self,
        reason: impl Into<String>,
        cost: Option<f64>,
    ) -> Result<(), DomainError> {
        self.move_to(
            DispatchState::Failed,
            &[DispatchState::Queued, DispatchState::Running],
        )?;
        self.reason = Some(check_reason(reason.into())?);
        if cost.is_some() {
            self.cost = cost;
        }
        Ok(())
    }

    /// Ends a dispatch with a verified branch holding retained partial work.
    pub fn fail_with_branch(
        &mut self,
        reason: impl Into<String>,
        cost: Option<f64>,
        branch: Option<String>,
    ) -> Result<(), DomainError> {
        self.fail(reason, cost)?;
        self.branch = branch.filter(|branch| !branch.trim().is_empty());
        Ok(())
    }

    /// Stops a dispatch the person no longer wants. A settled or failed one is
    /// over: it cannot be cancelled after the fact.
    pub fn cancel(&mut self, reason: impl Into<String>) -> Result<(), DomainError> {
        self.move_to(
            DispatchState::Cancelled,
            &[DispatchState::Queued, DispatchState::Running],
        )?;
        self.reason = Some(check_reason(reason.into())?);
        Ok(())
    }

    /// The one place a state changes. A finished dispatch never moves again, so
    /// a late frame cannot revive work the person already saw end.
    fn move_to(&mut self, state: DispatchState, from: &[DispatchState]) -> Result<(), DomainError> {
        if self.state.is_terminal() {
            return Err(DomainError::invalid(format!(
                "dispatch {} is already {}",
                self.id,
                self.state.as_str()
            )));
        }
        if !from.contains(&self.state) {
            return Err(DomainError::invalid(format!(
                "dispatch {} cannot go from {} to {}",
                self.id,
                self.state.as_str(),
                state.as_str()
            )));
        }
        self.state = state;
        Ok(())
    }
}

fn check_reason(reason: String) -> Result<String, DomainError> {
    let reason = reason.trim().to_string();
    if reason.is_empty() {
        return Err(DomainError::invalid(
            "a dispatch that ends early says why it did",
        ));
    }
    Ok(reason)
}
