//! The dispatch result → diff surface: typed reads of both daemon routes, the changed list
//! opening the existing diff viewer in a right-hand pane, file selection, mode/whitespace
//! controls, truncated honesty, no-change and daemon-error states, and the landing actions
//! staying put beside the open pane.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::dispatch_diff::{
    ChangeStatus, DispatchDiff, DispatchFiles, Load, parse_diff, parse_files,
};
use monkey::state::{
    Backend, CaptainView, ConversationDispatch, ConversationResult, Link, LiveReply, LiveView,
    Page, Snapshot, State, ThreadView, ToolOutput, TurnState,
};
use monkey::{demo, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn scene(setup: fn(&mut State), size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..60 {
        if !runtime.frame(1.0 / 60.0) && runtime.wake_deadline().is_none() {
            break;
        }
    }
}

fn element(runtime: &Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn drawn(runtime: &Runtime<State>, key: &str) -> bool {
    element(runtime, key).is_some()
}

fn shown(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .and_then(|element| element.text)
        .unwrap_or_else(|| panic!("{key} is not drawn as text"))
}

fn all_text(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn press_enter(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|_, tx| tx.focus(key.to_string(), true));
    settle(runtime);
    assert!(
        element(runtime, key).is_some_and(|element| element.focused),
        "{key} takes focus"
    );
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(runtime);
}

fn labels(runtime: &Runtime<State>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.label)
        .collect()
}

fn unique_keys(runtime: &Runtime<State>) -> bool {
    let keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .collect();
    let before = keys.len();
    let unique: HashSet<_> = keys.iter().collect();
    unique.len() == before
}

fn record_loaded(runtime: &mut Runtime<State>, selected: Option<&str>) {
    let requested = runtime
        .state
        .dispatch_diff
        .as_ref()
        .expect("the pane is open")
        .requested
        .clone();
    let files = demo::dispatch_files_fixture();
    let diff = demo::dispatch_diff_fixture(false);
    let path = selected.map(str::to_string);
    runtime.update(|state, _| {
        assert!(
            state.record_dispatch_diff("dispatch-1", &requested, Ok((files, diff))),
            "the answer matches the open request"
        );
        if let Some(path) = path.as_deref() {
            state.open_dispatch_diff("dispatch-1", Some(path));
        }
    });
    runtime.frame(0.0);
    settle(runtime);
}

#[test]
fn typed_parsing_reads_both_replies_and_rejects_corruption() {
    let files = parse_files(&serde_json::json!({
        "dispatch": "d1",
        "branch": "feat/queue-retry",
        "base": "9d293ab4",
        "changes": [
            {"status": "added", "path": "docs/new.md", "from": null},
            {"status": "modified", "path": "src/retry.rs", "from": null},
            {"status": "deleted", "path": "src/old.rs", "from": null},
            {"status": "renamed", "path": "src/worker.rs", "from": "src/queue.rs"},
            {"status": "copied", "path": "src/copy.rs", "from": "src/worker.rs"},
            {"status": "type-changed", "path": "tools/run", "from": null}
        ]
    }))
    .expect("the changed-files shape");
    assert_eq!(files.dispatch, "d1");
    assert_eq!(files.branch, "feat/queue-retry");
    assert_eq!(files.base, "9d293ab4");
    assert_eq!(files.changes.len(), 6);
    assert_eq!(files.changes[0].status, ChangeStatus::Added);
    assert_eq!(files.changes[0].status.glyph(), "A");
    assert_eq!(files.changes[1].status.glyph(), "M");
    assert_eq!(files.changes[2].status, ChangeStatus::Deleted);
    assert_eq!(files.changes[2].status.glyph(), "D");
    assert_eq!(files.changes[3].status, ChangeStatus::Renamed);
    assert_eq!(files.changes[3].from.as_deref(), Some("src/queue.rs"));
    assert_eq!(files.changes[3].status.glyph(), "R");
    assert_eq!(files.changes[4].status, ChangeStatus::Copied);
    assert_eq!(files.changes[4].status.glyph(), "C");
    assert_eq!(files.changes[5].status, ChangeStatus::TypeChanged);
    assert_eq!(files.changes[5].status.glyph(), "T");
    assert_eq!(files.changes[5].status.word(), "type-changed");
    assert_eq!(ChangeStatus::parse("mystery").glyph(), "M");
    assert_eq!(ChangeStatus::parse("mystery").word(), "mystery");

    let empty = parse_files(&serde_json::json!({
        "dispatch": "d1", "branch": "feat/x", "base": "abc", "changes": []
    }))
    .expect("an honest empty change list");
    assert!(empty.changes.is_empty());

    assert!(parse_files(&serde_json::json!({"dispatch":"d1"})).is_err(), "no changes list is not empty");
    assert!(parse_files(&serde_json::json!({"changes":[{"status":"modified"}]})).is_err(), "a path is required");
    assert!(parse_files(&serde_json::json!([])).is_err(), "a non-object is an error");

    let diff = parse_diff(&serde_json::json!({
        "dispatch": "d1",
        "branch": "feat/queue-retry",
        "base": "9d293ab4",
        "diff": "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n",
        "truncated": true
    }))
    .expect("the diff shape");
    assert_eq!(diff.dispatch, "d1");
    assert_eq!(diff.branch, "feat/queue-retry");
    assert_eq!(diff.base, "9d293ab4");
    assert!(diff.truncated);
    assert!(diff.text.contains("diff --git a/a.rs b/a.rs"));

    let whole = parse_diff(&serde_json::json!({"dispatch":"d1","diff":"","truncated":false}))
        .expect("an empty patch with its flag");
    assert!(whole.text.is_empty());
    assert!(!whole.truncated);
    let flag_absent = parse_diff(&serde_json::json!({"dispatch":"d1","diff":""}))
        .expect("a missing flag reads as not truncated");
    assert!(!flag_absent.truncated);
    assert!(parse_diff(&serde_json::json!({"dispatch":"d1"})).is_err(), "a diff body is required");
    assert!(parse_diff(&serde_json::json!({"diff":"","truncated":"yes"})).is_err());
    assert!(parse_diff(&serde_json::json!("nope")).is_err());
}

#[test]
fn opening_from_the_changed_list_shows_pending_then_the_diff_viewer() {
    let mut runtime = scene(demo::dispatch_changes_fixture_scene, (1440.0, 900.0));
    assert!(!drawn(&runtime, "dispatch-diff-pane"));
    let changed = element(&runtime, "part-turn-1-path-0").expect("the first changed path is a control");
    assert_eq!(changed.role, "button");
    assert!(changed.focusable);
    assert!(
        changed.label.unwrap_or_default().contains("crates/monkey/src/diff.rs"),
        "the path names the file it opens"
    );
    assert!(all_text(&runtime).contains("docs/diff-viewer.md"));

    click(&mut runtime, "part-turn-1-path-0");
    let pane = runtime.state.dispatch_diff.as_ref().expect("the pane opens");
    assert_eq!(pane.dispatch, "dispatch-1");
    assert_eq!(pane.load, Load::Pending);
    assert_eq!(pane.selected_path.as_deref(), Some("crates/monkey/src/diff.rs"));
    assert!(drawn(&runtime, "dispatch-diff-pane"));
    assert_eq!(shown(&runtime, "dispatch-diff-pending-text"), "Reading changes…");
    assert!(drawn(&runtime, "thread-column"), "the conversation stays visible");
    let chat = element(&runtime, "thread-column").unwrap().rect;
    let side = element(&runtime, "dispatch-diff-pane").unwrap().rect;
    assert!(chat[2] > 0.0 && side[2] >= 300.0, "{chat:?} {side:?}");
    assert!(chat[0] + chat[2] <= side[0] + 1.0, "{chat:?} {side:?}");
    assert!(labels(&runtime).contains(&"Hide changes".to_string()));

    record_loaded(&mut runtime, None);
    let pane = runtime.state.dispatch_diff.as_ref().unwrap();
    assert!(pane.is_loaded());
    assert_eq!(pane.diff.as_ref().unwrap().selected_file(), Some(0),
        "the clicked path is selected in the reused diff viewer");
    assert!(drawn(&runtime, "diff-viewer"));
    assert_eq!(shown(&runtime, "diff-stat-files"), "3 files changed");
    assert_eq!(shown(&runtime, "diff-stat-adds"), "+11");
    assert_eq!(shown(&runtime, "diff-stat-dels"), "-5");
    assert_eq!(shown(&runtime, "dispatch-diff-meta-text"),
        "feat/queue-retry · base 9d293ab");
    assert!(drawn(&runtime, "df-0-header"));
    assert!(!drawn(&runtime, "df-1-header"), "selecting one changed path shows that file first");
    assert_eq!(shown(&runtime, "diff-file-row-0-status"), "M");
    assert!(unique_keys(&runtime));
}

#[test]
fn view_changes_opens_all_files_and_the_reused_viewer_selects_and_toggles() {
    let mut runtime = scene(demo::dispatch_diff_unified_fixture_scene, (1440.0, 900.0));
    assert_eq!(shown(&runtime, "diff-stat-files"), "3 files changed");
    assert!(drawn(&runtime, "df-0-header"));
    assert!(drawn(&runtime, "df-1-header"));
    assert!(drawn(&runtime, "df-2-header"));
    assert_eq!(shown(&runtime, "diff-file-row-0-status"), "M");
    assert_eq!(shown(&runtime, "diff-file-row-1-status"), "M");
    assert_eq!(shown(&runtime, "diff-file-row-2-status"), "A");

    click(&mut runtime, "diff-file-row-1");
    let pane = runtime.state.dispatch_diff.as_ref().unwrap();
    assert_eq!(pane.diff.as_ref().unwrap().selected_file(), Some(1));
    assert!(drawn(&runtime, "df-1-header"));
    assert!(!drawn(&runtime, "df-0-header"));
    assert!(shown(&runtime, "df-1-h0-u3-text").contains("green-tinted diff surface"));

    click(&mut runtime, "diff-mode-side-by-side");
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().mode(),
        monkey::diff::DiffMode::SideBySide
    );
    assert!(drawn(&runtime, "df-1-h0-sr3"));

    click(&mut runtime, "dispatch-diff-tab");
    let pane = runtime.state.dispatch_diff.as_ref().unwrap();
    assert_eq!(pane.diff.as_ref().unwrap().selected_file(), None, "the tab returns to all changes");
    click(&mut runtime, "diff-whitespace");
    assert!(runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().whitespace_ignored());
    assert_eq!(shown(&runtime, "diff-stat-adds"), "+10");
    assert_eq!(shown(&runtime, "diff-stat-dels"), "-4");
    assert!(drawn(&runtime, "df-0-h0-ws-22"));
    assert_eq!(shown(&runtime, "df-0-h0-ws-22-text"), "Whitespace-only change ignored");

    click(&mut runtime, "part-turn-1-changes-action");
    assert!(runtime.state.dispatch_diff.is_none(), "the chat action closes the pane");
    assert!(!drawn(&runtime, "dispatch-diff-pane"));
    assert!(labels(&runtime).contains(&"View changes".to_string()));

    click(&mut runtime, "part-turn-1-changes-action");
    assert_eq!(runtime.state.dispatch_diff.as_ref().unwrap().load, Load::Pending);
    record_loaded(&mut runtime, None);
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().selected_file(),
        None,
        "View changes opens all files"
    );
    assert!(drawn(&runtime, "df-0-header"));
    assert!(drawn(&runtime, "df-2-header"));
    assert!(unique_keys(&runtime));
}

#[test]
fn keyboard_reaches_the_changed_path_the_pane_controls_and_the_close_button() {
    let mut runtime = scene(demo::dispatch_changes_fixture_scene, (1440.0, 900.0));
    press_enter(&mut runtime, "part-turn-1-path-0");
    assert!(runtime.state.dispatch_diff.is_some());
    record_loaded(&mut runtime, None);

    press_enter(&mut runtime, "diff-file-row-2");
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().selected_file(),
        Some(2)
    );
    press_enter(&mut runtime, "diff-mode-side-by-side");
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().mode(),
        monkey::diff::DiffMode::SideBySide
    );
    press_enter(&mut runtime, "diff-whitespace");
    assert!(runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().whitespace_ignored());
    press_enter(&mut runtime, "dispatch-diff-close");
    assert!(runtime.state.dispatch_diff.is_none(), "Enter on the close button closes the pane");
}

#[test]
fn a_truncated_diff_says_so_plainly_and_names_a_missing_selection_honestly() {
    let mut runtime = scene(demo::dispatch_diff_truncated_fixture_scene, (1440.0, 900.0));
    assert!(drawn(&runtime, "diff-large-note"));
    assert!(shown(&runtime, "diff-large-note-text").contains("Large diff — truncated at 512 KiB"));
    assert!(runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().doc.truncated);
    assert!(drawn(&runtime, "diff-file-row-3"));
    assert!(drawn(&runtime, "diff-file-row-4"));
    click(&mut runtime, "diff-file-row-3");
    assert_eq!(shown(&runtime, "df-3-header-binary"), "Binary");
    assert_eq!(shown(&runtime, "df-3-note-0-text"), "Binary file — diff not shown.");

    click(&mut runtime, "part-turn-1-path-0");
    let pane = runtime.state.dispatch_diff.as_ref().unwrap();
    assert_eq!(pane.selected_path.as_deref(), Some("crates/monkey/src/diff.rs"));
    runtime.update(|state, _| {
        state.open_dispatch_diff("dispatch-1", Some("src/past-the-cut.rs"));
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().unwrap().missing_selection.as_deref(),
        Some("src/past-the-cut.rs")
    );
    assert_eq!(
        shown(&runtime, "dispatch-diff-missing-text"),
        "No diff text for src/past-the-cut.rs in the truncated diff."
    );
    click(&mut runtime, "diff-file-row-0");
    assert!(!drawn(&runtime, "dispatch-diff-missing"), "picking a returned file clears the note");
}

#[test]
fn no_changes_shows_the_honest_state_not_an_empty_diff() {
    let runtime = scene(demo::dispatch_diff_empty_fixture_scene, (1440.0, 900.0));
    assert_eq!(shown(&runtime, "dispatch-diff-empty-title"), "No changes");
    assert_eq!(
        shown(&runtime, "dispatch-diff-empty-note"),
        "This dispatch's branch has no changes from its base."
    );
    assert!(drawn(&runtime, "dispatch-diff-meta"));
    assert_eq!(shown(&runtime, "dispatch-diff-meta-text"), "feat/queue-retry · base 9d293ab");
    assert!(!drawn(&runtime, "diff-viewer"));
    assert!(!drawn(&runtime, "diff-empty-state"));
    assert!(drawn(&runtime, "dispatch-diff-close"));
    assert!(drawn(&runtime, "dispatch-diff-pane"));
}

#[test]
fn a_failed_dispatch_shows_the_daemons_error_text_verbatim() {
    let runtime = scene(demo::dispatch_diff_error_fixture_scene, (1440.0, 900.0));
    let text = all_text(&runtime);
    assert!(text.contains("failed"), "{text}");
    assert!(text.contains("The worker could not start in the project folder."), "{text}");
    assert_eq!(shown(&runtime, "dispatch-diff-error-title"), "Changes are not available.");
    assert_eq!(
        shown(&runtime, "dispatch-diff-error-text"),
        "dispatch dispatch-1 has no branch to read: it has not settled, or the engine recorded none"
    );
    assert!(!text.contains("No changes"), "the error is never dressed up as an empty branch");
    assert!(!drawn(&runtime, "diff-viewer"));
    let retry = element(&runtime, "dispatch-diff-retry").expect("a retry action");
    assert_eq!(retry.role, "button");
    assert!(retry.focusable);
    let close = element(&runtime, "dispatch-diff-close").expect("a close action");
    assert_eq!(close.role, "button");
    assert!(close.focusable);
}

#[test]
fn a_live_dispatch_group_and_live_row_offer_the_changes_action() {
    let runtime = scene(demo::dispatch_running_scene, (1440.0, 900.0));
    assert!(element(&runtime, "part-turn-1-changes-action").is_some(),
        "a running settled-shape group still opens the pane and shows the daemon's answer");
    assert!(!labels(&runtime).iter().any(|label| label == "Apply" || label == "Open draft"));

    let live = scene(demo::dispatch_cli_running_scene, (1440.0, 900.0));
    assert!(element(&live, "dispatch-01m9wd0000-changes-action").is_some(),
        "a dispatch filed outside a turn offers the same read");
}

#[test]
fn apply_and_open_draft_remain_in_place_and_work_with_the_pane_open() {
    let mut runtime = scene(demo::dispatch_diff_unified_fixture_scene, (1440.0, 900.0));
    assert!(drawn(&runtime, "dispatch-diff-pane"));
    for key in ["part-turn-1-apply", "part-turn-1-draft"] {
        let action = element(&runtime, key).expect("the landing action is still drawn");
        assert_eq!(action.role, "button");
        assert!(action.focusable);
    }
    assert!(labels(&runtime).contains(&"Apply".to_string()));
    assert!(labels(&runtime).contains(&"Open draft".to_string()));
    let pane = runtime.state.dispatch_diff.as_ref().unwrap().clone();
    runtime.update(|state, _| {
        state.record_landing(
            "dispatch-1",
            monkey::state::LandingKind::Apply,
            Ok(ConversationDispatch {
                id: "dispatch-1".into(),
                bot: "quality-lead".into(),
                project: "brk1".into(),
                state: "settled".into(),
                branch: Some("feat/queue-retry".into()),
                result: Some(ConversationResult {
                    summary: "Reviewed the queue worker and updated the retry policy.".into(),
                    changed: vec!["crates/monkey/src/diff.rs".into()],
                    ..Default::default()
                }),
                applied: true,
                ..Default::default()
            }),
        );
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    let text = all_text(&runtime);
    assert!(text.contains("Applied"), "{text}");
    assert!(!labels(&runtime).contains(&"Apply".to_string()), "apply completed");
    assert!(labels(&runtime).contains(&"Open draft".to_string()), "open draft still works");
    assert!(runtime.state.dispatch_diff.is_some(), "the record change keeps the pane open");
    assert_ne!(
        runtime.state.dispatch_diff.as_ref().unwrap().requested,
        pane.requested,
        "the changed record asks once more"
    );
    record_loaded(&mut runtime, None);
    assert!(drawn(&runtime, "diff-viewer"));
}

struct CountingBackend {
    snapshot: Mutex<Snapshot>,
    files: DispatchFiles,
    diff: DispatchDiff,
    files_calls: AtomicUsize,
    diff_calls: AtomicUsize,
}

impl CountingBackend {
    fn new(snapshot: Snapshot, files: DispatchFiles, diff: DispatchDiff) -> Arc<Self> {
        Arc::new(CountingBackend {
            snapshot: Mutex::new(snapshot),
            files,
            diff,
            files_calls: AtomicUsize::new(0),
            diff_calls: AtomicUsize::new(0),
        })
    }

    fn update_dispatch(&self, summary: &str) {
        let mut snapshot = self.snapshot.lock().unwrap();
        let dispatch = snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| &mut captain.threads)
            .find_map(|thread| thread.live.dispatches.get_mut("dispatch-1"))
            .expect("the fixture dispatch");
        if let Some(result) = &mut dispatch.result {
            result.summary = summary.to_string();
        }
        dispatch.applied = true;
    }
}

impl Backend for CountingBackend {
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().unwrap().clone())
    }

    fn poll_live(&self, _fetch_asks: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }

    fn send(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn set_issue_status(&self, _project: &str, _issue: &str, _status: &str) -> Result<(), String> {
        Ok(())
    }

    fn answer_ask(&self, _ask: &str, _answer: Option<&str>, _decline: bool) -> Result<(), String> {
        Ok(())
    }

    fn tool_output(&self, _call: &str) -> Result<ToolOutput, String> {
        Err("not used".into())
    }

    fn dispatch_files(&self, _id: &str) -> Result<DispatchFiles, String> {
        self.files_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.files.clone())
    }

    fn dispatch_diff(&self, _id: &str) -> Result<DispatchDiff, String> {
        self.diff_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.diff.clone())
    }
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the dispatch read never arrived");
}

#[test]
fn the_pane_reads_once_when_opened_and_again_only_when_the_record_changes() {
    let mut snapshot = demo::snapshot();
    let dispatch = ConversationDispatch {
        id: "dispatch-1".into(),
        bot: "quality-lead".into(),
        project: "brk1".into(),
        state: "settled".into(),
        branch: Some("feat/queue-retry".into()),
        result: Some(ConversationResult {
            summary: "Done".into(),
            changed: vec!["crates/monkey/src/diff.rs".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: "monkey-thread".into(),
            title: String::new(),
            entries: Vec::new(),
            live: LiveView {
                dispatches: [("dispatch-1".to_string(), dispatch)].into_iter().collect(),
                ..Default::default()
            },
        }],
    });
    let backend = CountingBackend::new(
        snapshot.clone(),
        demo::dispatch_files_fixture(),
        demo::dispatch_diff_fixture(false),
    );
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = snapshot;
    state.page = Page::Thread;
    state.thread = "monkey-thread".into();
    state.open_dispatch_diff("dispatch-1", None);
    wait_for(&mut state, |state| {
        state.dispatch_diff.as_ref().is_some_and(|pane| pane.is_loaded())
    });
    assert_eq!(backend.files_calls.load(Ordering::SeqCst), 1, "one files read on open");
    assert_eq!(backend.diff_calls.load(Ordering::SeqCst), 1, "one diff read on open");

    state.link.refresh();
    std::thread::sleep(Duration::from_millis(120));
    state.apply();
    assert_eq!(backend.files_calls.load(Ordering::SeqCst), 1, "no polling timer on the pane");
    assert_eq!(backend.diff_calls.load(Ordering::SeqCst), 1, "no polling timer on the pane");

    backend.update_dispatch("Done after apply");
    state.link.refresh();
    wait_for(&mut state, |state| {
        backend.files_calls.load(Ordering::SeqCst) >= 2
            && backend.diff_calls.load(Ordering::SeqCst) >= 2
            && state.dispatch_diff.as_ref().is_some_and(|pane| pane.is_loaded())
    });
    assert_eq!(backend.files_calls.load(Ordering::SeqCst), 2, "the changed record asks once more");
    assert_eq!(backend.diff_calls.load(Ordering::SeqCst), 2, "the changed record asks once more");
}

#[test]
fn a_bot_conversation_opens_the_same_changed_list_into_the_pane() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    let dispatch = ConversationDispatch {
        id: "dispatch-bot".into(),
        bot: "quality-lead".into(),
        project: "brk1".into(),
        state: "settled".into(),
        branch: Some("feat/bot-thread".into()),
        result: Some(ConversationResult {
            summary: "Reviewed the queue.".into(),
            changed: vec!["crates/monkey/src/diff.rs".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .find(|captain| captain.id == "quality-lead")
            .and_then(|captain| captain.threads.iter_mut().find(|thread| thread.id == "worst-thread"))
            .expect("the bot's thread");
        thread.live.dispatches.insert(dispatch.id.clone(), dispatch);
    }
    state.page = Page::Thread;
    state.thread = "worst-thread".into();
    state.rail_open = false;
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);

    assert_eq!(runtime.state.page, Page::Thread);
    let path = element(&runtime, "dispatch-dispatch-bot-path-0").expect("the bot's changed path");
    assert_eq!(path.role, "button");
    click(&mut runtime, "dispatch-dispatch-bot-path-0");
    let pane = runtime.state.dispatch_diff.as_ref().expect("the bot thread opens the pane");
    assert_eq!(pane.dispatch, "dispatch-bot");
    assert_eq!(pane.load, Load::Pending);
    assert_eq!(pane.selected_path.as_deref(), Some("crates/monkey/src/diff.rs"));
    let requested = pane.requested.clone();
    let files = demo::dispatch_files_fixture();
    let diff = demo::dispatch_diff_fixture(false);
    runtime.update(|state, _| {
        assert!(state.record_dispatch_diff(
            "dispatch-bot",
            &requested,
            Ok((files, diff)),
        ));
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(drawn(&runtime, "diff-viewer"));
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().unwrap().diff.as_ref().unwrap().selected_file(),
        Some(0)
    );
}
