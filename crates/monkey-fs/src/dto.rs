//! On-disk shapes. These are the adapter's own types: domain types never
//! serialize themselves.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use monkey_app::{Cost, StoreError};
use monkey_domain::{
    Annotation, AnnotationKind, Ask, AskResolution, Entry, Gate, Id, Issue, IssueStatus, Part,
    Point, Project, Role, Series, SessionId, Timestamp,
};

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectDto {
    pub id: String,
    pub name: String,
    pub roots: Vec<String>,
    pub created: String,
    #[serde(default)]
    pub captains: Vec<CaptainDto>,
    /// The shape before a captain carried threads: one captain, and one thread.
    /// Read when `captains` is empty, never written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// A captain on disk: its id, its name, and the threads it owns.
#[derive(Debug, Serialize, Deserialize)]
pub struct CaptainDto {
    pub id: String,
    pub name: String,
    pub threads: Vec<ThreadDto>,
}

/// A thread on disk: its id and the engine session it is bound to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ThreadDto {
    /// A thread as this build writes it.
    Session(ThreadRecord),
    /// A thread written before threads carried a session: one plain id.
    Id(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadRecord {
    pub id: String,
    pub session: String,
}

impl ThreadDto {
    pub fn id(&self) -> &str {
        match self {
            ThreadDto::Session(record) => &record.id,
            ThreadDto::Id(id) => id,
        }
    }

    /// The session id, stored with the thread or derived once from its id for a
    /// thread written before sessions existed. The derivation is a UUIDv5, so every
    /// read of an old thread names the same session.
    pub fn session(&self) -> String {
        match self {
            ThreadDto::Session(record) => record.session.clone(),
            ThreadDto::Id(id) => {
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, id.as_bytes()).to_string()
            }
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
    #[serde(default)]
    pub approval: bool,
    /// `open`, `answered` or `declined`.
    pub resolution: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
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
            approval: ask.is_approval(),
            resolution: ask.resolution().as_str().to_string(),
            answer: ask.resolution().answer().map(str::to_string),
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
        Ask::restore(
            id,
            at,
            self.title.clone(),
            self.detail.clone(),
            self.options.clone(),
            self.approval,
            resolution,
        )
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

/// A session id read from a project manifest, or the one an old thread derives.
pub fn session_from(value: &str) -> Result<SessionId, StoreError> {
    SessionId::parse(value).map_err(|error| StoreError::Invalid {
        what: "project.toml",
        why: error.to_string(),
    })
}

impl ProjectDto {
    /// The captains as stored, with the one-captain shape folded in.
    pub fn captains(&self) -> Vec<CaptainDto> {
        if !self.captains.is_empty() {
            return self
                .captains
                .iter()
                .map(|captain| CaptainDto {
                    id: captain.id.clone(),
                    name: captain.name.clone(),
                    threads: captain.threads.clone(),
                })
                .collect();
        }
        match &self.thread {
            Some(thread) => vec![CaptainDto {
                id: "captain".to_string(),
                name: self.name.clone(),
                threads: vec![ThreadDto::Id(thread.clone())],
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
    /// printed.
    Tool {
        call: String,
        name: String,
        command: String,
        output: Vec<String>,
    },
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
}

impl IssueDto {
    pub fn from_domain(issue: &Issue) -> IssueDto {
        IssueDto {
            id: issue.id().to_string(),
            captain: Some(issue.captain().to_string()),
            title: issue.title().to_string(),
            status: issue.status().as_str().to_string(),
            body: issue.body().to_string(),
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
        Issue::restore(id, captain, self.title.clone(), status, self.body.clone()).map_err(invalid)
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
        Entry::from_parts(id, at, role, parts).map_err(invalid_entry)
    }
}

pub fn project_to_domain(
    dto: ProjectDto,
    captains: Vec<monkey_domain::Captain>,
) -> Result<Project, StoreError> {
    let id = Id::parse(dto.id).map_err(invalid_project)?;
    let created = stamp_from_string(&dto.created).ok_or_else(|| StoreError::Invalid {
        what: "project.toml",
        why: format!("unknown time {:?}", dto.created),
    })?;
    Project::restore(id, dto.name, dto.roots, created, captains).map_err(invalid_project)
}

pub fn project_from_domain(project: &Project) -> ProjectDto {
    ProjectDto {
        id: project.id().to_string(),
        name: project.name().to_string(),
        roots: project.roots().to_vec(),
        created: stamp_to_string(project.created()),
        captains: project
            .captains()
            .iter()
            .map(|captain| CaptainDto {
                id: captain.id().to_string(),
                name: captain.name().to_string(),
                threads: captain
                    .threads()
                    .iter()
                    .map(|thread| {
                        ThreadDto::Session(ThreadRecord {
                            id: thread.id().to_string(),
                            session: thread.session_id().to_string(),
                        })
                    })
                    .collect(),
            })
            .collect(),
        thread: None,
    }
}

pub fn annotation_to_domain(dto: AnnotationDto) -> Result<Annotation, StoreError> {
    let id = Id::parse(dto.id).map_err(invalid_annotation)?;
    let kind = kind_from_str(&dto.kind).ok_or_else(|| StoreError::Invalid {
        what: "annotation",
        why: format!("unknown kind {:?}", dto.kind),
    })?;
    Annotation::restore(id, dto.version, dto.anchor, kind, dto.body, dto.replacement, dto.addressed)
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
        } => PartDto::Tool {
            call: call.clone(),
            name: name.clone(),
            command: command.clone(),
            output: output.clone(),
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
        } => Ok(Part::Tool {
            call: call.clone(),
            name: name.clone(),
            command: command.clone(),
            output: output.clone(),
        }),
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
