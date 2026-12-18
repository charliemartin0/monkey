//! The dispatch diff pane: the daemon's branch read beside the conversation.
//!
//! `GET /dispatches/:id/files` carries the changed paths and their status words;
//! `GET /dispatches/:id/diff` carries the unified patch and the wire's `truncated` flag. This
//! module parses both typed shapes and hosts the existing `diff` viewer in a right-hand pane
//! matching the issues sidebar, so the conversation stays visible while a dispatch's result is
//! read. It never lands, merges or opens anything: it reads once when opened, and again only
//! when the dispatch record changes.

use std::sync::Mutex;

use rune::{El, col, row, text};

use crate::diff::{DiffDoc, DiffState};
use crate::state::State;
use crate::theme;

/// One changed path's status, as the daemon's `files` route words it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Other(String),
}

impl ChangeStatus {
    pub fn parse(word: &str) -> Self {
        match word.trim().to_ascii_lowercase().as_str() {
            "added" | "a" => Self::Added,
            "modified" | "m" => Self::Modified,
            "deleted" | "d" => Self::Deleted,
            "renamed" | "r" => Self::Renamed,
            "copied" | "c" => Self::Copied,
            "type-changed" | "type changed" | "t" => Self::TypeChanged,
            other => Self::Other(other.to_string()),
        }
    }

    /// The single-letter glyph a row draws.
    pub fn glyph(&self) -> String {
        match self {
            Self::Added => "A".into(),
            Self::Modified => "M".into(),
            Self::Deleted => "D".into(),
            Self::Renamed => "R".into(),
            Self::Copied => "C".into(),
            Self::TypeChanged => "T".into(),
            Self::Other(word) => word
                .chars()
                .next()
                .map(|ch| ch.to_ascii_uppercase().to_string())
                .unwrap_or_else(|| "?".into()),
        }
    }

    /// The word the daemon used, for labels.
    pub fn word(&self) -> String {
        match self {
            Self::Added => "added".into(),
            Self::Modified => "modified".into(),
            Self::Deleted => "deleted".into(),
            Self::Renamed => "renamed".into(),
            Self::Copied => "copied".into(),
            Self::TypeChanged => "type-changed".into(),
            Self::Other(word) => word.clone(),
        }
    }
}

/// One path a dispatch's branch changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub status: ChangeStatus,
    pub path: String,
    pub from: Option<String>,
}

/// `GET /dispatches/:id/files`: the branch, its base and every changed path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DispatchFiles {
    pub dispatch: String,
    pub branch: String,
    pub base: String,
    pub changes: Vec<ChangedFile>,
}

/// `GET /dispatches/:id/diff`: the unified patch and whether the wire cut it at its byte limit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DispatchDiff {
    pub dispatch: String,
    pub branch: String,
    pub base: String,
    pub text: String,
    pub truncated: bool,
}

fn text_field(value: &serde_json::Value, field: &str, reply: &str) -> Result<String, String> {
    match value.get(field) {
        Some(serde_json::Value::String(text)) => Ok(text.clone()),
        Some(serde_json::Value::Null) | None => Ok(String::new()),
        Some(_) => Err(format!(
            "monkeyd's {reply} reply carries {field} as something other than text"
        )),
    }
}

/// Reads the changed-files reply into typed fields. List corruption is an error, never an
/// invented empty list: the pane shows the message instead of claiming nothing changed.
pub fn parse_files(value: &serde_json::Value) -> Result<DispatchFiles, String> {
    let object = value.as_object().ok_or_else(|| {
        "monkeyd's changed-files reply was not an object".to_string()
    })?;
    let changes = object
        .get("changes")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "monkeyd's changed-files reply carries no changes list".to_string())?;
    let mut typed = Vec::with_capacity(changes.len());
    for (index, entry) in changes.iter().enumerate() {
        let status = entry
            .get("status")
            .and_then(serde_json::Value::as_str)
            .filter(|status| !status.trim().is_empty())
            .ok_or_else(|| {
                format!("changed path {index} in the daemon's reply has no status")
            })?;
        let path = entry
            .get("path")
            .and_then(serde_json::Value::as_str)
            .filter(|path| !path.is_empty())
            .ok_or_else(|| {
                format!("changed path {index} in the daemon's reply has no path")
            })?;
        let from = entry
            .get("from")
            .and_then(serde_json::Value::as_str)
            .filter(|from| !from.is_empty())
            .map(str::to_string);
        typed.push(ChangedFile {
            status: ChangeStatus::parse(status),
            path: path.to_string(),
            from,
        });
    }
    Ok(DispatchFiles {
        dispatch: text_field(value, "dispatch", "changed-files")?,
        branch: text_field(value, "branch", "changed-files")?,
        base: text_field(value, "base", "changed-files")?,
        changes: typed,
    })
}

/// Reads the diff reply into typed fields. A missing diff body is an error, never an empty
/// diff: only the daemon may say there was nothing to show.
pub fn parse_diff(value: &serde_json::Value) -> Result<DispatchDiff, String> {
    let object = value.as_object().ok_or_else(|| {
        "monkeyd's diff reply was not an object".to_string()
    })?;
    let text = object
        .get("diff")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "monkeyd's diff reply carries no diff text".to_string())?;
    let truncated = match object.get("truncated") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err("monkeyd's diff reply carries truncated as something other than a flag".to_string());
        }
    };
    Ok(DispatchDiff {
        dispatch: text_field(value, "dispatch", "diff")?,
        branch: text_field(value, "branch", "diff")?,
        base: text_field(value, "base", "diff")?,
        text: text.to_string(),
        truncated,
    })
}

/// What the pane last heard about the dispatch's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    Pending,
    Loaded { files: DispatchFiles, diff: DispatchDiff },
    Failed(String),
}

/// Which surface of the dispatch detail pane is showing: the branch's changes or the
/// settled result's evidence. Evidence bytes are fetched only when the evidence surface is
/// opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailTab {
    #[default]
    Changes,
    Evidence,
}

/// One open dispatch diff pane. Only one is open at a time, matching the issues sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub dispatch: String,
    /// The dispatch record fingerprint this pane last asked about.
    pub requested: String,
    /// The detail tab the person is looking at.
    pub tab: DetailTab,
    pub load: Load,
    /// The diff viewer's own state, present once a diff read succeeded (even an empty one).
    pub diff: Option<DiffState>,
    /// The path named in the conversation's changed list, selected once the file list arrives.
    pub selected_path: Option<String>,
    /// Set when the named path is not in the diff the daemon returned.
    pub missing_selection: Option<String>,
}

/// Aligns the parsed patch's per-file status with the daemon's changed-files list, so the
/// viewer's status glyph is the daemon's word where the route knows one the viewer shares.
fn apply_daemon_statuses(doc: &mut DiffDoc, files: &DispatchFiles) {
    use crate::diff::FileStatus;
    for file in &mut doc.files {
        let path = file.path();
        let old = file.old_path.as_deref();
        let Some(change) = files.changes.iter().find(|change| {
            change.path == path
                || old.is_some_and(|old| change.path == old)
                || old.is_some_and(|old| change.from.as_deref() == Some(old))
        }) else {
            continue;
        };
        match change.status {
            ChangeStatus::Added => file.status = FileStatus::Added,
            ChangeStatus::Modified => file.status = FileStatus::Modified,
            ChangeStatus::Deleted => file.status = FileStatus::Deleted,
            ChangeStatus::Renamed => file.status = FileStatus::Renamed,
            ChangeStatus::Copied => file.status = FileStatus::Copied,
            ChangeStatus::TypeChanged | ChangeStatus::Other(_) => {}
        }
    }
}

fn find_file(doc: &DiffDoc, path: &str) -> Option<usize> {
    doc.files.iter().position(|file| {
        file.new_path.as_deref() == Some(path)
            || file.old_path.as_deref() == Some(path)
            || file.path() == path
            || file.display_path() == path
    })
}

fn select_path(state: &mut DiffState, path: Option<&str>) -> Option<String> {
    match path {
        None => {
            state.select_file(None);
            None
        }
        Some(path) => match find_file(&state.doc, path) {
            Some(index) => {
                state.select_file(Some(index));
                None
            }
            None => {
                state.select_file(None);
                Some(path.to_string())
            }
        },
    }
}

impl Pane {
    pub fn pending(dispatch: &str, requested: &str, selected: Option<&str>) -> Self {
        Pane {
            dispatch: dispatch.to_string(),
            requested: requested.to_string(),
            tab: DetailTab::Changes,
            load: Load::Pending,
            diff: None,
            selected_path: selected.map(str::to_string),
            missing_selection: None,
        }
    }

    pub fn loaded(
        dispatch: &str,
        requested: &str,
        files: DispatchFiles,
        diff: DispatchDiff,
        selected: Option<&str>,
    ) -> Self {
        let mut doc = DiffDoc::parse_read(&diff.text, diff.truncated);
        apply_daemon_statuses(&mut doc, &files);
        let mut state = DiffState::new(doc);
        let missing = select_path(&mut state, selected);
        Pane {
            dispatch: dispatch.to_string(),
            requested: requested.to_string(),
            tab: DetailTab::Changes,
            load: Load::Loaded { files, diff },
            diff: Some(state),
            selected_path: selected.map(str::to_string),
            missing_selection: missing,
        }
    }

    pub fn failed(dispatch: &str, requested: &str, error: String, selected: Option<&str>) -> Self {
        Pane {
            dispatch: dispatch.to_string(),
            requested: requested.to_string(),
            tab: DetailTab::Changes,
            load: Load::Failed(error),
            diff: None,
            selected_path: selected.map(str::to_string),
            missing_selection: None,
        }
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self.load, Load::Loaded { .. })
    }

    pub fn no_changes(&self) -> bool {
        matches!(&self.load, Load::Loaded { files, .. } if files.changes.is_empty())
    }

    /// Selects a file in the loaded diff viewer, clearing a missing-selection note.
    pub fn select(&mut self, path: Option<&str>) -> bool {
        let Some(diff) = self.diff.as_mut() else {
            self.selected_path = path.map(str::to_string);
            self.missing_selection = None;
            return true;
        };
        let missing = select_path(diff, path);
        let changed = self.selected_path != path.map(str::to_string)
            || self.missing_selection != missing;
        self.selected_path = path.map(str::to_string);
        self.missing_selection = missing;
        changed
    }
}

/// The fingerprint of the dispatch fields that can change what the branch read returns.
/// Progress text is left out: a running dispatch streams on every poll and must not re-ask.
pub fn record_fingerprint(dispatch: &crate::state::ConversationDispatch) -> String {
    let result = dispatch
        .result
        .as_ref()
        .map(|result| {
            format!(
                "{}|{}|{}|{}|{}|{}",
                result.summary,
                result.changed.join("\u{1f}"),
                result.findings.join("\u{1f}"),
                result.questions.join("\u{1f}"),
                result.report.as_deref().unwrap_or_default(),
                crate::evidence::fingerprint(&result.evidence)
            )
        })
        .unwrap_or_default();
    format!(
        "{}|{}|{}|{}|{}|{}|{}",
        dispatch.state,
        dispatch.applied,
        dispatch.issue.as_deref().unwrap_or_default(),
        dispatch.pull.as_ref().map(|pull| pull.number).unwrap_or(0),
        dispatch.reason.as_deref().unwrap_or_default(),
        dispatch.branch.as_deref().unwrap_or_default(),
        result
    )
}

/// Reads the daemon once off the poll thread; the slow git read never blocks a frame.
pub(crate) fn read_offload(
    backend: std::sync::Arc<dyn crate::state::Backend>,
    inbox: std::sync::Arc<Mutex<std::collections::VecDeque<crate::state::Message>>>,
    wake: std::sync::Arc<Mutex<Option<rune::Waker>>>,
    id: String,
    requested: String,
) {
    std::thread::spawn(move || {
        let files = backend.dispatch_files(&id);
        let diff = backend.dispatch_diff(&id);
        let result = match (files, diff) {
            (Ok(files), Ok(diff)) => Ok((files, diff)),
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
        };
        inbox
            .lock()
            .expect("inbox lock")
            .push_back(crate::state::Message::DispatchDiff {
                id,
                requested,
                result: Box::new(result),
            });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

// ---- pane ---------------------------------------------------------------------------------

/// The right-hand pane, beside the conversation, matching the issues sidebar.
pub fn pane(s: &State) -> El {
    let Some(open) = s.dispatch_diff.as_ref() else {
        return col().key("dispatch-diff-pane");
    };
    let id = open.dispatch.clone();
    let has_evidence = !s.dispatch_evidence(&id).is_empty();
    let scope = scope_line(open);
    let scope_help = scope.clone();

    let changes_active = open.tab == DetailTab::Changes;
    let mut strip = row()
        .key("dispatch-diff-tabs")
        .w_full()
        .h(44.0)
        .shrink()
        .px(12.0)
        .gap(6.0)
        .center_y()
        .role("tablist")
        .label("Dispatch details")
        .border_sides([0.0, 0.0, 0.0, 0.5], theme::line())
        .child(
            row()
                .key("dispatch-diff-tab")
                .shrink()
                .px(10.0)
                .py(6.0)
                .radius(theme::RADIUS_CONTROL)
                .role("tab")
                .label(format!("All changes for {id}"))
                .checked(changes_active)
                .fill(if changes_active { theme::raised() } else { theme::clear() })
                .focusable(true)
                .tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .hover_fill(theme::hover())
                .on_press(|s: &mut State| s.select_dispatch_diff_all())
                .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.select_dispatch_diff_all();
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text("Changes")
                        .key("dispatch-diff-tab-label")
                        .font(theme::LABEL)
                        .color(theme::text())
                        .shrink(),
                ),
        );
    if has_evidence {
        let evidence_active = open.tab == DetailTab::Evidence;
        strip = strip.child(
            row()
                .key("dispatch-diff-evidence-tab")
                .shrink()
                .px(10.0)
                .py(6.0)
                .radius(theme::RADIUS_CONTROL)
                .role("tab")
                .label(format!("Evidence for {id}"))
                .checked(evidence_active)
                .fill(if evidence_active { theme::raised() } else { theme::clear() })
                .focusable(true)
                .tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .hover_fill(theme::hover())
                .on_press(|s: &mut State| {
                    s.select_dispatch_evidence_tab();
                })
                .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.select_dispatch_evidence_tab();
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text("Evidence")
                        .key("dispatch-diff-evidence-tab-label")
                        .font(theme::LABEL)
                        .color(theme::text())
                        .shrink(),
                ),
        );
    }
    let strip = strip
        .child(rune::el().grow(1.0).min_w(0.0))
        .child(
            text(scope)
                .key("dispatch-diff-scope")
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink()
                .min_w(0.0)
                .max_w(170.0)
                .truncate()
                .help_when_truncated(scope_help),
        )
        .child(
            row()
                .key("dispatch-diff-close")
                .px(6.0)
                .py(6.0)
                .radius(theme::RADIUS_CONTROL)
                .role("button")
                .label("Close changes")
                .help("Close changes")
                .focusable(true)
                .tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .hover_fill(theme::hover())
                .on_press(move |s: &mut State| s.close_dispatch_diff())
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.close_dispatch_diff();
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text("×")
                        .key("dispatch-diff-close-label")
                        .font(theme::LABEL)
                        .color(theme::muted()),
                ),
        );

    let body = if open.tab == DetailTab::Evidence && has_evidence {
        crate::evidence::view(s, &id)
    } else {
        match &open.load {
            Load::Pending => pending_view(),
            Load::Failed(error) => error_view(error),
            Load::Loaded { files, diff } => loaded_view(s, files, diff),
        }
    };

    col().key("dispatch-diff-pane")
        .w_frac(0.42)
        .min_w(300.0)
        .max_w(758.0)
        .h_full()
        .shrink()
        .min_h(0.0)
        .fill(theme::ground())
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(strip)
        .child(body)
}

fn scope_line(pane: &Pane) -> String {
    match &pane.load {
        Load::Loaded { files, diff } => {
            let branch = if !files.branch.is_empty() { &files.branch } else { &diff.branch };
            if !branch.is_empty() {
                return branch.clone();
            }
        }
        Load::Pending | Load::Failed(_) => {}
    }
    let chars: Vec<char> = pane.dispatch.chars().collect();
    if chars.is_empty() {
        return "changes".to_string();
    }
    if chars.len() <= 16 {
        return pane.dispatch.clone();
    }
    chars[chars.len() - 8..].iter().collect()
}

fn pending_view() -> El {
    col()
        .key("dispatch-diff-pending")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(24.0)
        .pt(28.0)
        .gap(6.0)
        .child(
            text("Reading changes…")
                .key("dispatch-diff-pending-text")
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
}

fn error_view(error: &str) -> El {
    col()
        .key("dispatch-diff-error")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(24.0)
        .pt(28.0)
        .gap(8.0)
        .child(
            text("Changes are not available.")
                .key("dispatch-diff-error-title")
                .font(theme::HEADING)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(
            text(error.to_string())
                .key("dispatch-diff-error-text")
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .key("dispatch-diff-retry")
                .shrink()
                .role("button")
                .label("Try again")
                .help("Try again")
                .focusable(true)
                .tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .hover_fill(theme::hover())
                .on_press(|s: &mut State| s.retry_dispatch_diff())
                .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.retry_dispatch_diff();
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text("Try again")
                        .key("dispatch-diff-retry-label")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                ),
        )
}

fn loaded_view(s: &State, files: &DispatchFiles, diff: &DispatchDiff) -> El {
    let mut body = col()
        .key("dispatch-diff-loaded")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0);
    if let Some(meta) = meta_line(files, diff) {
        body = body.child(meta);
    }
    if files.changes.is_empty() {
        return body.child(
            col()
                .key("dispatch-diff-empty-state")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(24.0)
                .pt(28.0)
                .gap(6.0)
                .child(
                    text("No changes")
                        .key("dispatch-diff-empty-title")
                        .font(theme::HEADING)
                        .color(theme::text()),
                )
                .child(
                    text("This dispatch's branch has no changes from its base.")
                        .key("dispatch-diff-empty-note")
                        .font(theme::BODY)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        );
    }
    if let Some(open) = s.dispatch_diff.as_ref()
        && let Some(missing) = &open.missing_selection
        && open.diff.as_ref().is_some_and(|diff| diff.selected_file().is_none())
    {
        let note = if diff.truncated {
            format!("No diff text for {missing} in the truncated diff.")
        } else {
            format!("No diff text for {missing} in the daemon's response.")
        };
        body = body.child(
            row()
                .key("dispatch-diff-missing")
                .w_full()
                .shrink()
                .px(16.0)
                .py(7.0)
                .fill(theme::panel())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
                .child(
                    text(note)
                        .key("dispatch-diff-missing-text")
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        );
    }
    body.child(crate::diff::view_for(s))
}

fn meta_line(files: &DispatchFiles, diff: &DispatchDiff) -> Option<El> {
    let branch = if !files.branch.is_empty() {
        files.branch.as_str()
    } else {
        diff.branch.as_str()
    };
    let base = if !files.base.is_empty() {
        files.base.as_str()
    } else {
        diff.base.as_str()
    };
    let short_base: String = base.chars().take(7).collect();
    let line = match (branch.is_empty(), short_base.is_empty()) {
        (false, false) => format!("{branch} · base {short_base}"),
        (false, true) => branch.to_string(),
        (true, false) => format!("base {short_base}"),
        (true, true) => return None,
    };
    Some(
        row()
            .key("dispatch-diff-meta")
            .w_full()
            .shrink()
            .px(16.0)
            .py(8.0)
            .fill(theme::panel())
            .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
            .child(
                text(line)
                    .key("dispatch-diff-meta-text")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            ),
    )
}
