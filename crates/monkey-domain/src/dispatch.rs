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
    Pending,
    /// The engine is working on it.
    Running,
    /// It yielded its result.
    Done,
    /// It failed.
    Failed,
    /// The person or the daemon stopped it.
    Cancelled,
}

impl DispatchState {
    pub fn as_str(self) -> &'static str {
        match self {
            DispatchState::Pending => "pending",
            DispatchState::Running => "running",
            DispatchState::Done => "done",
            DispatchState::Failed => "failed",
            DispatchState::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<DispatchState> {
        match value.trim() {
            "pending" => Some(DispatchState::Pending),
            "running" => Some(DispatchState::Running),
            "done" => Some(DispatchState::Done),
            "failed" => Some(DispatchState::Failed),
            "cancelled" => Some(DispatchState::Cancelled),
            _ => None,
        }
    }

    /// A dispatch is over when it will never do anything again.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            DispatchState::Done | DispatchState::Failed | DispatchState::Cancelled
        )
    }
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
    cost: Option<f64>,
    /// The typed result as the engine yielded it, kept as text: its shape is the
    /// assignment's schema, not this record's.
    result: Option<String>,
}

impl Dispatch {
    /// Files a dispatch. It starts pending and has no result.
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
            state: DispatchState::Pending,
            at,
            cost: None,
            result: None,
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
        cost: Option<f64>,
        result: Option<String>,
    ) -> Result<Dispatch, DomainError> {
        let mut dispatch = Dispatch::start(id, bot, thread, project, assignment, at)?;
        dispatch.state = state;
        dispatch.cost = cost;
        dispatch.result = result;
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

    pub fn cost(&self) -> Option<f64> {
        self.cost
    }

    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }

    /// Moves a live dispatch to another state. A finished dispatch never moves
    /// again, so a late frame cannot revive work the person already saw end.
    pub fn settle(
        &mut self,
        state: DispatchState,
        cost: Option<f64>,
        result: Option<String>,
    ) -> Result<(), DomainError> {
        if self.state.is_terminal() {
            return Err(DomainError::invalid(format!(
                "dispatch {} is already {}",
                self.id,
                self.state.as_str()
            )));
        }
        self.state = state;
        if cost.is_some() {
            self.cost = cost;
        }
        if result.is_some() {
            self.result = result;
        }
        Ok(())
    }
}
