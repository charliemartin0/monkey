//! The diff viewer component, headless through the window fixture route: unified and
//! side-by-side toggle, file stats, whitespace toggle, context folds that open a step at a
//! time, honest empty/binary/truncated states, and a long file kept virtualized.

use std::collections::HashSet;
use std::sync::Arc;

use monkey::diff::{DiffDoc, DiffState};
use monkey::state::{Link, State};
use monkey::{demo, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn scene(scene_fn: fn(&mut State), size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    scene_fn(&mut state);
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

#[test]
fn unified_fixture_renders_stats_files_and_rows() {
    let runtime = scene(demo::diff_unified_fixture_scene, (1440.0, 900.0));
    assert_eq!(shown(&runtime, "diff-stat-files"), "3 files changed");
    assert_eq!(shown(&runtime, "diff-stat-adds"), "+11");
    assert_eq!(shown(&runtime, "diff-stat-dels"), "-5");
    assert_eq!(shown(&runtime, "diff-files-caption-label"), "FILES");
    assert!(element(&runtime, "diff-file-row-0").is_some());
    assert!(element(&runtime, "diff-file-row-1").is_some());
    assert!(element(&runtime, "diff-file-row-2").is_some());
    assert_eq!(shown(&runtime, "diff-file-row-0-adds"), "+6");
    assert_eq!(shown(&runtime, "diff-file-row-0-dels"), "-5");
    assert_eq!(shown(&runtime, "diff-file-row-1-adds"), "+1");
    assert_eq!(shown(&runtime, "diff-file-row-2-adds"), "+4");
    assert!(element(&runtime, "diff-file-row-0").unwrap().label.unwrap().contains("crates/monkey/src/diff.rs"));
    assert!(element(&runtime, "diff-file-row-2").unwrap().label.unwrap().contains("A +4 -0"));

    // The stats row spans the top; the file list sits left of the diff pane, not over it.
    let stats = element(&runtime, "diff-stats-row").unwrap().rect;
    let body = element(&runtime, "diff-body").unwrap().rect;
    let files = element(&runtime, "diff-file-list").unwrap().rect;
    let pane = element(&runtime, "diff-pane").unwrap().rect;
    assert!(stats[1] + stats[3] <= body[1] + 1.0, "{stats:?} {body:?}");
    assert!(files[2] > 0.0 && pane[2] > 0.0);
    assert!(files[0] + files[2] <= pane[0] + 1.0, "{files:?} {pane:?}");
    assert!((pane[0] + pane[2] - body[0] - body[2]).abs() < 2.0);

    // The first hunk folds its long context runs and shows the unified rows around its changes.
    assert!(drawn(&runtime, "df-0-h0-fold-0"));
    assert!(drawn(&runtime, "df-0-h0-fold-16"));
    assert!(drawn(&runtime, "df-0-h0-fold-29"));
    assert!(drawn(&runtime, "df-0-h0-hunk"));
    assert!(drawn(&runtime, "df-0-h0-u5"));
    assert!(drawn(&runtime, "df-0-h0-u8"));
    assert!(drawn(&runtime, "df-0-h0-u10-text"));
    assert!(shown(&runtime, "df-0-h0-u10-text").contains("let mut parts = raw.split(\",\")"));
    assert!(shown(&runtime, "df-0-h0-u8-sign") == "-");
    assert_eq!(
        shown(&runtime, "df-0-gap-1-text"),
        "⋯  6 unmodified lines not in this diff"
    );
    assert!(unique_keys(&runtime), "no row key is drawn twice");
}

#[test]
fn mode_toggle_switches_between_unified_and_side_by_side() {
    let mut runtime = scene(demo::diff_unified_fixture_scene, (1440.0, 900.0));
    assert_eq!(
        runtime.state.diff_fixture.as_ref().unwrap().mode(),
        monkey::diff::DiffMode::Unified
    );
    assert!(drawn(&runtime, "df-0-h0-u8"));
    assert!(!drawn(&runtime, "df-0-h0-s8"));

    click(&mut runtime, "diff-mode-side-by-side");
    assert_eq!(
        runtime.state.diff_fixture.as_ref().unwrap().mode(),
        monkey::diff::DiffMode::SideBySide
    );
    assert!(!drawn(&runtime, "df-0-h0-u8"), "unified rows are gone");
    assert!(drawn(&runtime, "df-0-h0-s8"), "the paired change row appears");
    assert!(drawn(&runtime, "df-0-h0-sr12"), "the unpaired addition gets its own row");
    let left = element(&runtime, "df-0-h0-s8-left").unwrap().rect;
    let right = element(&runtime, "df-0-h0-s8-right").unwrap().rect;
    assert!(left[2] > 0.0 && right[2] > 0.0);
    assert!(left[0] + left[2] <= right[0] + 1.0, "{left:?} {right:?}");
    assert!(shown(&runtime, "df-0-h0-s8-left-l-text").contains("raw.split(',')"));
    assert!(shown(&runtime, "df-0-h0-s8-right-r-text").contains("raw.split(\",\")"));
    assert!(shown(&runtime, "df-0-h0-s8-right-r-sign") == "+");
    assert!(element(&runtime, "diff-mode-side-by-side").is_some());

    click(&mut runtime, "diff-mode-unified");
    assert_eq!(
        runtime.state.diff_fixture.as_ref().unwrap().mode(),
        monkey::diff::DiffMode::Unified
    );
    assert!(drawn(&runtime, "df-0-h0-u8"));
    assert!(!drawn(&runtime, "df-0-h0-s8"));
    assert!(unique_keys(&runtime));
}

#[test]
fn whitespace_toggle_hides_edge_whitespace_changes_and_updates_stats() {
    let mut runtime = scene(demo::diff_unified_fixture_scene, (1440.0, 900.0));
    assert!(!drawn(&runtime, "df-0-h0-ws-22"));
    assert!(drawn(&runtime, "df-0-h0-u22"));

    click(&mut runtime, "diff-whitespace");
    let state = runtime.state.diff_fixture.as_ref().unwrap();
    assert!(state.whitespace_ignored());
    assert_eq!(shown(&runtime, "diff-stat-adds"), "+10");
    assert_eq!(shown(&runtime, "diff-stat-dels"), "-4");
    assert_eq!(shown(&runtime, "diff-file-row-0-adds"), "+5");
    assert_eq!(shown(&runtime, "diff-file-row-0-dels"), "-4");
    assert!(drawn(&runtime, "df-0-h0-ws-22"));
    assert_eq!(shown(&runtime, "df-0-h0-ws-22-text"), "Whitespace-only change ignored");
    assert!(!drawn(&runtime, "df-0-h0-u22"), "the whitespace-only removal is hidden");
    assert!(!drawn(&runtime, "df-0-h0-u24"), "the whitespace-only addition is hidden");
    assert!(drawn(&runtime, "df-0-h0-u23"), "the real removal stays");
    assert!(drawn(&runtime, "df-0-h0-u25-text"));
    assert!(shown(&runtime, "df-0-h0-u25-text").contains("state.doc.files.len()"));

    click(&mut runtime, "diff-whitespace");
    assert!(!runtime.state.diff_fixture.as_ref().unwrap().whitespace_ignored());
    assert_eq!(shown(&runtime, "diff-stat-adds"), "+11");
    assert_eq!(shown(&runtime, "diff-stat-dels"), "-5");
    assert!(!drawn(&runtime, "df-0-h0-ws-22"));
    assert!(drawn(&runtime, "df-0-h0-u22"));
    assert!(unique_keys(&runtime));
}

#[test]
fn context_folds_open_a_step_at_a_time_and_the_expanded_fixture_shows_them_open() {
    let mut runtime = scene(demo::diff_unified_fixture_scene, (1440.0, 900.0));
    assert!(drawn(&runtime, "df-0-h0-fold-0"));
    assert!(!drawn(&runtime, "df-0-h0-u0"), "the first folded context line is not mounted yet");
    assert!(!element(&runtime, "df-0-gap-1").unwrap().focusable);
    assert_eq!(shown(&runtime, "df-0-h0-fold-0-label"), "⋯  Show 5 more unmodified lines");

    click(&mut runtime, "df-0-h0-fold-0");
    let state = runtime.state.diff_fixture.as_ref().unwrap();
    assert_eq!(state.revealed.get(&(0, 0, 0)), Some(&monkey::diff::CONTEXT_STEP));
    assert!(!drawn(&runtime, "df-0-h0-fold-0"), "the opened fold row is gone");
    assert!(drawn(&runtime, "df-0-h0-u0-text"));
    assert!(shown(&runtime, "df-0-h0-u0-text").contains("The diff viewer"));
    assert!(drawn(&runtime, "df-0-h0-fold-16"));
    click(&mut runtime, "df-0-h0-fold-16");
    assert!(drawn(&runtime, "df-0-h0-u16"));
    click(&mut runtime, "df-0-h0-fold-29");
    assert!(drawn(&runtime, "df-0-h0-u29"));
    assert!(unique_keys(&runtime));

    let expanded = scene(demo::diff_context_expanded_fixture_scene, (1440.0, 900.0));
    assert!(!drawn(&expanded, "df-0-h0-fold-0"));
    assert!(!drawn(&expanded, "df-0-h0-fold-16"));
    assert!(!drawn(&expanded, "df-0-h0-fold-29"));
    assert!(drawn(&expanded, "df-0-h0-u0"));
}

#[test]
fn file_list_selects_one_file_and_returns_to_all() {
    let mut runtime = scene(demo::diff_unified_fixture_scene, (1440.0, 900.0));
    click(&mut runtime, "diff-file-row-1");
    assert_eq!(runtime.state.diff_fixture.as_ref().unwrap().selected_file(), Some(1));
    assert!(drawn(&runtime, "df-1-header"));
    assert!(!drawn(&runtime, "df-0-header"));
    assert_eq!(shown(&runtime, "df-1-h0-u3-text"), "/// Additions use the green-tinted diff surface.");
    click(&mut runtime, "diff-file-all");
    assert_eq!(runtime.state.diff_fixture.as_ref().unwrap().selected_file(), None);
    assert!(drawn(&runtime, "df-0-header"));
    assert!(drawn(&runtime, "df-2-header"));
    assert!(element(&runtime, "diff-file-row-1").unwrap().fill == monkey::theme::clear());
}

#[test]
fn empty_state_is_honest_and_keeps_its_controls() {
    let runtime = scene(demo::diff_empty_fixture_scene, (1080.0, 720.0));
    assert_eq!(shown(&runtime, "diff-empty"), "No changes to show.");
    assert_eq!(shown(&runtime, "diff-empty-note"), "Nothing differs from the base.");
    assert_eq!(shown(&runtime, "diff-stat-files"), "0 files changed");
    assert_eq!(shown(&runtime, "diff-stat-adds"), "+0");
    assert_eq!(shown(&runtime, "diff-stat-dels"), "-0");
    assert!(element(&runtime, "diff-empty-state").is_some());
    assert!(!drawn(&runtime, "diff-file-list"));
    assert!(drawn(&runtime, "diff-mode-unified"));
    assert!(drawn(&runtime, "diff-mode-side-by-side"));
    assert!(drawn(&runtime, "diff-whitespace"));
}

#[test]
fn binary_and_truncated_large_states_are_stated_plainly() {
    let mut runtime = scene(demo::diff_states_fixture_scene, (1440.0, 900.0));
    assert!(drawn(&runtime, "diff-large-note"));
    assert!(shown(&runtime, "diff-large-note-text").contains("Large diff — truncated at 512 KiB"));
    assert!(element(&runtime, "diff-file-row-3").is_some());

    click(&mut runtime, "diff-file-row-3");
    assert!(drawn(&runtime, "df-3-header"));
    assert!(shown(&runtime, "df-3-header-path").contains("assets/mark.png"));
    assert_eq!(shown(&runtime, "df-3-header-binary"), "Binary");
    assert_eq!(shown(&runtime, "df-3-note-0-text"), "Binary file — diff not shown.");
    assert!(!drawn(&runtime, "df-3-h0-hunk"), "a binary file draws no fake lines");
    assert!(unique_keys(&runtime));

    click(&mut runtime, "diff-file-row-4");
    assert_eq!(
        shown(&runtime, "df-4-note-0-text"),
        "File mode changed from 100644 to 100755; no line changes."
    );
    assert_eq!(shown(&runtime, "diff-file-row-4-path"), "scripts/deploy.sh");
    assert!(unique_keys(&runtime));
}

#[test]
fn a_long_file_stays_virtualized_and_scrolls_to_any_line() {
    let lines = 1200;
    let mut patch = format!(
        "diff --git a/crates/monkey/src/long.rs b/crates/monkey/src/long.rs\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/crates/monkey/src/long.rs\n@@ -0,0 +1,{lines} @@\n"
    );
    for number in 1..=lines {
        patch.push_str(&format!("+line {number}\n"));
    }
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.rail_open = false;
    state.diff_fixture = Some(DiffState::new(DiffDoc::parse(&patch)));
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);

    let line_keys = |runtime: &Runtime<State>| -> Vec<usize> {
        let mut indices: Vec<usize> = runtime
            .elements()
            .into_iter()
            .filter(|element| !element.exiting)
            .filter_map(|element| element.key)
            .filter_map(|key| {
                let rest = key.strip_prefix("df-0-h0-u")?;
                if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                rest.parse().ok()
            })
            .collect();
        indices.sort_unstable();
        indices.dedup();
        indices
    };

    let top = line_keys(&runtime);
    assert!(!top.is_empty() && top.len() < 120, "only the window is mounted, got {}", top.len());
    assert!(top.contains(&0));
    assert!(!top.contains(&(lines - 1)));
    assert!(drawn(&runtime, "df-0-h0-u0-text"));

    runtime.update(|_, tx| tx.scroll_into_view("df-0-h0-u1199".to_string()));
    settle(&mut runtime);
    let bottom = line_keys(&runtime);
    assert!(bottom.contains(&(lines - 1)), "the last line is reachable by scroll");
    assert!(!bottom.contains(&0), "the top unmounts once scrolled away");
    assert!(bottom.len() < 120, "still only a window: {}", bottom.len());
    assert!(shown(&runtime, "df-0-h0-u1199-text").contains("line 1200"));
    assert!(unique_keys(&runtime));

    runtime.update(|_, tx| tx.scroll_into_view("df-0-h0-u637".to_string()));
    settle(&mut runtime);
    let middle = line_keys(&runtime);
    assert!(middle.contains(&637), "a sampled middle row is reachable");
    assert!(middle.len() < 120);
    assert!(unique_keys(&runtime));
}

#[test]
fn controls_and_folds_work_from_the_keyboard() {
    let mut runtime = scene(demo::diff_unified_fixture_scene, (1440.0, 900.0));
    press_enter(&mut runtime, "diff-mode-side-by-side");
    assert_eq!(
        runtime.state.diff_fixture.as_ref().unwrap().mode(),
        monkey::diff::DiffMode::SideBySide
    );
    press_enter(&mut runtime, "diff-mode-unified");
    press_enter(&mut runtime, "diff-whitespace");
    assert!(runtime.state.diff_fixture.as_ref().unwrap().whitespace_ignored());
    press_enter(&mut runtime, "diff-whitespace");
    press_enter(&mut runtime, "df-0-h0-fold-0");
    assert!(runtime.state.diff_fixture.as_ref().unwrap().revealed.contains_key(&(0, 0, 0)));
    assert!(drawn(&runtime, "df-0-h0-u0"));
}

#[test]
fn a_narrow_window_keeps_the_file_list_and_split_pane_usable() {
    let mut runtime = scene(demo::diff_side_by_side_fixture_scene, (720.0, 720.0));
    let files = element(&runtime, "diff-file-list").unwrap().rect;
    let pane = element(&runtime, "diff-pane").unwrap().rect;
    assert!(files[2] > 150.0, "the file list keeps its floor: {files:?}");
    assert!(pane[2] > 200.0, "the diff pane keeps real width: {pane:?}");
    assert!(files[0] + files[2] <= pane[0] + 1.0);
    let left = element(&runtime, "df-0-h0-s8-left").unwrap().rect;
    let right = element(&runtime, "df-0-h0-s8-right").unwrap().rect;
    assert!(left[2] > 60.0 && right[2] > 60.0, "{left:?} {right:?}");
    assert!(left[0] + left[2] <= right[0] + 1.0);
    let stats = element(&runtime, "diff-stats-row").unwrap().rect;
    let controls = element(&runtime, "diff-controls").unwrap().rect;
    let summary = element(&runtime, "diff-stats").unwrap().rect;
    assert!(summary[0] + summary[2] <= controls[0] + 1.0, "{summary:?} {controls:?}");
    assert!(controls[0] + controls[2] <= stats[0] + stats[2] + 1.0);

    click(&mut runtime, "diff-mode-unified");
    let code = element(&runtime, "df-0-h0-u10-text").unwrap().rect;
    assert!(code[2] > 100.0, "unified code still has width in a narrow window: {code:?}");
    assert!(unique_keys(&runtime));
}
