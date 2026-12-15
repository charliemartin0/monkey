//! A dispatch: background work handed to a bot, with a terminal state.
//!
//! A dispatch is one engine `task` item — an assignment, a typed result, and no
//! conversation. It never asks the person anything, and once it is finished
//! nothing in the app may make it live again.

use crate::{DomainError, Id, Timestamp};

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
        })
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

/// One piece of background work: who took it, from which conversation, and what
/// came back.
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
    /// The issue this dispatch is working, when the person handed it one.
    /// A later slice fills the pull request URL on that issue.
    issue: Option<Id>,
}

impl Dispatch {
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

    /// The issue this dispatch is working, when one was named.
    pub fn issue(&self) -> Option<&Id> {
        self.issue.as_ref()
    }

    /// Links the dispatch to the issue it is working. The same issue twice is
    /// fine; a different one is not. A later slice fills the pull request URL
    /// on the issue, not here.
    pub fn link_issue(&mut self, issue: Id) -> Result<(), DomainError> {
        if let Some(existing) = &self.issue {
            if existing != &issue {
                return Err(DomainError::invalid(format!(
                    "dispatch {} is already linked to issue {existing}",
                    self.id
                )));
            }
            return Ok(());
        }
        self.issue = Some(issue);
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
