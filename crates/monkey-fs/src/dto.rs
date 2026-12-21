//! On-disk shapes. These are the adapter's own types: domain types never
//! serialize themselves.

use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use monkey_app::{Cost, StoreError};
use monkey_domain::{
    Annotation, AnnotationKind, Ask, AskResolution, Avatar, AvatarSource, Entry, Gate, Id, Issue,
    IssuePriority, IssueStatus, Part, Point, Project, Role, RootAnswer, RootAnswerAction,
    RootAnswerActionKind, RootAnswerItem, RootAnswerSection, RootAnswerSectionKind,
    RootAnswerSource, RootAnswerSourceKind, RootAnswerStatus, RootAnswerTarget, Series, SessionId,
    Timestamp, ToolStatus, ROOT_ANSWER_VERSION,
};

/// A project on disk, version 2: the bots that may act in it, default first.
///
/// Version 1 files carry `captains` instead; they are read once by the upgrade
/// and rewritten, with the old file kept beside itself as `project.toml.v1`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectDto {
    #[serde(default = "one")]
    pub version: u32,
    pub id: String,
    pub name: String,
    pub roots: Vec<String>,
    pub created: String,
    /// The bots allowed here, in order: the first one is the default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<String>,
    /// Version 1 only: the captains a project used to own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub captains: Vec<LegacyCaptainDto>,
    /// The shape before a captain carried threads: one captain, and one thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

fn one() -> u32 {
    1
}

/// A version 1 captain on disk: its id, its name, and the threads it owned.
#[derive(Debug, Serialize, Deserialize)]
pub struct LegacyCaptainDto {
    pub id: String,
    pub name: String,
    pub threads: Vec<LegacyThreadDto>,
}

/// A version 1 thread on disk: its id and the engine session it is bound to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LegacyThreadDto {
    /// A thread as version 1 wrote it.
    Session(LegacyThreadRecord),
    /// A thread written before threads carried a session: one plain id.
    Id(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyThreadRecord {
    pub id: String,
    pub session: String,
}

impl LegacyThreadDto {
    pub fn id(&self) -> &str {
        match self {
            LegacyThreadDto::Session(record) => &record.id,
            LegacyThreadDto::Id(id) => id,
        }
    }

    /// The session id, stored with the thread or derived once from its id for a
    /// thread written before sessions existed. The derivation is a UUIDv5, so every
    /// read of an old thread names the same session.
    pub fn session(&self) -> String {
        match self {
            LegacyThreadDto::Session(record) => record.session.clone(),
            LegacyThreadDto::Id(id) => {
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, id.as_bytes()).to_string()
            }
        }
    }
}

/// A bot on disk: its record, and the tunables its agent definition is projected
/// from. The record is the truth; the `.omp/agents` definition is generated.
#[derive(Debug, Serialize, Deserialize)]
pub struct BotDto {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub charter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_role: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<String>,
}

/// An avatar on disk: the record that says which file is current, and what made
/// it. The bytes live beside it, in the file named here.
#[derive(Debug, Serialize, Deserialize)]
pub struct AvatarDto {
    pub id: String,
    pub source: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub at: String,
}

pub fn avatar_from_domain(avatar: &Avatar) -> AvatarDto {
    AvatarDto {
        id: avatar.id().to_string(),
        source: avatar.source().as_str().to_string(),
        file: avatar.file().to_string(),
        prompt: avatar.prompt().map(str::to_string),
        model: avatar.model().map(str::to_string),
        at: stamp_to_string(avatar.at()),
    }
}

pub fn avatar_to_domain(dto: AvatarDto) -> Result<Avatar, StoreError> {
    let source = AvatarSource::parse(&dto.source).ok_or_else(|| StoreError::Invalid {
        what: "avatar.toml",
        why: format!("source {:?} is not generated or custom", dto.source),
    })?;
    let at = stamp_from_string(&dto.at).ok_or_else(|| StoreError::Invalid {
        what: "avatar.toml",
        why: format!("{:?} is not a timestamp", dto.at),
    })?;
    Avatar::restore(
        Id::parse(&dto.id).map_err(|error| StoreError::Invalid {
            what: "avatar.toml",
            why: error.to_string(),
        })?,
        source,
        dto.file,
        dto.prompt,
        dto.model,
        at,
    )
    .map_err(|error| StoreError::Invalid {
        what: "avatar.toml",
        why: error.to_string(),
    })
}

/// One thread's own file: which bot owns it and which session it speaks through.
/// Its project is where the file lives, so there is no second place to drift.
#[derive(Debug, Serialize, Deserialize)]
pub struct ThreadFile {
    pub id: String,
    pub session: String,
    pub bot: String,
    /// The journal cursor: how many entries the person has seen. Absent on
    /// files written before seen state was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<usize>,
}

/// A dispatch on disk: one engine `task` item, its typed result and the engine's
/// own handles on it.
#[derive(Debug, Serialize, Deserialize)]
pub struct DispatchDto {
    pub id: String,
    pub bot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub assignment: String,
    pub state: String,
    pub at: String,
    /// The engine session carrying it, named when it began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The subagent the engine spawned for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Where the engine keeps that subagent's transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// The worktree branch holding what it changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The engine's artifact file for the agent's own report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// What it yielded, typed. Present only when it settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<DispatchResultDto>,
    /// Why it failed or was cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The issue this work belongs to, when one has been tied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// Whether the branch's changes were copied into the project folder.
    #[serde(default, skip_serializing_if = "is_false")]
    pub applied: bool,
    /// The draft pull request opened from the branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_number: Option<u64>,
    /// The route decision, when routing was enabled for this dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<RouteRecordDto>,
    /// How long the dispatch took from filing to its terminal state. Absent
    /// while it is still live and on records written before durations existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Monotonic content revision, bumped by the store whenever a save changes
    /// any content field. Absent on records written before revisions existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// A remembered person acknowledgement of one exact completion revision.
#[derive(Debug, Serialize, Deserialize)]
pub struct DispatchAcknowledgementDto {
    pub bot: String,
    pub dispatch: String,
    pub revision: u64,
    pub acknowledged_at: String,
}

impl DispatchAcknowledgementDto {
    pub fn from_domain(
        acknowledgement: &monkey_domain::DispatchAcknowledgement,
    ) -> DispatchAcknowledgementDto {
        DispatchAcknowledgementDto {
            bot: acknowledgement.bot().to_string(),
            dispatch: acknowledgement.dispatch().to_string(),
            revision: acknowledgement.revision(),
            acknowledged_at: stamp_to_string(acknowledgement.acknowledged_at()),
        }
    }

    pub fn to_domain(&self) -> Result<monkey_domain::DispatchAcknowledgement, StoreError> {
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "dispatch-ack",
            why: error.to_string(),
        };
        let bot = Id::parse(self.bot.clone()).map_err(invalid)?;
        let dispatch = Id::parse(self.dispatch.clone()).map_err(invalid)?;
        let acknowledged_at =
            stamp_from_string(&self.acknowledged_at).ok_or_else(|| StoreError::Invalid {
                what: "dispatch-ack",
                why: format!("unknown time {:?}", self.acknowledged_at),
            })?;
        Ok(monkey_domain::DispatchAcknowledgement::new(
            bot,
            dispatch,
            self.revision,
            acknowledged_at,
        ))
    }
}

/// A dispatch's route decision on disk: the chosen model (or none, left to the
/// engine default), the reason, which backend decided and any degradation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouteRecordDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The chosen engine kind; absent means the configured engine kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    pub reason: String,
    pub backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abilities_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prices_version: Option<String>,
    /// Jev's top probability when a Choice answer was parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// Jev's typed answer evidence when a Choice answer was parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jev: Option<JevRecordDto>,
}

/// The Jev answer evidence stored with a route record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JevRecordDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_probability: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fits_noul: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub probabilities: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
}

impl JevRecordDto {
    pub fn from_domain(record: &monkey_domain::JevRecord) -> JevRecordDto {
        JevRecordDto {
            model: record.model().map(str::to_string),
            choice: record.choice().map(str::to_string),
            top_probability: record.top_probability(),
            margin: record.margin(),
            fits_noul: record.fits_noul(),
            reported_confidence: record.reported_confidence(),
            probabilities: record.probabilities().clone(),
            input_tokens: record.input_tokens(),
            output_tokens: record.output_tokens(),
        }
    }

    pub fn to_domain(&self, what: &'static str) -> Result<monkey_domain::JevRecord, StoreError> {
        monkey_domain::JevRecord::new(
            self.model.clone(),
            self.choice.clone(),
            self.probabilities.clone(),
        )
        .and_then(|record| {
            record.with_scoring(
                self.top_probability,
                self.margin,
                self.fits_noul,
                self.reported_confidence,
            )
        })
        .map(|record| record.with_usage(self.input_tokens, self.output_tokens))
        .map_err(|error| StoreError::Invalid {
            what,
            why: error.to_string(),
        })
    }
}

impl RouteRecordDto {
    pub fn from_domain(route: &monkey_domain::RouteRecord) -> RouteRecordDto {
        RouteRecordDto {
            model: route.model().map(str::to_string),
            engine: route.engine().map(str::to_string),
            reason: route.reason().to_string(),
            backend: route.backend().as_str().to_string(),
            degraded: route.degraded().map(str::to_string),
            abilities_version: route.abilities_version().map(str::to_string),
            prices_version: route.prices_version().map(str::to_string),
            confidence: route.confidence(),
            jev: route.jev().map(JevRecordDto::from_domain),
        }
    }

    pub fn to_domain(&self, what: &'static str) -> Result<monkey_domain::RouteRecord, StoreError> {
        let backend = monkey_domain::RouteBackend::parse(&self.backend).ok_or_else(|| {
            StoreError::Invalid {
                what,
                why: format!("unknown route backend {:?}", self.backend),
            }
        })?;
        let record = monkey_domain::RouteRecord::new(
            self.model.clone(),
            self.reason.clone(),
            backend,
            self.degraded.clone(),
        )
        .map_err(|error| StoreError::Invalid {
            what,
            why: error.to_string(),
        })?;
        let jev = match &self.jev {
            Some(jev) => Some(jev.to_domain(what)?),
            None => None,
        };
        let record = record.with_jev(self.confidence, jev);
        let record = match &self.engine {
            Some(engine) => record.with_engine(engine.clone()),
            None => record,
        };
        Ok(match (
            &self.abilities_version,
            &self.prices_version,
        ) {
            (None, None) => record,
            (abilities, prices) => record.with_snapshot_versions(
                abilities.clone().unwrap_or_default(),
                prices.clone().unwrap_or_default(),
            ),
        })
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A settled dispatch's result, as the output schema promised it.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DispatchResultDto {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<DispatchEvidenceDto>,
}

/// One piece of evidence on disk: its kind, label, and either a state-relative
/// file path or inline text.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DispatchEvidenceDto {
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl DispatchResultDto {
    pub fn from_domain(result: &monkey_domain::DispatchResult) -> DispatchResultDto {
        DispatchResultDto {
            summary: result.summary().to_string(),
            changed: result.changed().to_vec(),
            findings: result.findings().to_vec(),
            questions: result.questions().to_vec(),
            report: result.report().map(str::to_string),
            evidence: result
                .evidence()
                .iter()
                .map(|item| {
                    let (path, content) = match item.content() {
                        monkey_domain::EvidenceContent::File(path) => (Some(path.clone()), None),
                        monkey_domain::EvidenceContent::Text(text) => (None, Some(text.clone())),
                    };
                    DispatchEvidenceDto {
                        kind: item.kind().as_str().to_string(),
                        label: item.label().to_string(),
                        path,
                        content,
                    }
                })
                .collect(),
        }
    }

    pub fn to_domain(&self) -> Result<monkey_domain::DispatchResult, StoreError> {
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "dispatch",
            why: error.to_string(),
        };
        let evidence = self
            .evidence
            .iter()
            .map(|item| {
                let kind = monkey_domain::EvidenceKind::parse(&item.kind).ok_or_else(|| {
                    StoreError::Invalid {
                        what: "dispatch",
                        why: format!("unknown evidence kind {:?}", item.kind),
                    }
                })?;
                match (kind.is_image(), item.path.as_ref(), item.content.as_ref()) {
                    (true, Some(path), None) => {
                        monkey_domain::DispatchEvidence::file(kind, item.label.clone(), path.clone())
                    }
                    (false, None, Some(content)) => monkey_domain::DispatchEvidence::text(
                        kind,
                        item.label.clone(),
                        content.clone(),
                    ),
                    _ => {
                        return Err(StoreError::Invalid {
                            what: "dispatch",
                            why: format!(
                                "{} evidence needs exactly one of path or content",
                                kind.as_str()
                            ),
                        });
                    }
                }
                .map_err(invalid)
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        monkey_domain::DispatchResult::new(
            self.summary.clone(),
            self.changed.clone(),
            self.findings.clone(),
            self.questions.clone(),
            self.report.clone(),
        )
        .map(|result| result.with_evidence(evidence))
        .map_err(invalid)
    }
}

/// A proposal on disk: the root bot's suggestion, with the records it points at.
#[derive(Debug, Serialize, Deserialize)]
pub struct ProposalDto {
    pub id: String,
    pub pattern: String,
    #[serde(default)]
    pub name: Option<String>,
    pub charter: String,
    pub ask: String,
    pub state: String,
    #[serde(default)]
    pub evidence: Vec<EvidenceDto>,
    /// The bot that raised the proposal. Absent on old files; the store
    /// backfills it from the folder that holds the proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    /// When the proposal was raised. Absent on old files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
}

/// One row of evidence. Exactly one source is named.
#[derive(Debug, Serialize, Deserialize)]
pub struct EvidenceDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine: Option<String>,
    pub at: String,
    pub line: String,
}

impl EvidenceDto {
    pub fn from_domain(evidence: &monkey_domain::Evidence) -> EvidenceDto {
        let mut dto = EvidenceDto {
            thread: None,
            entry: None,
            dispatch: None,
            project: None,
            routine: None,
            at: stamp_to_string(evidence.at),
            line: evidence.line.clone(),
        };
        match &evidence.source {
            monkey_domain::EvidenceSource::Thread { thread, entry } => {
                dto.thread = Some(thread.to_string());
                dto.entry = Some(entry.to_string());
            }
            monkey_domain::EvidenceSource::Dispatch(id) => dto.dispatch = Some(id.to_string()),
            monkey_domain::EvidenceSource::Routine { project, name } => {
                dto.project = Some(project.to_string());
                dto.routine = Some(name.clone());
            }
        }
        dto
    }

    pub fn to_domain(&self) -> Result<monkey_domain::Evidence, StoreError> {
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "proposal",
            why: error.to_string(),
        };
        let source = match (
            &self.thread,
            &self.entry,
            &self.dispatch,
            &self.project,
            &self.routine,
        ) {
            (Some(thread), Some(entry), _, _, _) => monkey_domain::EvidenceSource::Thread {
                thread: Id::parse(thread.clone()).map_err(invalid)?,
                entry: Id::parse(entry.clone()).map_err(invalid)?,
            },
            (_, _, Some(dispatch), _, _) => monkey_domain::EvidenceSource::Dispatch(
                Id::parse(dispatch.clone()).map_err(invalid)?,
            ),
            (_, _, _, Some(project), Some(routine)) => monkey_domain::EvidenceSource::Routine {
                project: Id::parse(project.clone()).map_err(invalid)?,
                name: routine.clone(),
            },
            _ => {
                return Err(StoreError::Invalid {
                    what: "proposal",
                    why: "evidence names no record".to_string(),
                });
            }
        };
        let at = stamp_from_string(&self.at).ok_or_else(|| StoreError::Invalid {
            what: "proposal",
            why: format!("unknown time {:?}", self.at),
        })?;
        monkey_domain::Evidence::new(source, at, self.line.clone()).map_err(invalid)
    }
}

impl ProposalDto {
    pub fn from_domain(proposal: &monkey_domain::Proposal) -> Self {
        Self {
            id: proposal.id().to_string(),
            pattern: proposal.pattern().to_string(),
            name: Some(proposal.name().to_string()),
            charter: proposal.charter().to_string(),
            ask: proposal.ask().to_string(),
            state: proposal.state().as_str().to_string(),
            evidence: proposal
                .evidence()
                .iter()
                .map(EvidenceDto::from_domain)
                .collect(),
            bot: proposal.proposer().map(|bot| bot.to_string()),
            created: proposal.created().map(stamp_to_string),
        }
    }

    pub fn to_domain(&self) -> Result<monkey_domain::Proposal, StoreError> {
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "proposal",
            why: error.to_string(),
        };
        let state = monkey_domain::ProposalState::parse(&self.state).ok_or_else(|| {
            StoreError::Invalid {
                what: "proposal",
                why: format!("unknown state {:?}", self.state),
            }
        })?;
        let evidence = self
            .evidence
            .iter()
            .map(EvidenceDto::to_domain)
            .collect::<Result<Vec<_>, _>>()?;
        let proposal = monkey_domain::Proposal::restore(
            Id::parse(self.id.clone()).map_err(invalid)?,
            self.pattern.clone(),
            evidence,
            self.charter.clone(),
            Id::parse(self.ask.clone()).map_err(invalid)?,
            state,
        )
        .map_err(invalid)?;
        let proposal = match &self.name {
            Some(name) => proposal.with_name(name).map_err(invalid)?,
            None => proposal,
        };
        let proposal = match &self.bot {
            Some(bot) => proposal.with_proposer(Id::parse(bot.clone()).map_err(invalid)?),
            None => proposal,
        };
        match &self.created {
            Some(created) => {
                let at = stamp_from_string(created).ok_or_else(|| StoreError::Invalid {
                    what: "proposal",
                    why: format!("unknown time {created:?}"),
                })?;
                Ok(proposal.with_created(at))
            }
            None => Ok(proposal),
        }
    }
}

/// An ask on disk, with its resolution.
#[derive(Debug, Serialize, Deserialize)]
pub struct AskDto {
    pub id: String,
    pub thread: String,
    pub at: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    /// `open`, `answered` or `declined`.
    pub resolution: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// When the ask was answered. Absent on old decided rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
    /// When the ask was declined. Absent on old decided rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declined_at: Option<String>,
}

impl AskDto {
    pub fn from_domain(thread: &Id, ask: &Ask) -> AskDto {
        AskDto {
            id: ask.id().to_string(),
            thread: thread.to_string(),
            at: stamp_to_string(ask.at()),
            title: ask.title().to_string(),
            detail: ask.detail().map(str::to_string),
            options: ask.options().to_vec(),
            resolution: ask.resolution().as_str().to_string(),
            answer: ask.resolution().answer().map(str::to_string),
            answered_at: ask.answered_at().map(stamp_to_string),
            declined_at: ask.declined_at().map(stamp_to_string),
        }
    }

    pub fn to_domain(&self) -> Result<Ask, StoreError> {
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "ask",
            why: error.to_string(),
        };
        let id = Id::parse(self.id.clone()).map_err(invalid)?;
        let at = stamp_from_string(&self.at).ok_or_else(|| StoreError::Invalid {
            what: "ask",
            why: format!("unknown time {:?}", self.at),
        })?;
        let resolution = match (self.resolution.as_str(), &self.answer) {
            ("open", _) => AskResolution::Open,
            ("declined", _) => AskResolution::Declined,
            ("answered", Some(answer)) => AskResolution::Answered(answer.clone()),
            _ => {
                return Err(StoreError::Invalid {
                    what: "ask",
                    why: format!("unknown resolution {:?}", self.resolution),
                });
            }
        };
        let parse_time = |value: &str| -> Result<Timestamp, StoreError> {
            stamp_from_string(value).ok_or_else(|| StoreError::Invalid {
                what: "ask",
                why: format!("unknown time {value:?}"),
            })
        };
        let answered_at = self.answered_at.as_deref().map(parse_time).transpose()?;
        let declined_at = self.declined_at.as_deref().map(parse_time).transpose()?;
        Ask::restore(
            id,
            at,
            self.title.clone(),
            self.detail.clone(),
            self.options.clone(),
            resolution,
        )
        .map(|ask| ask.with_decision(answered_at, declined_at))
        .map_err(invalid)
    }
}

/// What a thread cost, as the engine last reported it.
#[derive(Debug, Serialize, Deserialize)]
pub struct CostDto {
    pub usd: f64,
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<f64>,
}

impl CostDto {
    pub fn from_domain(cost: &Cost) -> CostDto {
        CostDto {
            usd: cost.usd,
            tokens: cost.tokens,
            context_percent: cost.context_percent,
        }
    }

    pub fn to_domain(&self) -> Cost {
        Cost {
            usd: self.usd,
            tokens: self.tokens,
            context_percent: self.context_percent,
        }
    }
}

/// A session id read from a thread's own file, or the one an old thread derives.
pub fn session_from(value: &str) -> Result<SessionId, StoreError> {
    SessionId::parse(value).map_err(|error| StoreError::Invalid {
        what: "thread.toml",
        why: error.to_string(),
    })
}

impl ProjectDto {
    /// The captains as stored, with the one-captain shape folded in. Read by the
    /// version 1 upgrade only.
    pub fn captains(&self) -> Vec<LegacyCaptainDto> {
        if !self.captains.is_empty() {
            return self
                .captains
                .iter()
                .map(|captain| LegacyCaptainDto {
                    id: captain.id.clone(),
                    name: captain.name.clone(),
                    threads: captain.threads.clone(),
                })
                .collect();
        }
        match &self.thread {
            Some(thread) => vec![LegacyCaptainDto {
                id: "captain".to_string(),
                name: self.name.clone(),
                threads: vec![LegacyThreadDto::Id(thread.clone())],
            }],
            None => Vec::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EntryDto {
    pub id: String,
    pub at: String,
    pub role: String,
    pub parts: Vec<PartDto>,
    /// The work the entry belongs to, when one is named. Absent in transcripts
    /// written before entries carried work, and in entries outside any work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    /// The state the work reached, on the entry that journals it. A
    /// machine-readable token chosen by the caller; absent on ordinary entries
    /// and on rows written before entries carried a state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_state: Option<String>,
    /// The typed result the work yielded, on the entry that ends it. Absent on
    /// ordinary entries and on rows written before entries carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_result: Option<DispatchResultDto>,
    /// How routing chose this turn's model. Absent on rows written before
    /// routing recorded decisions, and when routing is disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<RouteRecordDto>,
    /// The earlier entry this one replies to, when it replies to one. Absent on
    /// ordinary rows and on rows written before replies existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// How long the turn or work took on the entry that completes it. Absent on
    /// non-terminal rows and on rows written before durations were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Optional versioned typed root answer on a settled root person turn's
    /// final assistant entry. Stored as a top-level field so old readers ignore
    /// it and old tagged `PartDto` decoders never see an unknown variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_answer: Option<serde_json::Value>,
}

/// One part of an entry on disk. The tag is the part's kind.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PartDto {
    Text {
        text: String,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Graph {
        title: String,
        series: Vec<SeriesDto>,
    },
    Report {
        title: String,
        body: String,
    },
    /// A tool call as the transcript keeps it: finished, with every line it
    /// printed. Duration, exit code and completion status are absent when the
    /// engine did not report them and on rows written before they were kept.
    Tool {
        call: String,
        name: String,
        command: String,
        output: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
    },
    /// A file the person attached, already copied into durable thread storage.
    File {
        name: String,
        size: u64,
        path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootAnswerDto {
    pub version: u32,
    pub person_entry_id: String,
    pub status: String,
    pub observed_at: String,
    #[serde(default)]
    pub coverage: Vec<String>,
    pub sections: Vec<RootAnswerSectionDto>,
    #[serde(default)]
    pub sources: Vec<RootAnswerSourceDto>,
    #[serde(default)]
    pub actions: Vec<RootAnswerActionDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootAnswerSectionDto {
    pub kind: String,
    pub title: String,
    pub items: Vec<RootAnswerItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootAnswerItemDto {
    pub text: String,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootAnswerSourceDto {
    #[serde(rename = "ref")]
    pub reference: String,
    pub kind: String,
    pub label: String,
    pub observed_at: String,
    pub target: RootAnswerTargetDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootAnswerActionDto {
    pub kind: String,
    pub label: String,
    pub target: RootAnswerTargetDto,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RootAnswerTargetDto {
    Bot { bot: String },
    Project { project: String },
    Ask { bot: String, thread: String, ask: String },
    Thread { bot: String, thread: String },
    Issue { project: String, issue: String },
    Dispatch { bot: String, dispatch: String },
    Pull { repo: String, number: u64, url: String },
    Proposal { proposal: String },
}

impl RootAnswerDto {
    pub fn from_domain(answer: &RootAnswer) -> RootAnswerDto {
        RootAnswerDto {
            version: answer.version(),
            person_entry_id: answer.person_entry_id().to_string(),
            status: answer.status().as_str().to_string(),
            observed_at: stamp_to_string(answer.observed_at()),
            coverage: answer.coverage().to_vec(),
            sections: answer
                .sections()
                .iter()
                .map(|section| RootAnswerSectionDto {
                    kind: section.kind().as_str().to_string(),
                    title: section.title().to_string(),
                    items: section
                        .items()
                        .iter()
                        .map(|item| RootAnswerItemDto {
                            text: item.text().to_string(),
                            refs: item.refs().to_vec(),
                        })
                        .collect(),
                })
                .collect(),
            sources: answer
                .sources()
                .iter()
                .map(|source| RootAnswerSourceDto {
                    reference: source.reference().to_string(),
                    kind: source.kind().as_str().to_string(),
                    label: source.label().to_string(),
                    observed_at: stamp_to_string(source.observed_at()),
                    target: target_from_domain(source.target()),
                })
                .collect(),
            actions: answer
                .actions()
                .iter()
                .map(|action| RootAnswerActionDto {
                    kind: action.kind().as_str().to_string(),
                    label: action.label().to_string(),
                    target: target_from_domain(action.target()),
                    refs: action.refs().to_vec(),
                })
                .collect(),
        }
    }

    pub fn to_domain(&self) -> Result<RootAnswer, StoreError> {
        let invalid = |why: String| StoreError::Invalid {
            what: "root answer",
            why,
        };
        if self.version != ROOT_ANSWER_VERSION {
            return Err(invalid(format!(
                "a root answer is version {ROOT_ANSWER_VERSION}, not {}",
                self.version
            )));
        }
        let person_entry_id = Id::parse(self.person_entry_id.clone()).map_err(|e| invalid(e.to_string()))?;
        let status = RootAnswerStatus::parse(&self.status)
            .ok_or_else(|| invalid(format!("unknown root answer status {:?}", self.status)))?;
        let observed_at = stamp_from_string(&self.observed_at)
            .ok_or_else(|| invalid(format!("unknown root answer time {:?}", self.observed_at)))?;
        let sections = self
            .sections
            .iter()
            .map(|section| {
                let kind = RootAnswerSectionKind::parse(&section.kind).ok_or_else(|| {
                    invalid(format!("unknown root answer section kind {:?}", section.kind))
                })?;
                let items = section
                    .items
                    .iter()
                    .map(|item| {
                        RootAnswerItem::new(item.text.clone(), item.refs.clone())
                            .map_err(|e| invalid(e.to_string()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                RootAnswerSection::new(kind, section.title.clone(), items)
                    .map_err(|e| invalid(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let sources = self
            .sources
            .iter()
            .map(|source| {
                let kind = RootAnswerSourceKind::parse(&source.kind).ok_or_else(|| {
                    invalid(format!("unknown root answer source kind {:?}", source.kind))
                })?;
                let observed_at = stamp_from_string(&source.observed_at).ok_or_else(|| {
                    invalid(format!("unknown root answer source time {:?}", source.observed_at))
                })?;
                let target = source.target.to_domain()?;
                RootAnswerSource::new(
                    source.reference.clone(),
                    kind,
                    source.label.clone(),
                    observed_at,
                    target,
                )
                .map_err(|e| invalid(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let actions = self
            .actions
            .iter()
            .map(|action| {
                let kind = RootAnswerActionKind::parse(&action.kind).ok_or_else(|| {
                    invalid(format!("unknown root answer action kind {:?}", action.kind))
                })?;
                let target = action.target.to_domain()?;
                RootAnswerAction::new(kind, action.label.clone(), target, action.refs.clone())
                    .map_err(|e| invalid(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        RootAnswer::restore(
            self.version,
            person_entry_id,
            status,
            observed_at,
            self.coverage.clone(),
            sections,
            sources,
            actions,
        )
        .map_err(|e| invalid(e.to_string()))
    }
}

impl RootAnswerTargetDto {
    pub fn to_domain(&self) -> Result<RootAnswerTarget, StoreError> {
        let invalid = |why: String| StoreError::Invalid {
            what: "root answer target",
            why,
        };
        let id = |raw: &str| Id::parse(raw.to_string()).map_err(|e| invalid(e.to_string()));
        Ok(match self {
            RootAnswerTargetDto::Bot { bot } => RootAnswerTarget::Bot { bot: id(bot)? },
            RootAnswerTargetDto::Project { project } => RootAnswerTarget::Project {
                project: id(project)?,
            },
            RootAnswerTargetDto::Ask { bot, thread, ask } => RootAnswerTarget::Ask {
                bot: id(bot)?,
                thread: id(thread)?,
                ask: id(ask)?,
            },
            RootAnswerTargetDto::Thread { bot, thread } => RootAnswerTarget::Thread {
                bot: id(bot)?,
                thread: id(thread)?,
            },
            RootAnswerTargetDto::Issue { project, issue } => RootAnswerTarget::Issue {
                project: id(project)?,
                issue: id(issue)?,
            },
            RootAnswerTargetDto::Dispatch { bot, dispatch } => RootAnswerTarget::Dispatch {
                bot: id(bot)?,
                dispatch: id(dispatch)?,
            },
            RootAnswerTargetDto::Pull { repo, number, url } => RootAnswerTarget::Pull {
                repo: repo.clone(),
                number: *number,
                url: url.clone(),
            },
            RootAnswerTargetDto::Proposal { proposal } => RootAnswerTarget::Proposal {
                proposal: id(proposal)?,
            },
        })
    }
}

fn target_from_domain(target: &RootAnswerTarget) -> RootAnswerTargetDto {
    match target {
        RootAnswerTarget::Bot { bot } => RootAnswerTargetDto::Bot {
            bot: bot.to_string(),
        },
        RootAnswerTarget::Project { project } => RootAnswerTargetDto::Project {
            project: project.to_string(),
        },
        RootAnswerTarget::Ask { bot, thread, ask } => RootAnswerTargetDto::Ask {
            bot: bot.to_string(),
            thread: thread.to_string(),
            ask: ask.to_string(),
        },
        RootAnswerTarget::Thread { bot, thread } => RootAnswerTargetDto::Thread {
            bot: bot.to_string(),
            thread: thread.to_string(),
        },
        RootAnswerTarget::Issue { project, issue } => RootAnswerTargetDto::Issue {
            project: project.to_string(),
            issue: issue.to_string(),
        },
        RootAnswerTarget::Dispatch { bot, dispatch } => RootAnswerTargetDto::Dispatch {
            bot: bot.to_string(),
            dispatch: dispatch.to_string(),
        },
        RootAnswerTarget::Pull { repo, number, url } => RootAnswerTargetDto::Pull {
            repo: repo.clone(),
            number: *number,
            url: url.clone(),
        },
        RootAnswerTarget::Proposal { proposal } => RootAnswerTargetDto::Proposal {
            proposal: proposal.to_string(),
        },
    }
}

/// The wire/disk shape of one root answer as a JSON value.
pub fn root_answer_to_value(answer: &RootAnswer) -> serde_json::Value {
    serde_json::to_value(RootAnswerDto::from_domain(answer))
        .unwrap_or(serde_json::Value::Null)
}

/// Reads a stored root answer, ignoring unknown or malformed versions so the
/// entry's plain-text fallback stays readable.
pub fn root_answer_from_value(value: &serde_json::Value) -> Option<RootAnswer> {
    let version = value.get("version")?.as_u64()?;
    if version != u64::from(ROOT_ANSWER_VERSION) {
        return None;
    }
    let dto: RootAnswerDto = serde_json::from_value(value.clone()).ok()?;
    dto.to_domain().ok()
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SeriesDto {
    pub label: String,
    /// `[x, y]` pairs, in order.
    pub points: Vec<[f64; 2]>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlanDto {
    pub id: String,
    pub title: String,
    pub gate: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AnnotationDto {
    pub id: String,
    pub version: u32,
    pub anchor: String,
    pub kind: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub addressed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RoutineDto {
    pub name: String,
    pub prompt: String,
    pub every_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<u64>,
    pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IssueCommentDto {
    pub id: String,
    pub bot: String,
    pub at: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PollNoticeDto {
    pub key: String,
    pub ask: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IssueDto {
    pub id: String,
    /// The captain that filed it. Absent in files written before a captain owned its issues;
    /// those read as the project's first captain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captain: Option<String>,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub body: String,
    /// The bot working it. Absent until a dispatch assigns one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// Reserved for a future external ticket. `external_ticket` is the same
    /// value under the older name, read if `external` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_ticket: Option<String>,
    /// The linked pull request URL the poll reads. A dispatch's own draft is
    /// stored on the dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<String>,
    /// Priority word: urgent, high, medium or low. Absent on legacy files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// A dispatch linked directly on the issue. The reverse of a dispatch's
    /// own issue tie lives on the dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<String>,
    /// A thread linked directly on the issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// When the issue moved to Done. Absent on legacy files and on issues that
    /// did not complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<IssueCommentDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<PollNoticeDto>,
}

impl IssueDto {
    pub fn from_domain(issue: &Issue) -> IssueDto {
        IssueDto {
            id: issue.id().to_string(),
            captain: Some(issue.captain().to_string()),
            title: issue.title().to_string(),
            status: issue.status().as_str().to_string(),
            body: issue.body().to_string(),
            assignee: issue.assignee().map(|bot| bot.to_string()),
            external: issue.external().map(str::to_string),
            external_ticket: None,
            pull_request: issue.pull_request().map(str::to_string),
            priority: issue.priority().map(|priority| priority.as_str().to_string()),
            labels: issue.labels().to_vec(),
            dispatch: issue.dispatch().map(|dispatch| dispatch.to_string()),
            thread: issue.thread().map(|thread| thread.to_string()),
            completed_at: issue.completed_at().map(stamp_to_string),
            comments: issue
                .comments()
                .iter()
                .map(|comment| IssueCommentDto {
                    id: comment.id().to_string(),
                    bot: comment.bot().to_string(),
                    at: stamp_to_string(comment.at()),
                    body: comment.body().to_string(),
                    dispatch: comment.dispatch().map(|id| id.to_string()),
                })
                .collect(),
            notices: issue
                .notices()
                .iter()
                .map(|notice| PollNoticeDto {
                    key: notice.key().to_string(),
                    ask: notice.ask().to_string(),
                })
                .collect(),
        }
    }

    /// Rebuilds the issue, with the captain the file names or the one the project starts with.
    pub fn to_domain(&self, fallback: &Id) -> Result<Issue, StoreError> {
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "issue",
            why: error.to_string(),
        };
        let id = Id::parse(self.id.clone()).map_err(invalid)?;
        let captain = match &self.captain {
            Some(captain) => Id::parse(captain.clone()).map_err(invalid)?,
            None => fallback.clone(),
        };
        let status = IssueStatus::parse(&self.status).map_err(invalid)?;
        let mut issue = Issue::restore(id, captain, self.title.clone(), status, self.body.clone())
            .map_err(invalid)?
            .with_external(self.external.clone().or(self.external_ticket.clone()));
        if let Some(assignee) = &self.assignee {
            issue.assign(Id::parse(assignee.clone()).map_err(invalid)?);
        }
        if let Some(url) = &self.pull_request {
            issue.link_pull_request(url).map_err(invalid)?;
        }
        if let Some(priority) = &self.priority {
            issue.set_priority(Some(
                IssuePriority::parse(priority).map_err(invalid)?,
            ));
        }
        issue.set_labels(self.labels.clone());
        if let Some(dispatch) = &self.dispatch {
            issue.set_dispatch(Some(Id::parse(dispatch.clone()).map_err(invalid)?));
        }
        if let Some(thread) = &self.thread {
            issue.set_thread(Some(Id::parse(thread.clone()).map_err(invalid)?));
        }
        if let Some(at) = &self.completed_at {
            let at = stamp_from_string(at).ok_or_else(|| StoreError::Invalid {
                what: "issue",
                why: format!("unknown completion time {at:?}"),
            })?;
            issue = issue.with_completed_at(Some(at));
        }
        for comment in &self.comments {
            let at = stamp_from_string(&comment.at).ok_or_else(|| StoreError::Invalid {
                what: "issue",
                why: format!("unknown comment time {:?}", comment.at),
            })?;
            let mut built = monkey_domain::IssueComment::new(
                Id::parse(comment.id.clone()).map_err(invalid)?,
                Id::parse(comment.bot.clone()).map_err(invalid)?,
                at,
                comment.body.clone(),
            )
            .map_err(invalid)?;
            if let Some(dispatch) = &comment.dispatch {
                built = built.for_dispatch(Id::parse(dispatch.clone()).map_err(invalid)?);
            }
            issue.comment(built).map_err(invalid)?;
        }
        for notice in &self.notices {
            issue
                .notice(
                    notice.key.clone(),
                    Id::parse(notice.ask.clone()).map_err(invalid)?,
                )
                .map_err(invalid)?;
        }
        Ok(issue)
    }
}

pub fn stamp_to_string(at: Timestamp) -> String {
    DateTime::<Utc>::from_timestamp_millis(at.millis() as i64)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn stamp_from_string(value: &str) -> Option<Timestamp> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|at| Timestamp::from_millis(at.timestamp_millis().max(0) as u64))
}

pub fn role_to_str(role: Role) -> &'static str {
    match role {
        Role::Person => "person",
        Role::Captain => "captain",
        Role::Routine => "routine",
        Role::System => "system",
    }
}

pub fn role_from_str(value: &str) -> Option<Role> {
    match value {
        "person" => Some(Role::Person),
        "captain" => Some(Role::Captain),
        "routine" => Some(Role::Routine),
        "system" => Some(Role::System),
        _ => None,
    }
}

pub fn kind_to_str(kind: AnnotationKind) -> &'static str {
    match kind {
        AnnotationKind::Comment => "comment",
        AnnotationKind::Delete => "delete",
        AnnotationKind::Replace => "replace",
    }
}

pub fn kind_from_str(value: &str) -> Option<AnnotationKind> {
    match value {
        "comment" => Some(AnnotationKind::Comment),
        "delete" => Some(AnnotationKind::Delete),
        "replace" => Some(AnnotationKind::Replace),
        _ => None,
    }
}

pub fn gate_to_str(gate: Gate) -> &'static str {
    match gate {
        Gate::Open => "open",
        Gate::Approved => "approved",
    }
}

pub fn gate_from_str(value: &str) -> Option<Gate> {
    match value {
        "open" => Some(Gate::Open),
        "approved" => Some(Gate::Approved),
        _ => None,
    }
}

impl EntryDto {
    pub fn from_domain(entry: &Entry) -> EntryDto {
        EntryDto {
            id: entry.id().to_string(),
            at: stamp_to_string(entry.at()),
            role: role_to_str(entry.role()).to_string(),
            parts: entry.parts().iter().map(part_from_domain).collect(),
            work: entry.work().map(|work| work.to_string()),
            work_state: entry.work_state().map(str::to_string),
            dispatch_result: entry.dispatch_result().map(DispatchResultDto::from_domain),
            route: entry.route().map(RouteRecordDto::from_domain),
            reply_to: entry.reply_to().map(|reply_to| reply_to.to_string()),
            duration_ms: entry.duration_ms(),
            root_answer: entry
                .root_answer()
                .map(root_answer_to_value)
                .filter(|value| !value.is_null()),
        }
    }

    pub fn to_domain(&self) -> Result<Entry, StoreError> {
        let id = Id::parse(self.id.clone()).map_err(invalid_entry)?;
        let role = role_from_str(&self.role).ok_or_else(|| StoreError::Invalid {
            what: "transcript entry",
            why: format!("unknown role {:?}", self.role),
        })?;
        let at = stamp_from_string(&self.at).ok_or_else(|| StoreError::Invalid {
            what: "transcript entry",
            why: format!("unknown time {:?}", self.at),
        })?;
        let parts = self
            .parts
            .iter()
            .map(part_to_domain)
            .collect::<Result<Vec<_>, _>>()?;
        let work = match &self.work {
            Some(work) => Some(Id::parse(work.clone()).map_err(invalid_entry)?),
            None => None,
        };
        let result = match &self.dispatch_result {
            Some(result) => Some(result.to_domain()?),
            None => None,
        };
        let route = match &self.route {
            Some(route) => Some(route.to_domain("transcript entry")?),
            None => None,
        };
        let reply_to = match &self.reply_to {
            Some(reply_to) => Some(Id::parse(reply_to.clone()).map_err(invalid_entry)?),
            None => None,
        };
        let root_answer = self
            .root_answer
            .as_ref()
            .and_then(root_answer_from_value);
        Entry::from_parts(id, at, role, parts)
            .map(|entry| {
                entry
                    .with_work(work)
                    .with_work_state(self.work_state.clone())
                    .with_dispatch_result(result)
                    .with_route(route)
                    .with_reply_to(reply_to)
                    .with_duration_ms(self.duration_ms)
                    .with_root_answer(root_answer)
            })
            .map_err(invalid_entry)
    }
}

pub fn project_to_domain(dto: ProjectDto) -> Result<Project, StoreError> {
    let id = Id::parse(dto.id).map_err(invalid_project)?;
    let created = stamp_from_string(&dto.created).ok_or_else(|| StoreError::Invalid {
        what: "project.toml",
        why: format!("unknown time {:?}", dto.created),
    })?;
    let bots = dto
        .bots
        .iter()
        .map(|bot| Id::parse(bot.clone()).map_err(invalid_project))
        .collect::<Result<Vec<_>, _>>()?;
    Project::restore(id, dto.name, dto.roots, created, bots).map_err(invalid_project)
}

pub fn project_from_domain(project: &Project) -> ProjectDto {
    ProjectDto {
        version: 2,
        id: project.id().to_string(),
        name: project.name().to_string(),
        roots: project.roots().to_vec(),
        created: stamp_to_string(project.created()),
        bots: project.bots().iter().map(|bot| bot.to_string()).collect(),
        captains: Vec::new(),
        thread: None,
    }
}

pub fn annotation_to_domain(dto: AnnotationDto) -> Result<Annotation, StoreError> {
    let id = Id::parse(dto.id).map_err(invalid_annotation)?;
    let kind = kind_from_str(&dto.kind).ok_or_else(|| StoreError::Invalid {
        what: "annotation",
        why: format!("unknown kind {:?}", dto.kind),
    })?;
    Annotation::restore(
        id,
        dto.version,
        dto.anchor,
        kind,
        dto.body,
        dto.replacement,
        dto.addressed,
    )
    .map_err(invalid_annotation)
}

pub fn annotation_from_domain(annotation: &Annotation) -> AnnotationDto {
    AnnotationDto {
        id: annotation.id().to_string(),
        version: annotation.version(),
        anchor: annotation.anchor().to_string(),
        kind: kind_to_str(annotation.kind()).to_string(),
        body: annotation.body().to_string(),
        replacement: annotation.replacement().map(str::to_string),
        addressed: annotation.addressed(),
    }
}

fn part_from_domain(part: &Part) -> PartDto {
    match part {
        Part::Text { text } => PartDto::Text { text: text.clone() },
        Part::Table { columns, rows } => PartDto::Table {
            columns: columns.clone(),
            rows: rows.clone(),
        },
        Part::Graph { title, series } => PartDto::Graph {
            title: title.clone(),
            series: series
                .iter()
                .map(|series| SeriesDto {
                    label: series.label().to_string(),
                    points: series
                        .points()
                        .iter()
                        .map(|point| [point.x, point.y])
                        .collect(),
                })
                .collect(),
        },
        Part::Report { title, body } => PartDto::Report {
            title: title.clone(),
            body: body.clone(),
        },
        Part::Tool {
            call,
            name,
            command,
            output,
            duration_ms,
            exit_code,
            status,
        } => PartDto::Tool {
            call: call.clone(),
            name: name.clone(),
            command: command.clone(),
            output: output.clone(),
            duration_ms: *duration_ms,
            exit_code: *exit_code,
            status: status.map(|status| status.as_str().to_string()),
        },
        Part::File { name, size, path } => PartDto::File {
            name: name.clone(),
            size: *size,
            path: path.clone(),
        },
    }
}

fn part_to_domain(dto: &PartDto) -> Result<Part, StoreError> {
    let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
        what: "transcript part",
        why: error.to_string(),
    };
    match dto {
        PartDto::Text { text } => Ok(Part::text(text.clone())),
        PartDto::Table { columns, rows } => {
            Part::table(columns.clone(), rows.clone()).map_err(invalid)
        }
        PartDto::Graph { title, series } => {
            let series = series
                .iter()
                .map(|series| {
                    let points = series
                        .points
                        .iter()
                        .map(|[x, y]| Point::new(*x, *y))
                        .collect();
                    Series::new(series.label.clone(), points)
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(invalid)?;
            Part::graph(title.clone(), series).map_err(invalid)
        }
        PartDto::Report { title, body } => {
            Part::report(title.clone(), body.clone()).map_err(invalid)
        }
        PartDto::Tool {
            call,
            name,
            command,
            output,
            duration_ms,
            exit_code,
            status,
        } => {
            let status = match status {
                Some(status) => Some(ToolStatus::parse(status).ok_or_else(|| StoreError::Invalid {
                    what: "transcript part",
                    why: format!("unknown tool status {status:?}"),
                })?),
                None => None,
            };
            Ok(Part::Tool {
                call: call.clone(),
                name: name.clone(),
                command: command.clone(),
                output: output.clone(),
                duration_ms: *duration_ms,
                exit_code: *exit_code,
                status,
            })
        }
        PartDto::File { name, size, path } => {
            Part::file(name.clone(), *size, path.clone()).map_err(invalid)
        }
    }
}

fn invalid_project(error: impl std::fmt::Display) -> StoreError {
    StoreError::Invalid {
        what: "project.toml",
        why: error.to_string(),
    }
}

fn invalid_entry(error: impl std::fmt::Display) -> StoreError {
    StoreError::Invalid {
        what: "transcript entry",
        why: error.to_string(),
    }
}

fn invalid_annotation(error: impl std::fmt::Display) -> StoreError {
    StoreError::Invalid {
        what: "annotation",
        why: error.to_string(),
    }
}

/// A bot's current digest record on disk, under `digests/<bot>/current.toml`.
#[derive(Debug, Serialize, Deserialize)]
pub struct DigestDto {
    pub digest_version: u32,
    pub bot: String,
    pub kind: String,
    pub scope: String,
    pub generated_at: String,
    pub input_at: String,
    pub input_fingerprint: String,
    #[serde(default)]
    pub lines: Vec<DigestLineDto>,
    #[serde(default)]
    pub suggestions: Vec<DigestSuggestionDto>,
    pub coverage: DigestCoverageDto,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestLineDto {
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub refs: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestSuggestionDto {
    pub kind: String,
    pub target_key: String,
    pub target_value: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub refs: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestCoverageDto {
    pub state: DigestStateCoverageDto,
    pub model: DigestModelCoverageDto,
    pub github_pulls: DigestGitHubCoverageDto,
    pub dropped: DigestDroppedDto,
    #[serde(default)]
    pub limitations: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestStateCoverageDto {
    pub status: String,
    pub read_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestModelCoverageDto {
    pub model: String,
    pub generated_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestGitHubCoverageDto {
    pub read: String,
    pub cached_rows: usize,
    pub unknown_refs: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DigestDroppedDto {
    pub lines: usize,
    pub suggestions: usize,
    pub unresolved_refs: usize,
    #[serde(default)]
    pub kinds: Vec<String>,
}

impl DigestDto {
    pub fn from_domain(digest: &monkey_domain::Digest) -> DigestDto {
        let coverage = digest.coverage();
        DigestDto {
            digest_version: digest.version(),
            bot: digest.bot().to_string(),
            kind: digest.kind().as_str().to_string(),
            scope: digest.scope().as_str().to_string(),
            generated_at: stamp_to_string(digest.generated_at()),
            input_at: stamp_to_string(digest.input_at()),
            input_fingerprint: digest.input_fingerprint().to_string(),
            lines: digest
                .lines()
                .iter()
                .map(|line| DigestLineDto {
                    kind: line.kind().as_str().to_string(),
                    text: line.text().to_string(),
                    refs: line.refs().to_vec(),
                })
                .collect(),
            suggestions: digest
                .suggestions()
                .iter()
                .map(|suggestion| DigestSuggestionDto {
                    kind: suggestion.kind().as_str().to_string(),
                    target_key: suggestion.target().key().to_string(),
                    target_value: suggestion.target().value().to_string(),
                    title: suggestion.title().to_string(),
                    detail: suggestion.detail().map(str::to_string),
                    refs: suggestion.refs().to_vec(),
                })
                .collect(),
            coverage: DigestCoverageDto {
                state: DigestStateCoverageDto {
                    status: "ok".to_string(),
                    read_at: stamp_to_string(coverage.read_at),
                },
                model: DigestModelCoverageDto {
                    model: coverage.model.clone(),
                    generated_ms: coverage.generated_ms,
                },
                github_pulls: DigestGitHubCoverageDto {
                    read: "cache_only".to_string(),
                    cached_rows: coverage.github_pulls.cached_rows,
                    unknown_refs: coverage.github_pulls.unknown_refs,
                },
                dropped: DigestDroppedDto {
                    lines: coverage.dropped.lines,
                    suggestions: coverage.dropped.suggestions,
                    unresolved_refs: coverage.dropped.unresolved_refs,
                    kinds: coverage.dropped.kinds.clone(),
                },
                limitations: coverage.limitations.clone(),
            },
        }
    }

    pub fn to_domain(&self) -> Result<monkey_domain::Digest, StoreError> {
        use monkey_domain::{
            BotKind, Digest, DigestCoverage, DigestDropped, DigestGitHubCoverage, DigestKind,
            DigestLine, DigestScope, DigestSuggestion, DigestTarget, Id, SuggestionKind,
        };
        let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
            what: "digest",
            why: error.to_string(),
        };
        let bot = Id::parse(self.bot.clone()).map_err(invalid)?;
        let kind = BotKind::parse(&self.kind).ok_or_else(|| StoreError::Invalid {
            what: "digest",
            why: format!("unknown bot kind {:?}", self.kind),
        })?;
        let scope = DigestScope::parse(&self.scope).ok_or_else(|| StoreError::Invalid {
            what: "digest",
            why: format!("unknown digest scope {:?}", self.scope),
        })?;
        let generated_at =
            stamp_from_string(&self.generated_at).ok_or_else(|| StoreError::Invalid {
                what: "digest",
                why: format!("unknown time {:?}", self.generated_at),
            })?;
        let input_at = stamp_from_string(&self.input_at).ok_or_else(|| StoreError::Invalid {
            what: "digest",
            why: format!("unknown time {:?}", self.input_at),
        })?;
        let lines = self
            .lines
            .iter()
            .map(|line| {
                let kind = DigestKind::parse(&line.kind).ok_or_else(|| StoreError::Invalid {
                    what: "digest",
                    why: format!("unknown line kind {:?}", line.kind),
                })?;
                DigestLine::new(kind, line.text.clone(), line.refs.clone()).map_err(invalid)
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        let suggestions = self
            .suggestions
            .iter()
            .map(|suggestion| {
                let kind =
                    SuggestionKind::parse(&suggestion.kind).ok_or_else(|| StoreError::Invalid {
                        what: "digest",
                        why: format!("unknown suggestion kind {:?}", suggestion.kind),
                    })?;
                let value = suggestion.target_value.clone();
                let target = match suggestion.target_key.as_str() {
                    "ask" => DigestTarget::Ask(Id::parse(value).map_err(invalid)?),
                    "dispatch" => DigestTarget::Dispatch(Id::parse(value).map_err(invalid)?),
                    "thread" => DigestTarget::Thread(Id::parse(value).map_err(invalid)?),
                    "pull" => DigestTarget::Pull(value),
                    other => {
                        return Err(StoreError::Invalid {
                            what: "digest",
                            why: format!("unknown suggestion target {other:?}"),
                        });
                    }
                };
                DigestSuggestion::new(
                    kind,
                    target,
                    suggestion.title.clone(),
                    suggestion.detail.clone(),
                    suggestion.refs.clone(),
                )
                .map_err(invalid)
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        if self.coverage.state.status != "ok" {
            return Err(StoreError::Invalid {
                what: "digest",
                why: format!(
                    "unknown coverage state status {:?}",
                    self.coverage.state.status
                ),
            });
        }
        if self.coverage.github_pulls.read != "cache_only" {
            return Err(StoreError::Invalid {
                what: "digest",
                why: format!(
                    "unknown github_pulls read mode {:?}",
                    self.coverage.github_pulls.read
                ),
            });
        }
        let read_at = stamp_from_string(&self.coverage.state.read_at).ok_or_else(|| {
            StoreError::Invalid {
                what: "digest",
                why: format!("unknown time {:?}", self.coverage.state.read_at),
            }
        })?;
        let coverage = DigestCoverage::new(
            read_at,
            self.coverage.model.model.clone(),
            self.coverage.model.generated_ms,
            DigestGitHubCoverage::new(
                self.coverage.github_pulls.cached_rows,
                self.coverage.github_pulls.unknown_refs,
            ),
            DigestDropped::new(
                self.coverage.dropped.lines,
                self.coverage.dropped.suggestions,
                self.coverage.dropped.unresolved_refs,
                self.coverage.dropped.kinds.clone(),
            ),
            self.coverage.limitations.clone(),
        )
        .map_err(invalid)?;
        Digest::restore(
            self.digest_version,
            bot,
            kind,
            scope,
            generated_at,
            input_at,
            self.input_fingerprint.clone(),
            lines,
            suggestions,
            coverage,
        )
        .map_err(invalid)
    }
}
