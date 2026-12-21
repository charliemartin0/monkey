//! App-owned schema validation and per-turn staging for the optional typed
//! root answer. The model proposes text, refs and navigation-only actions; the
//! host owns identities, status, timestamps, source labels and targets.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use monkey_domain::{
    Id, ROOT_ANSWER_ACTION_LIMIT, ROOT_ANSWER_CANDIDATE_MAX_BYTES, ROOT_ANSWER_COVERAGE_ITEM_LIMIT,
    ROOT_ANSWER_COVERAGE_LIMIT, ROOT_ANSWER_ITEM_LIMIT, ROOT_ANSWER_ITEM_TEXT_LIMIT,
    ROOT_ANSWER_LABEL_LIMIT, ROOT_ANSWER_REFS_LIMIT, ROOT_ANSWER_SECTION_LIMIT,
    ROOT_ANSWER_SOURCE_LIMIT, ROOT_ANSWER_SUMMARY_LIMIT, ROOT_ANSWER_TITLE_LIMIT,
    RootAnswer, RootAnswerAction, RootAnswerActionKind, RootAnswerItem, RootAnswerSection,
    RootAnswerSectionKind, RootAnswerSource, RootAnswerStatus,
    RootAnswerTarget, Timestamp,
};
use serde_json::Value;

/// What the briefing renderer actually presented in one root snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootBriefingCoverage {
    /// Bounded plain-word omissions the host knows about this snapshot.
    pub omissions: Vec<String>,
    /// The rendered snapshot was cut by its total character cap.
    pub truncated: bool,
    /// Some presented text field was clipped.
    pub clipped_fields: bool,
    /// Some row details (options, labels, roots) were omitted.
    pub details_omitted: bool,
    /// Reading local state failed; no structured annotation is eligible.
    pub unavailable: bool,
}

impl RootBriefingCoverage {
    /// Whether the snapshot was complete enough for a `complete` annotation.
    pub fn complete(&self) -> bool {
        !self.unavailable
            && !self.truncated
            && !self.clipped_fields
            && !self.details_omitted
            && self.omissions.is_empty()
    }

    pub fn available(&self) -> bool {
        !self.unavailable
    }
}

/// One presented row's source metadata and selected fields, kept beside the
/// prompt only for this turn's validation and never re-read later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryEntry {
    pub source: RootAnswerSource,
    pub read_result: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootAnswerRegistry {
    entries: Vec<RegistryEntry>,
    by_ref: HashMap<String, usize>,
}

impl RootAnswerRegistry {
    pub fn new() -> RootAnswerRegistry {
        RootAnswerRegistry::default()
    }

    pub fn insert(&mut self, source: RootAnswerSource, read_result: bool) {
        let reference = source.reference().to_string();
        if let Some(index) = self.by_ref.get(&reference).copied() {
            let existing = &mut self.entries[index];
            existing.read_result |= read_result;
            if existing.source.field("status").is_none() {
                existing.source = source;
            }
            return;
        }
        let index = self.entries.len();
        self.by_ref.insert(reference, index);
        self.entries.push(RegistryEntry {
            source,
            read_result,
        });
    }

    pub fn get(&self, reference: &str) -> Option<&RegistryEntry> {
        self.by_ref
            .get(reference)
            .and_then(|index| self.entries.get(*index))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn sources(&self) -> impl Iterator<Item = &RootAnswerSource> {
        self.entries.iter().map(|entry| &entry.source)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RootAnswerDropped {
    pub sections: usize,
    pub items: usize,
    pub actions: usize,
    pub refs: usize,
}

impl RootAnswerDropped {
    pub fn any(self) -> bool {
        self.sections > 0 || self.items > 0 || self.actions > 0 || self.refs > 0
    }

    pub fn note(self) -> String {
        let mut parts = Vec::new();
        if self.sections > 0 {
            parts.push(format!("{} section(s)", self.sections));
        }
        if self.items > 0 {
            parts.push(format!("{} item(s)", self.items));
        }
        if self.actions > 0 {
            parts.push(format!("{} action(s)", self.actions));
        }
        if self.refs > 0 {
            parts.push(format!("{} unresolved reference(s)", self.refs));
        }
        format!("Validation omitted {} from the proposed answer.", parts.join(", "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedSubmission {
    pub summary: String,
    pub answer: RootAnswer,
    pub dropped: RootAnswerDropped,
}

#[derive(Debug, Clone)]
pub struct SubmissionContext {
    pub person_entry_id: Id,
    pub registry: RootAnswerRegistry,
    pub observed_at: Timestamp,
    pub coverage: RootBriefingCoverage,
}

/// Validates one `monkey.submit_root_answer` proposal against exactly the
/// rows presented for this turn. Returns a bounded plain fallback summary and
/// the host-owned typed annotation, or a small error string suitable to hand
/// back to the engine for at most one correction.
pub fn validate_submission(
    args: &Value,
    context: &SubmissionContext,
) -> Result<ValidatedSubmission, String> {
    let encoded = serde_json::to_string(args)
        .map_err(|_| "root answer arguments are not valid JSON".to_string())?;
    if encoded.len() > ROOT_ANSWER_CANDIDATE_MAX_BYTES {
        return Err(format!(
            "root answer is {} bytes; the cap is {ROOT_ANSWER_CANDIDATE_MAX_BYTES} bytes",
            encoded.len()
        ));
    }
    if !context.coverage.available() {
        return Err("this turn's state snapshot is unavailable; answer normally".to_string());
    }
    let object = args
        .as_object()
        .ok_or_else(|| "root answer arguments must be a JSON object".to_string())?;
    check_keys(object, &["summary", "sections", "actions"], "root answer")?;
    let summary_raw = object
        .get("summary")
        .and_then(Value::as_str)
        .ok_or_else(|| "\"summary\" must be a plain string".to_string())?;
    let summary = checked_plain(summary_raw, ROOT_ANSWER_SUMMARY_LIMIT, "summary")?;
    let raw_sections = object
        .get("sections")
        .and_then(Value::as_array)
        .ok_or_else(|| "\"sections\" must be an array".to_string())?;
    if raw_sections.is_empty() {
        return Err("root answer needs at least one section".to_string());
    }
    if raw_sections.len() > ROOT_ANSWER_SECTION_LIMIT {
        return Err(format!(
            "root answer carries {} sections; the cap is {ROOT_ANSWER_SECTION_LIMIT}",
            raw_sections.len()
        ));
    }
    let empty_actions = Vec::new();
    let raw_actions = match object.get("actions") {
        None | Some(Value::Null) => &empty_actions,
        Some(Value::Array(rows)) => rows,
        Some(_) => return Err("\"actions\" must be an array".to_string()),
    };
    if raw_actions.len() > ROOT_ANSWER_ACTION_LIMIT {
        return Err(format!(
            "root answer carries {} actions; the cap is {ROOT_ANSWER_ACTION_LIMIT}",
            raw_actions.len()
        ));
    }

    let mut dropped = RootAnswerDropped::default();
    let mut used_refs: Vec<String> = Vec::new();
    let mut used_set: HashSet<String> = HashSet::new();
    let mut sections: Vec<RootAnswerSection> = Vec::new();

    for raw_section in raw_sections {
        let section = raw_section
            .as_object()
            .ok_or_else(|| "every section must be an object".to_string())?;
        check_keys(section, &["kind", "title", "items"], "section")?;
        let kind_raw = section
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "a section needs a string \"kind\"".to_string())?;
        let title_raw = section
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| "a section needs a string \"title\"".to_string())?;
        let raw_items = section
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| "a section needs an \"items\" array".to_string())?;
        if raw_items.len() > ROOT_ANSWER_ITEM_LIMIT {
            return Err(format!(
                "a section carries {} items; the cap is {ROOT_ANSWER_ITEM_LIMIT}",
                raw_items.len()
            ));
        }
        let Some(kind) = RootAnswerSectionKind::parse(kind_raw) else {
            dropped.sections += 1;
            continue;
        };
        let title = match checked_plain(title_raw, ROOT_ANSWER_TITLE_LIMIT, "section title") {
            Ok(title) => title,
            Err(_) => {
                dropped.sections += 1;
                continue;
            }
        };
        let mut items = Vec::new();
        for raw_item in raw_items {
            let item = raw_item
                .as_object()
                .ok_or_else(|| "every item must be an object".to_string())?;
            check_keys(item, &["text", "refs"], "item")?;
            let text_raw = item
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "an item needs a string \"text\"".to_string())?;
            let refs_raw = item
                .get("refs")
                .and_then(Value::as_array)
                .ok_or_else(|| "an item needs a \"refs\" array".to_string())?;
            let refs = refs_raw
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| "item refs must all be strings".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?;
            if refs.is_empty() || refs.len() > ROOT_ANSWER_REFS_LIMIT {
                dropped.items += 1;
                dropped.refs += refs.len();
                continue;
            }
            let text = match checked_plain(text_raw, ROOT_ANSWER_ITEM_TEXT_LIMIT, "item text") {
                Ok(text) => text,
                Err(_) => {
                    dropped.items += 1;
                    continue;
                }
            };
            let mut valid_refs = Vec::new();
            for reference in refs {
                let reference = reference.trim().to_string();
                if context.registry.get(&reference).is_none() {
                    dropped.refs += 1;
                    continue;
                }
                if used_set.contains(&reference) {
                    if !valid_refs.contains(&reference) {
                        valid_refs.push(reference);
                    }
                    continue;
                }
                if used_refs.len() >= ROOT_ANSWER_SOURCE_LIMIT {
                    dropped.refs += 1;
                    continue;
                }
                used_set.insert(reference.clone());
                used_refs.push(reference.clone());
                if !valid_refs.contains(&reference) {
                    valid_refs.push(reference);
                }
            }
            if valid_refs.is_empty() {
                dropped.items += 1;
                continue;
            }
            items.push(
                RootAnswerItem::new(text, valid_refs).map_err(|error| error.to_string())?,
            );
        }
        if items.is_empty() {
            dropped.sections += 1;
            continue;
        }
        sections.push(
            RootAnswerSection::new(kind, title, items).map_err(|error| error.to_string())?,
        );
    }

    let mut actions: Vec<RootAnswerAction> = Vec::new();
    for raw_action in raw_actions {
        let action = raw_action
            .as_object()
            .ok_or_else(|| "every action must be an object".to_string())?;
        check_keys(action, &["kind", "label", "refs", "target"], "action")?;
        let kind_raw = action
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "an action needs a string \"kind\"".to_string())?;
        let refs_raw = action
            .get("refs")
            .and_then(Value::as_array)
            .ok_or_else(|| "an action needs a \"refs\" array".to_string())?;
        let refs = refs_raw
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "action refs must all be strings".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let label_raw = match action.get("label") {
            None | Some(Value::Null) => None,
            Some(Value::String(label)) => Some(label.as_str()),
            Some(_) => return Err("an action label must be a plain string".to_string()),
        };
        let target_raw = match action.get("target") {
            None | Some(Value::Null) => None,
            Some(value @ Value::Object(_)) => Some(value),
            Some(_) => return Err("an action target must be an object".to_string()),
        };
        let Some(kind) = RootAnswerActionKind::parse(kind_raw) else {
            dropped.actions += 1;
            continue;
        };
        let label = match label_raw {
            None => kind.default_label().to_string(),
            Some(raw) => match checked_plain(raw, ROOT_ANSWER_LABEL_LIMIT, "action label") {
                Ok(label) => label,
                Err(_) => {
                    dropped.actions += 1;
                    continue;
                }
            },
        };
        if refs.is_empty() || refs.len() > ROOT_ANSWER_REFS_LIMIT {
            dropped.actions += 1;
            dropped.refs += refs.len();
            continue;
        }
        let mut action_refs = Vec::new();
        let mut refs_valid = true;
        let mut would_add = Vec::new();
        for reference in refs {
            let reference = reference.trim().to_string();
            if context.registry.get(&reference).is_none() {
                dropped.refs += 1;
                refs_valid = false;
                continue;
            }
            if !used_set.contains(&reference)
                && used_refs.len() + would_add.len() >= ROOT_ANSWER_SOURCE_LIMIT
            {
                dropped.refs += 1;
                refs_valid = false;
                continue;
            }
            if !used_set.contains(&reference) && !would_add.contains(&reference) {
                would_add.push(reference.clone());
            }
            if !action_refs.contains(&reference) {
                action_refs.push(reference);
            }
        }
        if !refs_valid || action_refs.is_empty() {
            dropped.actions += 1;
            continue;
        }
        let resolved = action_refs.iter().find_map(|reference| {
            let entry = context.registry.get(reference)?;
            action_source_compatible(kind, entry).then_some((reference, entry))
        });
        let Some((_, entry)) = resolved else {
            dropped.actions += 1;
            continue;
        };
        let target = entry.source.target().clone();
        if let Some(supplied) = target_raw
            && !supplied_target_matches(supplied, &target)
        {
            dropped.actions += 1;
            continue;
        }
        for reference in would_add {
            if used_set.insert(reference.clone()) {
                used_refs.push(reference);
            }
        }
        actions.push(
            RootAnswerAction::new(kind, label, target, action_refs)
                .map_err(|error| error.to_string())?,
        );
    }

    if sections.is_empty() {
        return Err(
            "no valid section or item cited a presented source; answer normally or correct the call"
                .to_string(),
        );
    }
    let sources: Vec<RootAnswerSource> = used_refs
        .iter()
        .filter_map(|reference| context.registry.get(reference))
        .map(|entry| entry.source.clone())
        .collect();
    let mut coverage_lines: Vec<String> = context
        .coverage
        .omissions
        .iter()
        .map(|line| clip_line(line))
        .collect();
    for (flagged, note) in [
        (
            context.coverage.truncated,
            "The snapshot was truncated to fit its character cap; remaining rows were omitted.",
        ),
        (
            context.coverage.clipped_fields,
            "Some text fields were clipped in this snapshot.",
        ),
        (
            context.coverage.details_omitted,
            "Some row details (options, labels or roots) were omitted from this snapshot.",
        ),
    ] {
        if flagged && !coverage_lines.iter().any(|line| line == note) {
            coverage_lines.push(clip_line(note));
        }
    }
    if dropped.any() {
        coverage_lines.push(clip_line(&dropped.note()));
    }
    if coverage_lines.len() > ROOT_ANSWER_COVERAGE_LIMIT {
        coverage_lines.truncate(ROOT_ANSWER_COVERAGE_LIMIT - 1);
        coverage_lines.push("Additional snapshot omissions were omitted from this list.".to_string());
    }
    let partial = !context.coverage.complete() || dropped.any();
    let status = if partial {
        RootAnswerStatus::Partial
    } else {
        RootAnswerStatus::Complete
    };
    let answer = RootAnswer::new(
        context.person_entry_id.clone(),
        status,
        context.observed_at,
        coverage_lines,
        sections,
        sources,
        actions,
    )
    .map_err(|error| error.to_string())?;
    Ok(ValidatedSubmission {
        summary,
        answer,
        dropped,
    })
}

fn action_source_compatible(kind: RootAnswerActionKind, entry: &RegistryEntry) -> bool {
    match (kind, entry.source.target()) {
        (RootAnswerActionKind::OpenIssue, RootAnswerTarget::Issue { .. }) => true,
        (RootAnswerActionKind::OpenThread, RootAnswerTarget::Thread { .. }) => true,
        (RootAnswerActionKind::ReadResult, RootAnswerTarget::Dispatch { .. }) => entry.read_result,
        (RootAnswerActionKind::CheckPull, RootAnswerTarget::Pull { .. }) => {
            entry.source.field("valid_github_url") == Some("true")
        }
        _ => false,
    }
}

fn check_keys(
    object: &serde_json::Map<String, Value>,
    allowed: &[&str],
    what: &str,
) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown {what} field {key:?}"));
        }
    }
    Ok(())
}

fn checked_plain(raw: &str, limit: usize, what: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(format!("{what} cannot be empty"));
    }
    if text.chars().count() > limit {
        return Err(format!("{what} cannot be longer than {limit} characters"));
    }
    if text.chars().any(|ch| ch.is_control()) {
        return Err(format!("{what} cannot contain control characters"));
    }
    if text.contains('`') {
        return Err(format!("{what} cannot contain code or markup"));
    }
    if has_html_tag(text) {
        return Err(format!("{what} cannot contain HTML or markup"));
    }
    if has_url(text) {
        return Err(format!("{what} cannot contain a URL"));
    }
    if text.contains("![") || text.contains("](") || text.contains("{{") || text.contains("}}") {
        return Err(format!("{what} cannot contain markup"));
    }
    Ok(text.to_string())
}

fn has_html_tag(text: &str) -> bool {
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'<' {
            continue;
        }
        if let Some(next) = bytes.get(index + 1)
            && (next.is_ascii_alphabetic() || matches!(next, b'/' | b'!' | b'?' | b'='))
        {
            return true;
        }
    }
    false
}

fn has_url(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("www.")
        || lower.contains("javascript:")
        || lower.contains("data:")
        || lower.contains("file:")
        || lower.contains("://")
    {
        return true;
    }
    false
}

fn clip_line(line: &str) -> String {
    let flat = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= ROOT_ANSWER_COVERAGE_ITEM_LIMIT {
        return flat;
    }
    let mut cut: String = flat
        .chars()
        .take(ROOT_ANSWER_COVERAGE_ITEM_LIMIT.saturating_sub(1))
        .collect();
    cut.push('…');
    cut
}

fn supplied_target_matches(supplied: &Value, target: &RootAnswerTarget) -> bool {
    let Some(object) = supplied.as_object() else {
        return false;
    };
    let allowed: &[&str] = match target {
        RootAnswerTarget::Bot { .. } => &["kind", "bot"],
        RootAnswerTarget::Project { .. } => &["kind", "project"],
        RootAnswerTarget::Ask { .. } => &["kind", "bot", "thread", "ask"],
        RootAnswerTarget::Thread { .. } => &["kind", "bot", "thread"],
        RootAnswerTarget::Issue { .. } => &["kind", "project", "issue"],
        RootAnswerTarget::Dispatch { .. } => &["kind", "bot", "dispatch"],
        RootAnswerTarget::Pull { .. } => &["kind", "repo", "number", "url"],
        RootAnswerTarget::Proposal { .. } => &["kind", "proposal"],
    };
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return false;
    }
    if let Some(kind) = object.get("kind")
        && kind.as_str() != Some(target.kind().as_str())
    {
        return false;
    }
    let text_eq = |key: &str, expected: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| value.trim() == expected)
    };
    match target {
        RootAnswerTarget::Bot { bot } => text_eq("bot", bot.as_str()),
        RootAnswerTarget::Project { project } => text_eq("project", project.as_str()),
        RootAnswerTarget::Ask { bot, thread, ask } => {
            text_eq("bot", bot.as_str()) && text_eq("thread", thread.as_str()) && text_eq("ask", ask.as_str())
        }
        RootAnswerTarget::Thread { bot, thread } => {
            text_eq("bot", bot.as_str()) && text_eq("thread", thread.as_str())
        }
        RootAnswerTarget::Issue { project, issue } => {
            text_eq("project", project.as_str()) && text_eq("issue", issue.as_str())
        }
        RootAnswerTarget::Dispatch { bot, dispatch } => {
            text_eq("bot", bot.as_str()) && text_eq("dispatch", dispatch.as_str())
        }
        RootAnswerTarget::Pull { repo, number, url } => {
            let has_url = object.contains_key("url");
            let has_repo = object.contains_key("repo");
            let has_number = object.contains_key("number");
            let url_matches = object
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(|value| value.trim() == url);
            let repo_matches = !has_repo || text_eq("repo", repo);
            let number_matches = !has_number
                || object.get("number").and_then(Value::as_u64) == Some(*number)
                || object
                    .get("number")
                    .and_then(Value::as_str)
                    .and_then(|value| value.trim().parse::<u64>().ok())
                    == Some(*number);
            if has_url && !url_matches {
                return false;
            }
            if !repo_matches || !number_matches {
                return false;
            }
            url_matches || (has_repo && has_number)
        }
        RootAnswerTarget::Proposal { proposal } => text_eq("proposal", proposal.as_str()),
    }
}

/// Per-turn staging context. Bound to the root bot, thread, accepted person
/// entry and generation; a candidate is accepted for possible settlement, not
/// persisted here.
pub struct RootAnswerStaging {
    active: Mutex<HashMap<Id, ActiveTurn>>,
    counter: AtomicU64,
}

struct ActiveTurn {
    bot: Id,
    thread: Id,
    generation: String,
    context: SubmissionContext,
    candidate: Option<ValidatedSubmission>,
    rejected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedRootAnswer {
    pub summary: String,
    pub answer: RootAnswer,
    pub dropped: RootAnswerDropped,
}

impl RootAnswerStaging {
    pub fn new() -> RootAnswerStaging {
        RootAnswerStaging {
            active: Mutex::new(HashMap::new()),
            counter: AtomicU64::new(0),
        }
    }

    /// Opens staging for one root person turn before its prompt is sent. A
    /// second active turn on the same thread is refused, so a concurrent turn
    /// cannot steal or mix another turn's candidate.
    pub fn begin(
        &self,
        bot: Id,
        thread: Id,
        person_entry_id: Id,
        context: SubmissionContext,
    ) -> Option<String> {
        let mut active = self.active.lock().expect("staging lock poisoned");
        if active.contains_key(&thread) {
            return None;
        }
        let generation = format!("ra-{}", self.counter.fetch_add(1, Ordering::Relaxed) + 1);
        active.insert(
            thread.clone(),
            ActiveTurn {
                bot,
                thread,
                generation: generation.clone(),
                context: SubmissionContext {
                    person_entry_id,
                    ..context
                },
                candidate: None,
                rejected: 0,
            },
        );
        Some(generation)
    }

    /// Handles a host tool submission for the named thread and the generation
    /// the callback was bound to. One valid candidate per turn; one corrected
    /// attempt is allowed after a validation error.
    pub fn submit(&self, thread: &str, generation: &str, args: &Value) -> Result<String, String> {
        let thread_id = Id::parse(thread).map_err(|_| "invalid thread id".to_string())?;
        let mut active = self.active.lock().expect("staging lock poisoned");
        let Some(turn) = active.get_mut(&thread_id) else {
            return Err("no active root person turn is accepting a structured answer".to_string());
        };
        if turn.generation != generation {
            return Err("stale root answer callback: this turn is no longer active".to_string());
        }
        if turn.bot.as_str().is_empty() || turn.thread != thread_id {
            return Err("invalid root answer staging context".to_string());
        }
        if turn.candidate.is_some() {
            return Err("a structured root answer was already accepted for this turn".to_string());
        }
        if turn.rejected >= 2 {
            return Err("a structured root answer was already rejected for this turn".to_string());
        }
        match validate_submission(args, &turn.context) {
            Ok(validated) => {
                let status = validated.answer.status().as_str();
                let dropped = validated.dropped;
                let sections = validated.answer.sections().len();
                let actions = validated.answer.actions().len();
                turn.candidate = Some(validated);
                Ok(serde_json::json!({
                    "accepted": true,
                    "status": status,
                    "sections": sections,
                    "actions": actions,
                    "dropped": {
                        "sections": dropped.sections,
                        "items": dropped.items,
                        "actions": dropped.actions,
                        "refs": dropped.refs,
                    },
                })
                .to_string())
            }
            Err(error) => {
                turn.rejected += 1;
                Err(clip_line(&error))
            }
        }
    }

    /// Atomically removes and returns the staged candidate for exactly this
    /// generation. A newer turn on the same thread is left untouched.
    pub fn close(&self, thread: &Id, generation: &str) -> Option<StagedRootAnswer> {
        let mut active = self.active.lock().expect("staging lock poisoned");
        let matches = active
            .get(thread)
            .is_some_and(|turn| turn.generation == generation);
        if !matches {
            return None;
        }
        active.remove(thread).and_then(|turn| {
            turn.candidate.map(|validated| StagedRootAnswer {
                summary: validated.summary,
                answer: validated.answer,
                dropped: validated.dropped,
            })
        })
    }

    /// Drops staging for this generation on any non-settlement exit. A newer
    /// turn's staging is never touched by a late older turn.
    pub fn discard(&self, thread: &Id, generation: &str) {
        let mut active = self.active.lock().expect("staging lock poisoned");
        let matches = active
            .get(thread)
            .is_some_and(|turn| turn.generation == generation);
        if matches {
            active.remove(thread);
        }
    }

    /// Clears every active staging turn, for a restart boundary.
    pub fn clear(&self) {
        self.active.lock().expect("staging lock poisoned").clear();
    }
}

impl Default for RootAnswerStaging {
    fn default() -> Self {
        RootAnswerStaging::new()
    }
}

/// The tool definition text an omp-capable session can parse from a host call;
/// kept beside validation so both name the same fields.
pub const HOST_TOOL_NAME: &str = "monkey.submit_root_answer";

/// Root-turn guidance appended only when a host-tool-capable root person turn
/// has staging enabled. It is instruction, not untrusted snapshot data.
pub const ROOT_ANSWER_GUIDANCE: &str = "\
# Optional structured answer (when enabled for this turn)
If a short structured summary helps this answer, call monkey.submit_root_answer once before you finish, then finish normally with a brief plain-text reply; do not repeat the structured summary as a long paragraph. Omit the tool call for ordinary conversation.
The tool takes a plain summary (the fallback text readers see) and sections: kind must be summary, status, evidence or next_steps; title at most 80 characters; at most 4 items per section, each with text at most 400 characters and one or more refs copied exactly from the `refs=[...]` tokens shown in this turn's snapshot. At most 4 items per section and 4 sections. You may propose up to 3 navigation-only actions (open_issue, open_thread, read_result, check_pull) each citing a compatible presented ref; never supply arbitrary URLs, markup, HTML, code or commands. The host owns ids, status, time, source labels, targets and coverage, and only accepts facts cited to presented sources. Never claim a pull request is open, passing, ready or merged: recorded pull status is unknown. If the tool returns an error you may correct the call once, or omit it and answer normally. Do not call it more than once.";


#[cfg(test)]
mod tests {
    use super::*;
    use monkey_domain::{RootAnswerActionKind, RootAnswerSourceKind};
    use serde_json::json;

    const PULL_URL: &str = "https://github.com/acme/demo/pull/42";
    const PULL_REF: &str = "pull:https://github.com/acme/demo/pull/42";

    fn id(raw: &str) -> Id {
        Id::parse(raw).unwrap()
    }

    fn at() -> Timestamp {
        Timestamp::from_millis(1_700_000_000_000)
    }

    fn source(
        reference: &str,
        kind: RootAnswerSourceKind,
        target: RootAnswerTarget,
        label: &str,
        fields: Vec<(&str, &str)>,
    ) -> RootAnswerSource {
        RootAnswerSource::new(reference, kind, label, at(), target)
            .unwrap()
            .with_fields(
                fields
                    .into_iter()
                    .map(|(key, value)| (key.to_string(), value.to_string()))
                    .collect(),
            )
    }

    fn issue(ref_: &str, project: &str, issue: &str) -> RootAnswerSource {
        source(
            ref_,
            RootAnswerSourceKind::Issue,
            RootAnswerTarget::Issue {
                project: id(project),
                issue: id(issue),
            },
            RootAnswerSourceKind::Issue.default_label(),
            vec![("status", "in_review"), ("id", issue)],
        )
    }

    fn base_registry() -> RootAnswerRegistry {
        let mut registry = RootAnswerRegistry::new();
        registry.insert(
            source(
                "bot:root",
                RootAnswerSourceKind::Bot,
                RootAnswerTarget::Bot { bot: id("root") },
                RootAnswerSourceKind::Bot.default_label(),
                vec![("name", "Monkey")],
            ),
            false,
        );
        registry.insert(
            source(
                "project:p1",
                RootAnswerSourceKind::Project,
                RootAnswerTarget::Project { project: id("p1") },
                RootAnswerSourceKind::Project.default_label(),
                vec![("name", "demo")],
            ),
            false,
        );
        registry.insert(issue("issue:p1:i1", "p1", "i1"), false);
        registry.insert(issue("issue:p1:i2", "p1", "i2"), false);
        registry.insert(
            source(
                "thread:p1:t1",
                RootAnswerSourceKind::Thread,
                RootAnswerTarget::Thread {
                    bot: id("p1"),
                    thread: id("t1"),
                },
                RootAnswerSourceKind::Thread.default_label(),
                vec![("thread", "t1")],
            ),
            false,
        );
        registry.insert(
            source(
                "ask:p1:t1:a1",
                RootAnswerSourceKind::Ask,
                RootAnswerTarget::Ask {
                    bot: id("p1"),
                    thread: id("t1"),
                    ask: id("a1"),
                },
                RootAnswerSourceKind::Ask.default_label(),
                vec![("resolution", "open")],
            ),
            false,
        );
        registry.insert(
            source(
                "dispatch:b1:d1",
                RootAnswerSourceKind::Dispatch,
                RootAnswerTarget::Dispatch {
                    bot: id("b1"),
                    dispatch: id("d1"),
                },
                RootAnswerSourceKind::Dispatch.default_label(),
                vec![("result", "none")],
            ),
            false,
        );
        registry.insert(
            source(
                "dispatch:b1:d2",
                RootAnswerSourceKind::Dispatch,
                RootAnswerTarget::Dispatch {
                    bot: id("b1"),
                    dispatch: id("d2"),
                },
                RootAnswerSourceKind::Dispatch.default_label(),
                vec![("result", "available")],
            ),
            true,
        );
        registry.insert(
            source(
                PULL_REF,
                RootAnswerSourceKind::Pull,
                RootAnswerTarget::Pull {
                    repo: "acme/demo".to_string(),
                    number: 42,
                    url: PULL_URL.to_string(),
                },
                RootAnswerSourceKind::Pull.default_label(),
                vec![
                    ("status", "unknown"),
                    ("fetched", "false"),
                    ("valid_github_url", "true"),
                ],
            ),
            false,
        );
        registry.insert(
            source(
                "proposal:prop1",
                RootAnswerSourceKind::Proposal,
                RootAnswerTarget::Proposal {
                    proposal: id("prop1"),
                },
                RootAnswerSourceKind::Proposal.default_label(),
                vec![("state", "open")],
            ),
            false,
        );
        registry
    }

    fn context() -> SubmissionContext {
        SubmissionContext {
            person_entry_id: id("person-1"),
            registry: base_registry(),
            observed_at: at(),
            coverage: RootBriefingCoverage::default(),
        }
    }

    fn valid_args() -> Value {
        json!({
            "summary": "Two issues need attention.",
            "sections": [{
                "kind": "status",
                "title": "Needs attention",
                "items": [
                    {"text": "A recorded issue is in review.", "refs": ["issue:p1:i1"]},
                    {"text": "A dispatch has a recorded result.", "refs": ["dispatch:b1:d2", "issue:p1:i1"]}
                ]
            }, {
                "kind": "evidence",
                "title": "Recorded pull",
                "items": [
                    {"text": "The pull reference was recorded without fetching.", "refs": [PULL_REF]}
                ]
            }],
            "actions": [
                {"kind": "open_issue", "refs": ["issue:p1:i1"], "target": {"kind": "issue", "project": "p1", "issue": "i1"}},
                {"kind": "read_result", "refs": ["dispatch:b1:d2"]},
                {"kind": "check_pull", "refs": [PULL_REF], "label": "Check pull"}
            ]
        })
    }

    fn section_with(items: Value) -> Value {
        json!({
            "summary": "Summary.",
            "sections": [{"kind": "status", "title": "Now", "items": items}]
        })
    }

    #[test]
    fn valid_submission_uses_host_metadata_and_only_cited_sources_in_order() {
        let ctx = context();
        let validated = validate_submission(&valid_args(), &ctx).unwrap();
        assert_eq!(validated.summary, "Two issues need attention.");
        assert_eq!(validated.dropped, RootAnswerDropped::default());
        let answer = &validated.answer;
        assert_eq!(answer.version(), 1);
        assert_eq!(answer.person_entry_id(), &id("person-1"));
        assert_eq!(answer.status(), RootAnswerStatus::Complete);
        assert_eq!(answer.observed_at(), at());
        assert!(answer.coverage().is_empty());
        assert_eq!(answer.sections().len(), 2);
        assert_eq!(answer.sections()[0].kind(), RootAnswerSectionKind::Status);
        assert_eq!(answer.sections()[0].title(), "Needs attention");
        assert_eq!(
            answer.sections()[0].items()[1].refs(),
            ["dispatch:b1:d2", "issue:p1:i1"]
        );
        let refs: Vec<&str> = answer.sources().iter().map(|source| source.reference()).collect();
        assert_eq!(refs, ["issue:p1:i1", "dispatch:b1:d2", PULL_REF]);
        for source in answer.sources() {
            assert_eq!(source.observed_at(), at());
            assert_eq!(source.label(), source.kind().default_label());
        }
        assert_eq!(
            answer.source("issue:p1:i1").unwrap().target(),
            &RootAnswerTarget::Issue {
                project: id("p1"),
                issue: id("i1")
            }
        );
        assert_eq!(answer.actions().len(), 3);
        assert_eq!(answer.actions()[0].kind(), RootAnswerActionKind::OpenIssue);
        assert_eq!(answer.actions()[0].label(), "Open issue");
        assert_eq!(
            answer.actions()[0].target(),
            &RootAnswerTarget::Issue {
                project: id("p1"),
                issue: id("i1")
            }
        );
        assert_eq!(
            answer.actions()[2].target(),
            &RootAnswerTarget::Pull {
                repo: "acme/demo".to_string(),
                number: 42,
                url: PULL_URL.to_string()
            }
        );
        assert_eq!(answer.actions()[2].label(), "Check pull");
    }

    #[test]
    fn source_membership_validates_refs_without_claiming_semantic_entailment() {
        let ctx = context();
        let args = section_with(json!([
            {"text": "The recorded issue is in review.", "refs": ["issue:p1:i1"]}
        ]));
        let validated = validate_submission(&args, &ctx).unwrap();
        assert_eq!(validated.answer.status(), RootAnswerStatus::Complete);
        assert_eq!(
            validated.answer.sections()[0].items()[0].text(),
            "The recorded issue is in review."
        );
    }

    #[test]
    fn unknown_kinds_bad_text_and_missing_refs_drop_only_invalid_parts_and_mark_partial() {
        let ctx = context();
        let args = json!({
            "summary": "Partial answer.",
            "sections": [
                {"kind": "unknown_kind", "title": "Bad", "items": [
                    {"text": "Would be valid if kind were known.", "refs": ["issue:p1:i1"]}
                ]},
                {"kind": "status", "title": "<b>bad markup</b>", "items": [
                    {"text": "Dropped section title.", "refs": ["issue:p1:i1"]}
                ]},
                {"kind": "status", "title": "Now", "items": [
                    {"text": "   ", "refs": ["issue:p1:i1"]},
                    {"text": "No refs at all.", "refs": []},
                    {"text": "Missing source.", "refs": ["issue:p1:missing"]},
                    {"text": "Recorded issue is in review.", "refs": ["issue:p1:i1"]}
                ]}
            ],
            "actions": [
                {"kind": "delete_everything", "refs": ["issue:p1:i1"]}
            ]
        });
        let validated = validate_submission(&args, &ctx).unwrap();
        assert_eq!(
            validated.dropped,
            RootAnswerDropped {
                sections: 2,
                items: 3,
                actions: 1,
                refs: 1
            }
        );
        assert_eq!(validated.answer.status(), RootAnswerStatus::Partial);
        assert_eq!(validated.answer.sections().len(), 1);
        assert_eq!(validated.answer.sections()[0].items().len(), 1);
        assert!(validated.answer.actions().is_empty());
        assert_eq!(validated.answer.sources().len(), 1);
        assert!(
            validated
                .answer
                .coverage()
                .iter()
                .any(|line| line.contains("Validation omitted")),
            "{:?}",
            validated.answer.coverage()
        );
    }

    #[test]
    fn plain_text_rejects_markup_urls_html_controls_and_code() {
        let ctx = context();
        for bad in [
            "<b>bold</b>",
            "see https://example.test/state",
            "`code`",
            "line\nbreak",
            "![image](x)",
            "{{template}}",
        ] {
            let args = section_with(json!([
                {"text": bad, "refs": ["issue:p1:i1"]},
                {"text": "This item stays.", "refs": ["issue:p1:i1"]}
            ]));
            let validated = validate_submission(&args, &ctx).unwrap();
            assert_eq!(validated.dropped.items, 1, "bad text {bad:?}");
            assert_eq!(
                validated.answer.sections()[0].items().len(),
                1,
                "only the plain item stays for {bad:?}"
            );
            let bad_summary = json!({
                "summary": bad,
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "Valid.", "refs": ["issue:p1:i1"]}
                ]}]
            });
            assert!(validate_submission(&bad_summary, &ctx).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_item_needs_at_least_one_resolvable_ref_and_actions_resolve_typed_targets() {
        let ctx = context();
        let args = json!({
            "summary": "Actions.",
            "sections": [{"kind": "status", "title": "Now", "items": [
                {"text": "Recorded issue is in review.", "refs": ["issue:p1:i1"]}
            ]}],
            "actions": [
                {"kind": "open_thread", "refs": ["thread:p1:t1"]},
                {"kind": "read_result", "refs": ["dispatch:b1:d1"]},
                {"kind": "check_pull", "refs": [PULL_REF], "target": {
                    "kind": "pull", "repo": "acme/other", "number": 42, "url": PULL_URL
                }}
            ]
        });
        let validated = validate_submission(&args, &ctx).unwrap();
        assert_eq!(validated.dropped.actions, 2);
        assert_eq!(validated.answer.actions().len(), 1);
        assert_eq!(
            validated.answer.actions()[0].target(),
            &RootAnswerTarget::Thread {
                bot: id("p1"),
                thread: id("t1")
            }
        );
        assert_eq!(
            validated.answer.actions()[0].label(),
            "Open conversation"
        );
        assert_eq!(validated.answer.status(), RootAnswerStatus::Partial);

        let mismatches = [
            json!({"kind": "open_issue", "refs": ["bot:root"]}),
            json!({"kind": "open_issue", "refs": ["issue:p1:i1"], "target": {"kind": "issue", "project": "p1", "issue": "i2"}}),
            json!({"kind": "open_issue", "refs": ["issue:p1:i1"], "target": {"kind": "thread", "bot": "p1", "thread": "t1"}}),
            json!({"kind": "check_pull", "refs": [PULL_REF], "target": {"url": "https://evil.test/pull/42"}}),
            json!({"kind": "check_pull", "refs": [PULL_REF], "target": {"kind": "pull", "repo": "acme/demo", "number": 41, "url": PULL_URL}}),
            json!({"kind": "read_result", "refs": ["dispatch:b1:d2"], "target": {"kind": "dispatch", "bot": "b1", "dispatch": "d2", "extra": true}}),
            json!({"kind": "open_issue", "refs": ["issue:p1:missing"]}),
        ];
        for action in mismatches {
            let args = json!({
                "summary": "One action.",
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "Recorded issue is in review.", "refs": ["issue:p1:i1"]}
                ]}],
                "actions": [action.clone()]
            });
            let validated = validate_submission(&args, &ctx).unwrap();
            assert!(validated.answer.actions().is_empty(), "accepted {action}");
            assert_eq!(validated.dropped.actions, 1, "for {action}");
        }

        let mut invalid_pull = base_registry();
        invalid_pull.insert(
            source(
                "pull:https://github.com/acme/demo/pull/9",
                RootAnswerSourceKind::Pull,
                RootAnswerTarget::Pull {
                    repo: "acme/demo".to_string(),
                    number: 9,
                    url: "https://github.com/acme/demo/pull/9".to_string(),
                },
                "Recorded pull request",
                vec![("valid_github_url", "false"), ("status", "unknown")],
            ),
            false,
        );
        let mut ctx = context();
        ctx.registry = invalid_pull;
        let args = json!({
            "summary": "One action.",
            "sections": [{"kind": "status", "title": "Now", "items": [
                {"text": "Recorded issue is in review.", "refs": ["issue:p1:i1"]}
            ]}],
            "actions": [{"kind": "check_pull", "refs": ["pull:https://github.com/acme/demo/pull/9"]}]
        });
        let validated = validate_submission(&args, &ctx).unwrap();
        assert!(validated.answer.actions().is_empty());
        assert_eq!(validated.dropped.actions, 1);

        let out_of_scope = section_with(json!([
            {"text": "A child-owned ask is not person-actionable here.", "refs": ["ask:child-bot:child-thread:child-ask"]},
            {"text": "A presented issue is valid.", "refs": ["issue:p1:i1"]}
        ]));
        let validated = validate_submission(&out_of_scope, &context()).unwrap();
        assert_eq!(validated.dropped.items, 1);
        assert_eq!(validated.dropped.refs, 1);
        assert_eq!(
            validated.answer.sections()[0].items()[0].text(),
            "A presented issue is valid."
        );
        assert_eq!(validated.answer.sources().len(), 1);
    }

    #[test]
    fn schema_bounds_and_structurally_malformed_objects_are_rejected_whole() {
        let ctx = context();
        assert!(validate_submission(&json!([]), &ctx).is_err());
        assert!(validate_submission(&json!({"sections": []}), &ctx).is_err());
        assert!(validate_submission(
            &json!({
                "summary": "ok",
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "Valid.", "refs": ["issue:p1:i1"]}
                ]}],
                "extra": true
            }),
            &ctx
        )
        .is_err());
        assert!(validate_submission(
            &json!({
                "summary": "ok",
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "Valid.", "refs": ["issue:p1:i1"], "extra": true}
                ]}]
            }),
            &ctx
        )
        .is_err());
        assert!(validate_submission(
            &json!({
                "summary": "ok",
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "Valid.", "refs": ["issue:p1:i1"]}
                ]}],
                "actions": [{"kind": "open_issue", "refs": ["issue:p1:i1"], "target": "p1/i1"}]
            }),
            &ctx
        )
        .is_err());
        let many_sections: Vec<Value> = (0..=ROOT_ANSWER_SECTION_LIMIT)
            .map(|_| {
                json!({"kind": "status", "title": "Now", "items": [
                    {"text": "Valid.", "refs": ["issue:p1:i1"]}
                ]})
            })
            .collect();
        assert!(validate_submission(
            &json!({"summary": "ok", "sections": many_sections}),
            &ctx
        )
        .is_err());
        let many_items: Vec<Value> = (0..=ROOT_ANSWER_ITEM_LIMIT)
            .map(|_| json!({"text": "Valid.", "refs": ["issue:p1:i1"]}))
            .collect();
        assert!(validate_submission(
            &json!({
                "summary": "ok",
                "sections": [{"kind": "status", "title": "Now", "items": many_items}]
            }),
            &ctx
        )
        .is_err());
        let many_actions: Vec<Value> = (0..=ROOT_ANSWER_ACTION_LIMIT)
            .map(|_| json!({"kind": "open_issue", "refs": ["issue:p1:i1"]}))
            .collect();
        assert!(validate_submission(
            &json!({
                "summary": "ok",
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "Valid.", "refs": ["issue:p1:i1"]}
                ]}],
                "actions": many_actions
            }),
            &ctx
        )
        .is_err());
        let oversize = json!({
            "summary": "ok",
            "sections": [{"kind": "status", "title": "Now", "items": [
                {"text": "Valid.", "refs": ["issue:p1:i1"]}
            ]}],
            "junk": "x".repeat(ROOT_ANSWER_CANDIDATE_MAX_BYTES)
        });
        let error = validate_submission(&oversize, &ctx).unwrap_err();
        assert!(error.contains("bytes"), "{error}");
        let long_summary = json!({
            "summary": "x".repeat(ROOT_ANSWER_SUMMARY_LIMIT + 1),
            "sections": [{"kind": "status", "title": "Now", "items": [
                {"text": "Valid.", "refs": ["issue:p1:i1"]}
            ]}]
        });
        assert!(validate_submission(&long_summary, &ctx).is_err());
    }

    #[test]
    fn one_item_is_dropped_when_its_refs_exceed_bounds_and_all_dropped_items_store_nothing() {
        let ctx = context();
        let too_many_refs = json!(["issue:p1:i1", "issue:p1:i2", "project:p1", "bot:root", "thread:p1:t1"]);
        let args = section_with(json!([
            {"text": "Too many refs.", "refs": too_many_refs},
            {"text": "This item stays.", "refs": ["issue:p1:i1"]}
        ]));
        let validated = validate_submission(&args, &ctx).unwrap();
        assert_eq!(validated.dropped.items, 1);
        assert_eq!(validated.dropped.refs, 5);
        assert_eq!(validated.answer.status(), RootAnswerStatus::Partial);

        let none = section_with(json!([
            {"text": "Missing ref.", "refs": ["issue:p1:missing"]}
        ]));
        let error = validate_submission(&none, &ctx).unwrap_err();
        assert!(error.contains("no valid section"), "{error}");
    }

    #[test]
    fn sources_are_capped_at_eight_in_model_ref_order_and_excess_refs_drop() {
        let mut registry = RootAnswerRegistry::new();
        for number in 1..=9 {
            let raw = format!("i{number}");
            let reference = format!("issue:p1:{raw}");
            registry.insert(issue(&reference, "p1", &raw), false);
        }
        let ctx = SubmissionContext {
            person_entry_id: id("person-1"),
            registry,
            observed_at: at(),
            coverage: RootBriefingCoverage::default(),
        };
        let item = |n: usize| json!({"text": format!("Fact {n}."), "refs": [format!("issue:p1:i{n}")]});
        let args = json!({
            "summary": "Eight facts.",
            "sections": [
                {"kind": "evidence", "title": "One", "items": [item(1), item(2), item(3), item(4)]},
                {"kind": "evidence", "title": "Two", "items": [item(5), item(6), item(7), item(8)]},
                {"kind": "evidence", "title": "Three", "items": [item(9)]}
            ]
        });
        let validated = validate_submission(&args, &ctx).unwrap();
        assert_eq!(validated.answer.sources().len(), 8);
        assert_eq!(validated.dropped.refs, 1);
        assert_eq!(validated.dropped.items, 1);
        assert_eq!(validated.dropped.sections, 1);
        assert_eq!(validated.answer.status(), RootAnswerStatus::Partial);
        let refs: Vec<&str> = validated.answer.sources().iter().map(|source| source.reference()).collect();
        assert_eq!(refs, (1..=8).map(|n| format!("issue:p1:i{n}")).collect::<Vec<_>>());
    }

    #[test]
    fn coverage_is_host_owned_bounded_and_makes_the_status_partial() {
        let mut ctx = context();
        let args = json!({
            "summary": "No actions proposed.",
            "sections": [{"kind": "status", "title": "Now", "items": [
                {"text": "An issue is in review.", "refs": ["issue:p1:i1"]}
            ]}]
        });
        let complete = validate_submission(&args, &ctx).unwrap();
        assert_eq!(complete.answer.status(), RootAnswerStatus::Complete);

        for coverage in [
            RootBriefingCoverage { omissions: vec!["Projects were omitted.".into()], ..RootBriefingCoverage::default() },
            RootBriefingCoverage { truncated: true, ..RootBriefingCoverage::default() },
            RootBriefingCoverage { clipped_fields: true, ..RootBriefingCoverage::default() },
            RootBriefingCoverage { details_omitted: true, ..RootBriefingCoverage::default() },
        ] {
            ctx.coverage = coverage;
            let validated = validate_submission(&args, &ctx).unwrap();
            assert_eq!(validated.answer.status(), RootAnswerStatus::Partial);
            assert!(!validated.answer.coverage().is_empty());
        }

        ctx.coverage = RootBriefingCoverage {
            omissions: (0..20)
                .map(|n| format!("Omission {n} {}.", "x".repeat(300)))
                .collect(),
            ..RootBriefingCoverage::default()
        };
        let validated = validate_submission(&args, &ctx).unwrap();
        assert_eq!(validated.answer.coverage().len(), ROOT_ANSWER_COVERAGE_LIMIT);
        assert_eq!(
            validated.answer.coverage().last().unwrap(),
            "Additional snapshot omissions were omitted from this list."
        );
        assert!(validated.answer.coverage().iter().all(|line| line.chars().count() <= ROOT_ANSWER_COVERAGE_ITEM_LIMIT));

        ctx.coverage = RootBriefingCoverage {
            unavailable: true,
            ..RootBriefingCoverage::default()
        };
        let error = validate_submission(&args, &ctx).unwrap_err();
        assert!(error.contains("unavailable"), "{error}");
    }

    #[test]
    fn staging_binds_one_candidate_per_generation_and_refuses_races_and_retries() {
        let staging = RootAnswerStaging::new();
        let thread = id("thread-1");
        let bot = id("root");
        let generation = staging
            .begin(bot.clone(), thread.clone(), id("person-1"), context())
            .expect("first turn stages");
        assert!(
            staging
                .begin(bot.clone(), thread.clone(), id("person-2"), context())
                .is_none(),
            "a concurrent turn on the same thread cannot steal staging"
        );
        let other_thread = id("thread-2");
        let other_generation = staging
            .begin(bot.clone(), other_thread.clone(), id("person-3"), context())
            .unwrap();

        let invalid = json!({"summary": "Bad.", "sections": []});
        let error = staging.submit("thread-1", &generation, &invalid).unwrap_err();
        assert!(error.contains("at least one section"), "{error}");
        let accepted = staging
            .submit("thread-1", &generation, &valid_args())
            .expect("one correction after a validation error is allowed");
        let accepted: Value = serde_json::from_str(&accepted).unwrap();
        assert_eq!(accepted["accepted"], true);
        assert_eq!(accepted["sections"], 2);
        assert_eq!(accepted["actions"], 3);
        let duplicate = staging
            .submit("thread-1", &generation, &valid_args())
            .unwrap_err();
        assert!(duplicate.contains("already accepted"), "{duplicate}");
        assert!(
            staging.submit("thread-1", "stale-generation", &valid_args()).is_err(),
            "a stale generation cannot submit"
        );

        assert!(staging.close(&thread, "stale-generation").is_none());
        let staged = staging.close(&thread, &generation).unwrap();
        assert_eq!(staged.summary, "Two issues need attention.");
        assert!(staging.close(&thread, &generation).is_none());
        assert!(staging.submit("thread-1", &generation, &valid_args()).is_err());

        let other = staging
            .submit("thread-2", &other_generation, &valid_args())
            .unwrap();
        assert!(other.contains("\"accepted\":true"), "{other}");
        staging.discard(&thread, &generation);
        assert!(staging.close(&other_thread, &other_generation).is_some());

        let thread3 = id("thread-3");
        let gen3 = staging
            .begin(bot.clone(), thread3.clone(), id("person-4"), context())
            .unwrap();
        let first = staging.submit("thread-3", &gen3, &invalid).unwrap_err();
        assert!(first.contains("section"), "{first}");
        let second = staging.submit("thread-3", &gen3, &invalid).unwrap_err();
        assert!(second.contains("section"), "{second}");
        let third = staging.submit("thread-3", &gen3, &valid_args()).unwrap_err();
        assert!(third.contains("already rejected"), "{third}");
        staging.discard(&thread3, &gen3);
        assert!(staging.close(&thread3, &gen3).is_none());
        staging.clear();
        assert!(staging.begin(bot, other_thread, id("person-5"), context()).is_some());
    }

    #[test]
    fn staging_rejects_missing_stale_and_cross_turn_callbacks() {
        let staging = RootAnswerStaging::new();
        let thread = id("thread-1");
        let bot = id("root");
        assert!(staging.submit("thread-1", "gen-0", &valid_args()).is_err());
        assert!(staging.submit("not an id", "gen-0", &valid_args()).is_err());
        let first = staging
            .begin(bot.clone(), thread.clone(), id("person-1"), context())
            .unwrap();
        let first_submit = staging.submit("thread-1", &first, &valid_args()).unwrap();
        assert!(first_submit.contains("\"accepted\":true"), "{first_submit}");
        assert!(staging.close(&thread, &first).is_some());

        let second = staging
            .begin(bot, thread.clone(), id("person-2"), context())
            .unwrap();
        let late = staging.submit("thread-1", &first, &valid_args()).unwrap_err();
        assert!(late.contains("stale"), "{late}");
        staging.discard(&thread, &first);
        let accepted = staging.submit("thread-1", &second, &valid_args()).unwrap();
        assert!(!accepted.is_empty());
        assert!(accepted.contains("\"accepted\":true"), "{accepted}");
        assert!(staging.close(&thread, &second).is_some());
    }

}
