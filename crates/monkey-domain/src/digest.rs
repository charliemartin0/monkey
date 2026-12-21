//! A bot's grounded assistant digest: a short, typed model summary over the
//! bounded local snapshot, with citations that resolve against that snapshot.
//!
//! Nothing here serializes, reads files, calls a model or looks at a clock. The
//! constructors enforce the caps and closed shapes the wire and the store share.

use crate::{BotKind, DomainError, Id, Timestamp};

/// Most summary lines one digest can carry.
pub const DIGEST_LINE_LIMIT: usize = 8;
/// Most suggestions one digest can carry.
pub const DIGEST_SUGGESTION_LIMIT: usize = 5;
/// Longest summary line text, in characters.
pub const DIGEST_LINE_TEXT_LIMIT: usize = 240;
/// Longest suggestion title, in characters.
pub const DIGEST_SUGGESTION_TITLE_LIMIT: usize = 80;
/// Longest suggestion detail, in characters.
pub const DIGEST_SUGGESTION_DETAIL_LIMIT: usize = 240;
/// Most refs a line or suggestion can cite.
pub const DIGEST_REFS_LIMIT: usize = 6;
/// The digest contract version this build writes.
pub const DIGEST_VERSION: u32 = 1;

/// Which projection fed the digest: the root briefing or a bot's inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DigestScope {
    Root,
    Bot,
}

impl DigestScope {
    pub fn as_str(self) -> &'static str {
        match self {
            DigestScope::Root => "root",
            DigestScope::Bot => "bot",
        }
    }

    pub fn parse(value: &str) -> Option<DigestScope> {
        match value.trim() {
            "root" => Some(DigestScope::Root),
            "bot" => Some(DigestScope::Bot),
            _ => None,
        }
    }
}

/// What kind of summary line this is. Closed: there is no third kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DigestKind {
    /// Something that needs the person's attention.
    Attention,
    /// A grounded fact worth stating.
    Fact,
}

impl DigestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DigestKind::Attention => "attention",
            DigestKind::Fact => "fact",
        }
    }

    pub fn parse(value: &str) -> Option<DigestKind> {
        match value.trim() {
            "attention" => Some(DigestKind::Attention),
            "fact" => Some(DigestKind::Fact),
            _ => None,
        }
    }
}

/// The whole action vocabulary a suggestion can name. Closed: nothing writes
/// work, opens a pull request, marks one ready, applies changes or merges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SuggestionKind {
    AnswerAsk,
    DeclineAsk,
    AckCompletion,
    ReadResult,
    CheckPull,
    OpenThread,
}

impl SuggestionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SuggestionKind::AnswerAsk => "answer_ask",
            SuggestionKind::DeclineAsk => "decline_ask",
            SuggestionKind::AckCompletion => "ack_completion",
            SuggestionKind::ReadResult => "read_result",
            SuggestionKind::CheckPull => "check_pull",
            SuggestionKind::OpenThread => "open_thread",
        }
    }

    pub fn parse(value: &str) -> Option<SuggestionKind> {
        match value.trim() {
            "answer_ask" => Some(SuggestionKind::AnswerAsk),
            "decline_ask" => Some(SuggestionKind::DeclineAsk),
            "ack_completion" => Some(SuggestionKind::AckCompletion),
            "read_result" => Some(SuggestionKind::ReadResult),
            "check_pull" => Some(SuggestionKind::CheckPull),
            "open_thread" => Some(SuggestionKind::OpenThread),
            _ => None,
        }
    }

    fn takes(self, target: &DigestTarget) -> bool {
        matches!(
            (self, target),
            (SuggestionKind::AnswerAsk | SuggestionKind::DeclineAsk, DigestTarget::Ask(_))
                | (
                    SuggestionKind::AckCompletion | SuggestionKind::ReadResult,
                    DigestTarget::Dispatch(_)
                )
                | (SuggestionKind::CheckPull, DigestTarget::Pull(_))
                | (SuggestionKind::OpenThread, DigestTarget::Thread(_))
        )
    }

    fn target_key(self) -> &'static str {
        match self {
            SuggestionKind::AnswerAsk | SuggestionKind::DeclineAsk => "ask",
            SuggestionKind::AckCompletion | SuggestionKind::ReadResult => "dispatch",
            SuggestionKind::CheckPull => "pull",
            SuggestionKind::OpenThread => "thread",
        }
    }
}

/// What a suggestion points at: one existing record or recorded pull URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DigestTarget {
    Ask(Id),
    Dispatch(Id),
    Pull(String),
    Thread(Id),
}

impl DigestTarget {
    pub fn key(&self) -> &'static str {
        match self {
            DigestTarget::Ask(_) => "ask",
            DigestTarget::Dispatch(_) => "dispatch",
            DigestTarget::Pull(_) => "pull",
            DigestTarget::Thread(_) => "thread",
        }
    }

    pub fn value(&self) -> &str {
        match self {
            DigestTarget::Ask(id) | DigestTarget::Dispatch(id) | DigestTarget::Thread(id) => {
                id.as_str()
            }
            DigestTarget::Pull(url) => url,
        }
    }
}

/// One bounded summary line with its citations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestLine {
    kind: DigestKind,
    text: String,
    refs: Vec<String>,
}

impl DigestLine {
    pub fn new(
        kind: DigestKind,
        text: impl Into<String>,
        refs: Vec<String>,
    ) -> Result<DigestLine, DomainError> {
        let text = checked_text(text.into(), "a digest line", DIGEST_LINE_TEXT_LIMIT)?;
        let refs = checked_refs(refs)?;
        Ok(DigestLine { kind, text, refs })
    }

    pub fn kind(&self) -> DigestKind {
        self.kind
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn refs(&self) -> &[String] {
        &self.refs
    }
}

/// One next-step suggestion over an existing route, with its citations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestSuggestion {
    kind: SuggestionKind,
    target: DigestTarget,
    title: String,
    detail: Option<String>,
    refs: Vec<String>,
}

impl DigestSuggestion {
    pub fn new(
        kind: SuggestionKind,
        target: DigestTarget,
        title: impl Into<String>,
        detail: Option<String>,
        refs: Vec<String>,
    ) -> Result<DigestSuggestion, DomainError> {
        if !kind.takes(&target) {
            return Err(DomainError::invalid(format!(
                "suggestion kind {} needs a {} target, not {}",
                kind.as_str(),
                kind.target_key(),
                target.key()
            )));
        }
        if let DigestTarget::Pull(url) = &target
            && url.trim().is_empty()
        {
            return Err(DomainError::invalid(
                "a pull suggestion needs a recorded pull request url",
            ));
        }
        let title = checked_text(
            title.into(),
            "a digest suggestion title",
            DIGEST_SUGGESTION_TITLE_LIMIT,
        )?;
        let detail = match detail {
            None => None,
            Some(detail) => Some(checked_text(
                detail,
                "a digest suggestion detail",
                DIGEST_SUGGESTION_DETAIL_LIMIT,
            )?),
        };
        let refs = checked_refs(refs)?;
        Ok(DigestSuggestion {
            kind,
            target,
            title,
            detail,
            refs,
        })
    }

    pub fn kind(&self) -> SuggestionKind {
        self.kind
    }

    pub fn target(&self) -> &DigestTarget {
        &self.target
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    pub fn refs(&self) -> &[String] {
        &self.refs
    }
}

/// How much GitHub truth a digest input had: only resident cache rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DigestGitHubCoverage {
    pub cached_rows: usize,
    pub unknown_refs: usize,
}

impl DigestGitHubCoverage {
    pub fn new(cached_rows: usize, unknown_refs: usize) -> DigestGitHubCoverage {
        DigestGitHubCoverage {
            cached_rows,
            unknown_refs,
        }
    }
}

/// What validation dropped from the model's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DigestDropped {
    pub lines: usize,
    pub suggestions: usize,
    pub unresolved_refs: usize,
    pub kinds: Vec<String>,
}

impl DigestDropped {
    pub fn new(
        lines: usize,
        suggestions: usize,
        unresolved_refs: usize,
        kinds: Vec<String>,
    ) -> DigestDropped {
        DigestDropped {
            lines,
            suggestions,
            unresolved_refs,
            kinds,
        }
    }
}

/// What the digest was allowed to see and what it could not promise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestCoverage {
    /// When the local input was read.
    pub read_at: Timestamp,
    /// The model that wrote this digest.
    pub model: String,
    /// Wall-clock milliseconds the model call took.
    pub generated_ms: u64,
    pub github_pulls: DigestGitHubCoverage,
    pub dropped: DigestDropped,
    pub limitations: Vec<String>,
}

impl DigestCoverage {
    pub fn new(
        read_at: Timestamp,
        model: impl Into<String>,
        generated_ms: u64,
        github_pulls: DigestGitHubCoverage,
        dropped: DigestDropped,
        limitations: Vec<String>,
    ) -> Result<DigestCoverage, DomainError> {
        let model = model.into().trim().to_string();
        if model.is_empty() {
            return Err(DomainError::invalid("a digest needs the model that wrote it"));
        }
        Ok(DigestCoverage {
            read_at,
            model,
            generated_ms,
            github_pulls,
            dropped,
            limitations,
        })
    }
}

/// A stored digest: the typed model output and what it saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    version: u32,
    bot: Id,
    kind: BotKind,
    scope: DigestScope,
    generated_at: Timestamp,
    input_at: Timestamp,
    input_fingerprint: String,
    lines: Vec<DigestLine>,
    suggestions: Vec<DigestSuggestion>,
    coverage: DigestCoverage,
}

impl Digest {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        bot: Id,
        kind: BotKind,
        scope: DigestScope,
        generated_at: Timestamp,
        input_at: Timestamp,
        input_fingerprint: impl Into<String>,
        lines: Vec<DigestLine>,
        suggestions: Vec<DigestSuggestion>,
        coverage: DigestCoverage,
    ) -> Result<Digest, DomainError> {
        Digest::restore(
            DIGEST_VERSION,
            bot,
            kind,
            scope,
            generated_at,
            input_at,
            input_fingerprint,
            lines,
            suggestions,
            coverage,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        version: u32,
        bot: Id,
        kind: BotKind,
        scope: DigestScope,
        generated_at: Timestamp,
        input_at: Timestamp,
        input_fingerprint: impl Into<String>,
        lines: Vec<DigestLine>,
        suggestions: Vec<DigestSuggestion>,
        coverage: DigestCoverage,
    ) -> Result<Digest, DomainError> {
        if version != DIGEST_VERSION {
            return Err(DomainError::invalid(format!(
                "a digest is version {DIGEST_VERSION}, not {version}"
            )));
        }
        if (scope == DigestScope::Root) != (kind == BotKind::Root) {
            return Err(DomainError::invalid(
                "only the root bot uses the root digest scope, and the root bot uses only it",
            ));
        }
        let fingerprint = input_fingerprint.into().trim().to_string();
        if fingerprint.is_empty() {
            return Err(DomainError::invalid("a digest needs an input fingerprint"));
        }
        if lines.len() > DIGEST_LINE_LIMIT {
            return Err(DomainError::invalid(format!(
                "a digest has at most {DIGEST_LINE_LIMIT} lines, not {}",
                lines.len()
            )));
        }
        if suggestions.len() > DIGEST_SUGGESTION_LIMIT {
            return Err(DomainError::invalid(format!(
                "a digest has at most {DIGEST_SUGGESTION_LIMIT} suggestions, not {}",
                suggestions.len()
            )));
        }
        if lines.is_empty() && suggestions.is_empty() {
            return Err(DomainError::invalid(
                "a digest needs at least one line or suggestion",
            ));
        }
        Ok(Digest {
            version,
            bot,
            kind,
            scope,
            generated_at,
            input_at,
            input_fingerprint: fingerprint,
            lines,
            suggestions,
            coverage,
        })
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn bot(&self) -> &Id {
        &self.bot
    }

    pub fn kind(&self) -> BotKind {
        self.kind
    }

    pub fn scope(&self) -> DigestScope {
        self.scope
    }

    pub fn generated_at(&self) -> Timestamp {
        self.generated_at
    }

    pub fn input_at(&self) -> Timestamp {
        self.input_at
    }

    pub fn input_fingerprint(&self) -> &str {
        &self.input_fingerprint
    }

    pub fn lines(&self) -> &[DigestLine] {
        &self.lines
    }

    pub fn suggestions(&self) -> &[DigestSuggestion] {
        &self.suggestions
    }

    pub fn coverage(&self) -> &DigestCoverage {
        &self.coverage
    }
}

fn checked_text(raw: String, what: &str, limit: usize) -> Result<String, DomainError> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(DomainError::invalid(format!("{what} cannot be empty")));
    }
    let length = text.chars().count();
    if length > limit {
        return Err(DomainError::invalid(format!(
            "{what} is at most {limit} characters, not {length}"
        )));
    }
    Ok(text)
}

fn checked_refs(refs: Vec<String>) -> Result<Vec<String>, DomainError> {
    if refs.is_empty() {
        return Err(DomainError::invalid(
            "a digest line or suggestion needs at least one ref",
        ));
    }
    if refs.len() > DIGEST_REFS_LIMIT {
        return Err(DomainError::invalid(format!(
            "a digest line or suggestion cites at most {DIGEST_REFS_LIMIT} refs, not {}",
            refs.len()
        )));
    }
    let mut clean = Vec::with_capacity(refs.len());
    for raw in refs {
        let reference = raw.trim().to_string();
        if reference.is_empty() {
            return Err(DomainError::invalid("a digest ref cannot be empty"));
        }
        clean.push(reference);
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> Id {
        Id::parse(value).unwrap()
    }

    fn coverage() -> DigestCoverage {
        DigestCoverage::new(
            Timestamp::from_millis(10),
            "a-model",
            25,
            DigestGitHubCoverage::new(1, 2),
            DigestDropped::default(),
            vec!["a limitation".into()],
        )
        .unwrap()
    }

    fn line(kind: DigestKind, text: &str, refs: Vec<&str>) -> Result<DigestLine, DomainError> {
        DigestLine::new(kind, text, refs.into_iter().map(str::to_string).collect())
    }

    fn suggestion(
        kind: SuggestionKind,
        target: DigestTarget,
        title: &str,
        detail: Option<&str>,
        refs: Vec<&str>,
    ) -> Result<DigestSuggestion, DomainError> {
        DigestSuggestion::new(
            kind,
            target,
            title,
            detail.map(str::to_string),
            refs.into_iter().map(str::to_string).collect(),
        )
    }

    fn digest(
        lines: Vec<DigestLine>,
        suggestions: Vec<DigestSuggestion>,
    ) -> Result<Digest, DomainError> {
        Digest::new(
            id("bot-1"),
            BotKind::Project,
            DigestScope::Bot,
            Timestamp::from_millis(20),
            Timestamp::from_millis(10),
            "a".repeat(64),
            lines,
            suggestions,
            coverage(),
        )
    }

    #[test]
    fn line_and_suggestion_caps_are_enforced_not_trimmed() {
        assert!(line(DigestKind::Fact, &"x".repeat(240), vec!["ask:1"]).is_ok());
        assert!(line(DigestKind::Fact, &"x".repeat(241), vec!["ask:1"]).is_err());
        assert!(line(DigestKind::Fact, " ", vec!["ask:1"]).is_err());
        assert!(line(DigestKind::Fact, "text", vec![]).is_err());
        assert!(line(DigestKind::Fact, "text", vec![""; 1]).is_err());
        let refs: Vec<String> = (0..7).map(|n| format!("ask:{n}")).collect();
        assert!(DigestLine::new(DigestKind::Fact, "text", refs).is_err());

        let target = DigestTarget::Ask(id("a1"));
        assert!(
            suggestion(SuggestionKind::AnswerAsk, target.clone(), &"t".repeat(80), None, vec!["ask:a1"])
                .is_ok()
        );
        assert!(
            suggestion(SuggestionKind::AnswerAsk, target.clone(), &"t".repeat(81), None, vec!["ask:a1"])
                .is_err()
        );
        assert!(
            suggestion(
                SuggestionKind::AnswerAsk,
                target.clone(),
                "title",
                Some(&"d".repeat(241)),
                vec!["ask:a1"]
            )
            .is_err()
        );
        assert!(
            suggestion(SuggestionKind::AnswerAsk, target, "title", Some(""), vec!["ask:a1"]).is_err()
        );
    }

    #[test]
    fn suggestion_kinds_only_accept_their_matching_target() {
        assert!(suggestion(
            SuggestionKind::AnswerAsk,
            DigestTarget::Dispatch(id("d1")),
            "title",
            None,
            vec!["dispatch:d1"]
        )
        .is_err());
        assert!(suggestion(
            SuggestionKind::DeclineAsk,
            DigestTarget::Ask(id("a1")),
            "title",
            None,
            vec!["ask:a1"]
        )
        .is_ok());
        assert!(suggestion(
            SuggestionKind::AckCompletion,
            DigestTarget::Dispatch(id("d1")),
            "title",
            None,
            vec!["dispatch:d1"]
        )
        .is_ok());
        assert!(suggestion(
            SuggestionKind::ReadResult,
            DigestTarget::Ask(id("a1")),
            "title",
            None,
            vec!["ask:a1"]
        )
        .is_err());
        assert!(suggestion(
            SuggestionKind::CheckPull,
            DigestTarget::Pull("https://github.com/acme/demo/pull/1".into()),
            "title",
            None,
            vec!["pull:https://github.com/acme/demo/pull/1"]
        )
        .is_ok());
        assert!(suggestion(
            SuggestionKind::CheckPull,
            DigestTarget::Pull(" ".into()),
            "title",
            None,
            vec!["pull:x"]
        )
        .is_err());
        assert!(suggestion(
            SuggestionKind::OpenThread,
            DigestTarget::Thread(id("t1")),
            "title",
            None,
            vec!["thread:t1"]
        )
        .is_ok());
        assert!(suggestion(
            SuggestionKind::OpenThread,
            DigestTarget::Dispatch(id("d1")),
            "title",
            None,
            vec!["dispatch:d1"]
        )
        .is_err());
    }

    #[test]
    fn digest_enforces_counts_nonempty_and_scope_kind_pairing() {
        let facts: Vec<DigestLine> = (0..8)
            .map(|n| line(DigestKind::Fact, &format!("line {n}"), vec!["ask:1"]).unwrap())
            .collect();
        assert!(digest(facts.clone(), vec![]).is_ok());
        let mut too_many = facts.clone();
        too_many.push(line(DigestKind::Fact, "nine", vec!["ask:1"]).unwrap());
        assert!(digest(too_many, vec![]).is_err());

        let suggestions: Vec<DigestSuggestion> = (0..5)
            .map(|n| {
                suggestion(
                    SuggestionKind::AnswerAsk,
                    DigestTarget::Ask(id("a1")),
                    &format!("s {n}"),
                    None,
                    vec!["ask:a1"],
                )
                .unwrap()
            })
            .collect();
        assert!(digest(vec![], suggestions.clone()).is_ok());
        let mut too_many = suggestions;
        too_many.push(
            suggestion(
                SuggestionKind::AnswerAsk,
                DigestTarget::Ask(id("a1")),
                "six",
                None,
                vec!["ask:a1"],
            )
            .unwrap(),
        );
        assert!(digest(vec![], too_many).is_err());

        let allowed = line(DigestKind::Fact, "a line", vec!["ask:1"]).unwrap();
        assert!(digest(vec![], vec![]).is_err(), "an empty digest is not stored");
        assert!(digest(vec![allowed.clone()], vec![]).is_ok());

        let root_wrong_scope = Digest::new(
            id("bot-1"),
            BotKind::Root,
            DigestScope::Bot,
            Timestamp::from_millis(20),
            Timestamp::from_millis(10),
            "f",
            vec![allowed.clone()],
            vec![],
            coverage(),
        );
        assert!(root_wrong_scope.is_err());
        let child_wrong_scope = Digest::new(
            id("bot-1"),
            BotKind::Project,
            DigestScope::Root,
            Timestamp::from_millis(20),
            Timestamp::from_millis(10),
            "f",
            vec![allowed.clone()],
            vec![],
            coverage(),
        );
        assert!(child_wrong_scope.is_err());
        assert!(Digest::restore(
            2,
            id("bot-1"),
            BotKind::Project,
            DigestScope::Bot,
            Timestamp::from_millis(20),
            Timestamp::from_millis(10),
            "f",
            vec![allowed],
            vec![],
            coverage(),
        )
        .is_err());
    }
}
