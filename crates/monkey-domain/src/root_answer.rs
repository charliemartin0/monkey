//! The optional, versioned, source-linked annotation a settled root person turn
//! may carry on its final assistant entry. Pure records and bounds only.

use crate::{DomainError, Id, Timestamp};

/// The root-answer contract version this build writes.
pub const ROOT_ANSWER_VERSION: u32 = 1;
/// Most sections one answer can carry.
pub const ROOT_ANSWER_SECTION_LIMIT: usize = 4;
/// Most items one section can carry.
pub const ROOT_ANSWER_ITEM_LIMIT: usize = 4;
/// Most sources one answer can carry.
pub const ROOT_ANSWER_SOURCE_LIMIT: usize = 8;
/// Most actions one answer can carry.
pub const ROOT_ANSWER_ACTION_LIMIT: usize = 3;
/// Most refs one item or action can cite.
pub const ROOT_ANSWER_REFS_LIMIT: usize = 4;
/// Longest section title, in characters.
pub const ROOT_ANSWER_TITLE_LIMIT: usize = 80;
/// Longest item text, in characters.
pub const ROOT_ANSWER_ITEM_TEXT_LIMIT: usize = 400;
/// Longest action or source label, in characters.
pub const ROOT_ANSWER_LABEL_LIMIT: usize = 80;
/// Longest coverage line, in characters.
pub const ROOT_ANSWER_COVERAGE_ITEM_LIMIT: usize = 240;
/// Most coverage lines one answer can carry.
pub const ROOT_ANSWER_COVERAGE_LIMIT: usize = 16;
/// Longest plain-text fallback summary, in characters.
pub const ROOT_ANSWER_SUMMARY_LIMIT: usize = 400;
/// Largest serialized candidate the host accepts for validation, in bytes.
pub const ROOT_ANSWER_CANDIDATE_MAX_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootAnswerStatus {
    Complete,
    Partial,
}

impl RootAnswerStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RootAnswerStatus::Complete => "complete",
            RootAnswerStatus::Partial => "partial",
        }
    }

    pub fn parse(value: &str) -> Option<RootAnswerStatus> {
        match value.trim() {
            "complete" => Some(RootAnswerStatus::Complete),
            "partial" => Some(RootAnswerStatus::Partial),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootAnswerSectionKind {
    Summary,
    Status,
    Evidence,
    NextSteps,
}

impl RootAnswerSectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RootAnswerSectionKind::Summary => "summary",
            RootAnswerSectionKind::Status => "status",
            RootAnswerSectionKind::Evidence => "evidence",
            RootAnswerSectionKind::NextSteps => "next_steps",
        }
    }

    pub fn parse(value: &str) -> Option<RootAnswerSectionKind> {
        match value.trim() {
            "summary" => Some(RootAnswerSectionKind::Summary),
            "status" => Some(RootAnswerSectionKind::Status),
            "evidence" => Some(RootAnswerSectionKind::Evidence),
            "next_steps" => Some(RootAnswerSectionKind::NextSteps),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootAnswerActionKind {
    OpenIssue,
    OpenThread,
    ReadResult,
    CheckPull,
}

impl RootAnswerActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RootAnswerActionKind::OpenIssue => "open_issue",
            RootAnswerActionKind::OpenThread => "open_thread",
            RootAnswerActionKind::ReadResult => "read_result",
            RootAnswerActionKind::CheckPull => "check_pull",
        }
    }

    pub fn parse(value: &str) -> Option<RootAnswerActionKind> {
        match value.trim() {
            "open_issue" => Some(RootAnswerActionKind::OpenIssue),
            "open_thread" => Some(RootAnswerActionKind::OpenThread),
            "read_result" => Some(RootAnswerActionKind::ReadResult),
            "check_pull" => Some(RootAnswerActionKind::CheckPull),
            _ => None,
        }
    }

    pub fn default_label(self) -> &'static str {
        match self {
            RootAnswerActionKind::OpenIssue => "Open issue",
            RootAnswerActionKind::OpenThread => "Open conversation",
            RootAnswerActionKind::ReadResult => "Read result",
            RootAnswerActionKind::CheckPull => "Check pull request",
        }
    }

    pub fn takes(self, target: &RootAnswerTarget) -> bool {
        matches!(
            (self, target),
            (RootAnswerActionKind::OpenIssue, RootAnswerTarget::Issue { .. })
                | (RootAnswerActionKind::OpenThread, RootAnswerTarget::Thread { .. })
                | (RootAnswerActionKind::ReadResult, RootAnswerTarget::Dispatch { .. })
                | (RootAnswerActionKind::CheckPull, RootAnswerTarget::Pull { .. })
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootAnswerSourceKind {
    Bot,
    Project,
    Ask,
    Thread,
    Issue,
    Dispatch,
    Pull,
    Proposal,
}

impl RootAnswerSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RootAnswerSourceKind::Bot => "bot",
            RootAnswerSourceKind::Project => "project",
            RootAnswerSourceKind::Ask => "ask",
            RootAnswerSourceKind::Thread => "thread",
            RootAnswerSourceKind::Issue => "issue",
            RootAnswerSourceKind::Dispatch => "dispatch",
            RootAnswerSourceKind::Pull => "pull",
            RootAnswerSourceKind::Proposal => "proposal",
        }
    }

    pub fn parse(value: &str) -> Option<RootAnswerSourceKind> {
        match value.trim() {
            "bot" => Some(RootAnswerSourceKind::Bot),
            "project" => Some(RootAnswerSourceKind::Project),
            "ask" => Some(RootAnswerSourceKind::Ask),
            "thread" => Some(RootAnswerSourceKind::Thread),
            "issue" => Some(RootAnswerSourceKind::Issue),
            "dispatch" => Some(RootAnswerSourceKind::Dispatch),
            "pull" => Some(RootAnswerSourceKind::Pull),
            "proposal" => Some(RootAnswerSourceKind::Proposal),
            _ => None,
        }
    }

    pub fn default_label(self) -> &'static str {
        match self {
            RootAnswerSourceKind::Bot => "Recorded bot",
            RootAnswerSourceKind::Project => "Recorded project",
            RootAnswerSourceKind::Ask => "Person ask",
            RootAnswerSourceKind::Thread => "Conversation",
            RootAnswerSourceKind::Issue => "Recorded issue",
            RootAnswerSourceKind::Dispatch => "Recorded dispatch",
            RootAnswerSourceKind::Pull => "Recorded pull request",
            RootAnswerSourceKind::Proposal => "Recorded proposal",
        }
    }
}

/// Where a source or navigation-only action points, in typed terms. Never an
/// arbitrary model URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootAnswerTarget {
    Bot {
        bot: Id,
    },
    Project {
        project: Id,
    },
    Ask {
        bot: Id,
        thread: Id,
        ask: Id,
    },
    Thread {
        bot: Id,
        thread: Id,
    },
    Issue {
        project: Id,
        issue: Id,
    },
    Dispatch {
        bot: Id,
        dispatch: Id,
    },
    Pull {
        repo: String,
        number: u64,
        url: String,
    },
    Proposal {
        proposal: Id,
    },
}

impl RootAnswerTarget {
    pub fn kind(&self) -> RootAnswerSourceKind {
        match self {
            RootAnswerTarget::Bot { .. } => RootAnswerSourceKind::Bot,
            RootAnswerTarget::Project { .. } => RootAnswerSourceKind::Project,
            RootAnswerTarget::Ask { .. } => RootAnswerSourceKind::Ask,
            RootAnswerTarget::Thread { .. } => RootAnswerSourceKind::Thread,
            RootAnswerTarget::Issue { .. } => RootAnswerSourceKind::Issue,
            RootAnswerTarget::Dispatch { .. } => RootAnswerSourceKind::Dispatch,
            RootAnswerTarget::Pull { .. } => RootAnswerSourceKind::Pull,
            RootAnswerTarget::Proposal { .. } => RootAnswerSourceKind::Proposal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAnswerItem {
    text: String,
    refs: Vec<String>,
}

impl RootAnswerItem {
    pub fn new(text: impl Into<String>, refs: Vec<String>) -> Result<RootAnswerItem, DomainError> {
        let text = checked_text(text.into(), "a root answer item", ROOT_ANSWER_ITEM_TEXT_LIMIT)?;
        let refs = checked_refs(refs, "a root answer item")?;
        Ok(RootAnswerItem { text, refs })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn refs(&self) -> &[String] {
        &self.refs
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAnswerSection {
    kind: RootAnswerSectionKind,
    title: String,
    items: Vec<RootAnswerItem>,
}

impl RootAnswerSection {
    pub fn new(
        kind: RootAnswerSectionKind,
        title: impl Into<String>,
        items: Vec<RootAnswerItem>,
    ) -> Result<RootAnswerSection, DomainError> {
        let title = checked_text(title.into(), "a root answer section title", ROOT_ANSWER_TITLE_LIMIT)?;
        if items.is_empty() {
            return Err(DomainError::invalid("a root answer section needs at least one item"));
        }
        if items.len() > ROOT_ANSWER_ITEM_LIMIT {
            return Err(DomainError::invalid(format!(
                "a root answer section holds at most {ROOT_ANSWER_ITEM_LIMIT} items"
            )));
        }
        Ok(RootAnswerSection { kind, title, items })
    }

    pub fn kind(&self) -> RootAnswerSectionKind {
        self.kind
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn items(&self) -> &[RootAnswerItem] {
        &self.items
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAnswerSource {
    reference: String,
    kind: RootAnswerSourceKind,
    label: String,
    observed_at: Timestamp,
    target: RootAnswerTarget,
    fields: Vec<(String, String)>,
}

impl RootAnswerSource {
    pub fn new(
        reference: impl Into<String>,
        kind: RootAnswerSourceKind,
        label: impl Into<String>,
        observed_at: Timestamp,
        target: RootAnswerTarget,
    ) -> Result<RootAnswerSource, DomainError> {
        let reference = reference.into().trim().to_string();
        if reference.is_empty() || reference.chars().count() > 200 || reference.chars().any(char::is_whitespace) {
            return Err(DomainError::invalid("a root answer source needs a compact ref"));
        }
        if kind != target.kind() {
            return Err(DomainError::invalid(format!(
                "a root answer source of kind {} cannot carry a {} target",
                kind.as_str(),
                target.kind().as_str()
            )));
        }
        let label = checked_text(label.into(), "a root answer source label", ROOT_ANSWER_LABEL_LIMIT)?;
        Ok(RootAnswerSource {
            reference,
            kind,
            label,
            observed_at,
            target,
            fields: Vec::new(),
        })
    }

    pub fn with_fields(mut self, fields: Vec<(String, String)>) -> RootAnswerSource {
        self.fields = fields;
        self
    }

    pub fn reference(&self) -> &str {
        &self.reference
    }

    pub fn kind(&self) -> RootAnswerSourceKind {
        self.kind
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn observed_at(&self) -> Timestamp {
        self.observed_at
    }

    pub fn target(&self) -> &RootAnswerTarget {
        &self.target
    }

    /// Selected recorded fields the source carried when it was presented. Not
    /// part of the stored annotation's contract fields; retained for validation
    /// and follow-up evidence checks.
    pub fn fields(&self) -> &[(String, String)] {
        &self.fields
    }

    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(known, _)| known == key)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAnswerAction {
    kind: RootAnswerActionKind,
    label: String,
    target: RootAnswerTarget,
    refs: Vec<String>,
}

impl RootAnswerAction {
    pub fn new(
        kind: RootAnswerActionKind,
        label: impl Into<String>,
        target: RootAnswerTarget,
        refs: Vec<String>,
    ) -> Result<RootAnswerAction, DomainError> {
        if !kind.takes(&target) {
            return Err(DomainError::invalid(format!(
                "root answer action {} cannot carry a {} target",
                kind.as_str(),
                target.kind().as_str()
            )));
        }
        let label = checked_text(label.into(), "a root answer action label", ROOT_ANSWER_LABEL_LIMIT)?;
        let refs = checked_refs(refs, "a root answer action")?;
        Ok(RootAnswerAction {
            kind,
            label,
            target,
            refs,
        })
    }

    pub fn kind(&self) -> RootAnswerActionKind {
        self.kind
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn target(&self) -> &RootAnswerTarget {
        &self.target
    }

    pub fn refs(&self) -> &[String] {
        &self.refs
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootAnswer {
    version: u32,
    person_entry_id: Id,
    status: RootAnswerStatus,
    observed_at: Timestamp,
    coverage: Vec<String>,
    sections: Vec<RootAnswerSection>,
    sources: Vec<RootAnswerSource>,
    actions: Vec<RootAnswerAction>,
}

impl RootAnswer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        person_entry_id: Id,
        status: RootAnswerStatus,
        observed_at: Timestamp,
        coverage: Vec<String>,
        sections: Vec<RootAnswerSection>,
        sources: Vec<RootAnswerSource>,
        actions: Vec<RootAnswerAction>,
    ) -> Result<RootAnswer, DomainError> {
        RootAnswer::restore(
            ROOT_ANSWER_VERSION,
            person_entry_id,
            status,
            observed_at,
            coverage,
            sections,
            sources,
            actions,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        version: u32,
        person_entry_id: Id,
        status: RootAnswerStatus,
        observed_at: Timestamp,
        coverage: Vec<String>,
        sections: Vec<RootAnswerSection>,
        sources: Vec<RootAnswerSource>,
        actions: Vec<RootAnswerAction>,
    ) -> Result<RootAnswer, DomainError> {
        if version != ROOT_ANSWER_VERSION {
            return Err(DomainError::invalid(format!(
                "a root answer is version {ROOT_ANSWER_VERSION}, not {version}"
            )));
        }
        if sections.is_empty() {
            return Err(DomainError::invalid("a root answer needs at least one section"));
        }
        if sections.len() > ROOT_ANSWER_SECTION_LIMIT {
            return Err(DomainError::invalid(format!(
                "a root answer holds at most {ROOT_ANSWER_SECTION_LIMIT} sections"
            )));
        }
        if sources.is_empty() {
            return Err(DomainError::invalid("a root answer needs at least one source"));
        }
        if sources.len() > ROOT_ANSWER_SOURCE_LIMIT {
            return Err(DomainError::invalid(format!(
                "a root answer holds at most {ROOT_ANSWER_SOURCE_LIMIT} sources"
            )));
        }
        if actions.len() > ROOT_ANSWER_ACTION_LIMIT {
            return Err(DomainError::invalid(format!(
                "a root answer holds at most {ROOT_ANSWER_ACTION_LIMIT} actions"
            )));
        }
        if coverage.len() > ROOT_ANSWER_COVERAGE_LIMIT {
            return Err(DomainError::invalid(format!(
                "a root answer holds at most {ROOT_ANSWER_COVERAGE_LIMIT} coverage lines"
            )));
        }
        let coverage = coverage
            .into_iter()
            .map(|line| checked_text(line, "a root answer coverage line", ROOT_ANSWER_COVERAGE_ITEM_LIMIT))
            .collect::<Result<Vec<_>, _>>()?;
        let mut seen_sources = std::collections::HashSet::new();
        for source in &sources {
            if !seen_sources.insert(source.reference.clone()) {
                return Err(DomainError::invalid(format!(
                    "root answer source {} is repeated",
                    source.reference
                )));
            }
        }
        for section in &sections {
            for item in &section.items {
                for reference in &item.refs {
                    if !seen_sources.contains(reference) {
                        return Err(DomainError::invalid(format!(
                            "root answer item cites missing source {reference}"
                        )));
                    }
                }
            }
        }
        for action in &actions {
            for reference in &action.refs {
                if !seen_sources.contains(reference) {
                    return Err(DomainError::invalid(format!(
                        "root answer action cites missing source {reference}"
                    )));
                }
            }
        }
        Ok(RootAnswer {
            version,
            person_entry_id,
            status,
            observed_at,
            coverage,
            sections,
            sources,
            actions,
        })
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn person_entry_id(&self) -> &Id {
        &self.person_entry_id
    }

    pub fn status(&self) -> RootAnswerStatus {
        self.status
    }

    pub fn observed_at(&self) -> Timestamp {
        self.observed_at
    }

    pub fn coverage(&self) -> &[String] {
        &self.coverage
    }

    pub fn sections(&self) -> &[RootAnswerSection] {
        &self.sections
    }

    pub fn sources(&self) -> &[RootAnswerSource] {
        &self.sources
    }

    pub fn actions(&self) -> &[RootAnswerAction] {
        &self.actions
    }

    pub fn source(&self, reference: &str) -> Option<&RootAnswerSource> {
        self.sources
            .iter()
            .find(|source| source.reference == reference)
    }
}

fn checked_text(text: String, what: &str, limit: usize) -> Result<String, DomainError> {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Err(DomainError::invalid(format!("{what} cannot be empty")));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(DomainError::invalid(format!(
            "{what} cannot contain control characters"
        )));
    }
    if trimmed.chars().count() > limit {
        return Err(DomainError::invalid(format!(
            "{what} cannot be longer than {limit} characters"
        )));
    }
    Ok(trimmed)
}

fn checked_refs(refs: Vec<String>, what: &str) -> Result<Vec<String>, DomainError> {
    if refs.is_empty() {
        return Err(DomainError::invalid(format!(
            "{what} needs at least one source ref"
        )));
    }
    if refs.len() > ROOT_ANSWER_REFS_LIMIT {
        return Err(DomainError::invalid(format!(
            "{what} cites at most {ROOT_ANSWER_REFS_LIMIT} sources"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(refs.len());
    for reference in refs {
        let reference = reference.trim().to_string();
        if reference.is_empty() {
            return Err(DomainError::invalid(format!(
                "{what} has an empty source ref"
            )));
        }
        if seen.insert(reference.clone()) {
            out.push(reference);
        }
    }
    Ok(out)
}
