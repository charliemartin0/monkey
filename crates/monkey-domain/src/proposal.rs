//! A proposal: the root bot suggesting a new bot, backed by what already
//! happened.
//!
//! A suggestion is only honest if it points at durable records, so a proposal is
//! refused without at least two evidence rows naming real entries, dispatches or
//! routines. The decision rides the ask the proposal carries.

use crate::{DomainError, Id, Timestamp};

/// How many rows of evidence a proposal needs before it may be raised.
pub const EVIDENCE_FLOOR: usize = 2;

/// What became of a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalState {
    /// Waiting for the person's answer to its ask.
    Open,
    /// Accepted: the bot it names was created.
    Accepted,
    /// Turned down, for this pattern, for good.
    Dismissed,
}

impl ProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalState::Open => "open",
            ProposalState::Accepted => "accepted",
            ProposalState::Dismissed => "dismissed",
        }
    }

    pub fn parse(value: &str) -> Option<ProposalState> {
        match value.trim() {
            "open" => Some(ProposalState::Open),
            "accepted" => Some(ProposalState::Accepted),
            "dismissed" => Some(ProposalState::Dismissed),
            _ => None,
        }
    }
}

/// A durable record a proposal points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceSource {
    /// One entry in one thread.
    Thread { thread: Id, entry: Id },
    /// One dispatch.
    Dispatch(Id),
    /// One routine, by the project it lives in and its name.
    Routine { project: Id, name: String },
}

/// One row of evidence: what happened, when, and how it read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub source: EvidenceSource,
    pub at: Timestamp,
    pub line: String,
}

impl Evidence {
    pub fn new(
        source: EvidenceSource,
        at: Timestamp,
        line: impl Into<String>,
    ) -> Result<Evidence, DomainError> {
        let line = line.into().trim().to_string();
        if line.is_empty() {
            return Err(DomainError::invalid("evidence needs a line"));
        }
        Ok(Evidence { source, at, line })
    }
}

/// The root bot's suggestion that a repeated process deserves its own bot.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    id: Id,
    pattern: String,
    evidence: Vec<Evidence>,
    charter: String,
    name: String,
    ask: Id,
    state: ProposalState,
    proposer: Option<Id>,
    created: Option<Timestamp>,
}

impl Proposal {
    /// Raises a proposal. Its pattern is a short stable key, and its evidence
    /// names at least two records so a suggestion is never a vibe.
    pub fn start(
        id: Id,
        pattern: impl Into<String>,
        evidence: Vec<Evidence>,
        charter: impl Into<String>,
        ask: Id,
    ) -> Result<Proposal, DomainError> {
        let pattern = pattern.into().trim().to_string();
        if pattern.is_empty() {
            return Err(DomainError::invalid("a proposal needs a pattern"));
        }
        if evidence.len() < EVIDENCE_FLOOR {
            return Err(DomainError::invalid(format!(
                "a proposal needs at least {EVIDENCE_FLOOR} rows of evidence"
            )));
        }
        let charter = charter.into().trim().to_string();
        if charter.is_empty() {
            return Err(DomainError::invalid("a proposal needs a charter draft"));
        }
        Ok(Proposal {
            id,
            name: pattern.clone(),
            pattern,
            evidence,
            charter,
            ask,
            state: ProposalState::Open,
            proposer: None,
            created: None,
        })
    }

    /// Rebuilds a proposal read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        pattern: impl Into<String>,
        evidence: Vec<Evidence>,
        charter: impl Into<String>,
        ask: Id,
        state: ProposalState,
    ) -> Result<Proposal, DomainError> {
        let mut proposal = Proposal::start(id, pattern, evidence, charter, ask)?;
        proposal.state = state;
        Ok(proposal)
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The short key that names the repeated process: dismissing one proposal
    /// dismisses the pattern.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn evidence(&self) -> &[Evidence] {
        &self.evidence
    }

    pub fn charter(&self) -> &str {
        &self.charter
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Result<Self, DomainError> {
        let name = name.into().trim().to_string();
        crate::Bot::start(
            self.id.clone(),
            &name,
            crate::BotKind::Specialist,
            &self.charter,
        )?;
        self.name = name;
        Ok(self)
    }

    /// The ask that carries the decision.
    pub fn ask(&self) -> &Id {
        &self.ask
    }

    pub fn state(&self) -> ProposalState {
        self.state
    }

    /// The bot that raised the proposal. Old proposal files get the bot whose
    /// folder holds them.
    pub fn proposer(&self) -> Option<&Id> {
        self.proposer.as_ref()
    }

    pub fn with_proposer(mut self, bot: Id) -> Proposal {
        self.proposer = Some(bot);
        self
    }

    /// When the proposal was raised. `None` for rows written before proposals
    /// carried a creation time.
    pub fn created(&self) -> Option<Timestamp> {
        self.created
    }

    pub fn with_created(mut self, at: Timestamp) -> Proposal {
        self.created = Some(at);
        self
    }

    pub fn resolve(&mut self, state: ProposalState) -> Result<(), DomainError> {
        if self.state != ProposalState::Open {
            return Err(DomainError::invalid(format!(
                "proposal {} is already {}",
                self.id,
                self.state.as_str()
            )));
        }
        if state == ProposalState::Open {
            return Err(DomainError::invalid("a proposal resolves to a decision"));
        }
        self.state = state;
        Ok(())
    }
}
