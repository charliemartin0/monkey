use std::sync::Arc;

use monkey::{demo, state::{Link, Page, State}, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};

fn scene(size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_dashboard_fixture_scene(&mut state);
    state.rail_open = false;
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 { runtime.frame(0.1); }
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime.elements().into_iter().find(|element|
        !element.exiting && element.key.as_deref() == Some(key)
    ).unwrap_or_else(|| panic!("{key} missing"))
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

#[test]
fn switching_and_closing_tabs_preserves_each_draft() {
    let mut runtime = scene((1440.0, 900.0));
    runtime.update(|s, _| s.open_thread("worst-thread"));
    settle(&mut runtime);
    runtime.update(|s, _| s.draft = TextEdit::new("first draft"));
    runtime.update(|s, _| s.open_thread("empty-thread"));
    settle(&mut runtime);
    runtime.update(|s, _| s.draft = TextEdit::new("second draft"));
    assert_eq!(runtime.state.conversation_tabs.len(), 2);
    click(&mut runtime, "conversation-tab-worst-thread");
    assert_eq!(runtime.state.draft.text, "first draft");
    click(&mut runtime, "conversation-tab-close-worst-thread");
    assert_eq!(runtime.state.thread, "empty-thread");
    assert_eq!(runtime.state.draft.text, "second draft");
    assert!(runtime.state.snapshot.captains.iter().flat_map(|c| &c.threads)
        .any(|thread| thread.id == "worst-thread"));
    runtime.update(|s, _| s.open_thread("worst-thread"));
    settle(&mut runtime);
    assert_eq!(runtime.state.draft.text, "first draft");
    assert_eq!(runtime.state.conversation_tabs.len(), 2);
    runtime.update(|s, _| s.open_thread("not-in-snapshot"));
    settle(&mut runtime);
    assert_eq!(runtime.state.thread, "worst-thread");
    assert_eq!(runtime.state.draft.text, "first draft");
}

#[test]
fn icon_controls_and_tabs_have_names_and_keyboard_activation() {
    let mut runtime = scene((1080.0, 720.0));
    runtime.update(|s, _| { s.open_thread("worst-thread"); s.open_thread("empty-thread"); });
    settle(&mut runtime);
    let control = element(&runtime, "titlebar-bots");
    assert_eq!(control.role, "button");
    assert_eq!(control.label.as_deref(), Some("Open bots sidebar"));
    assert_eq!(control.expanded, Some(false));
    assert!(control.help.is_some());
    let tab = element(&runtime, "conversation-tab-worst-thread");
    assert_eq!(tab.role, "tab");
    assert!(tab.focusable && tab.label.is_some());
    for _ in 0..60 {
        if element(&runtime, "conversation-tab-worst-thread").focused { break; }
        runtime.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        settle(&mut runtime);
    }
    assert!(element(&runtime, "conversation-tab-worst-thread").focused);
    runtime.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(&mut runtime);
    assert_eq!(runtime.state.thread, "worst-thread");
}

#[test]
fn the_issues_pane_names_its_actual_project_and_plans_stay_hidden() {
    let mut runtime = scene((720.0, 720.0));
    runtime.update(|s, _| { s.open_thread("worst-thread"); s.open_thread("empty-thread"); });
    settle(&mut runtime);
    click(&mut runtime, "titlebar-issues");
    assert_eq!(element(&runtime, "issues-project-scope").text.as_deref(),
        Some("All projects"), "the default pane scope is every project");
    runtime.update(|s, _| s.open_project_issues("brk1"));
    settle(&mut runtime);
    let expected = format!(
        "{} · All projects",
        runtime.state.snapshot.project.as_ref().unwrap().name
    );
    assert_eq!(element(&runtime, "issues-scope").label.as_deref(),
        Some(expected.as_str()),
        "a project-pinned pane names its actual project");
    runtime.update(|s, _| s.show_all_issue_projects());
    settle(&mut runtime);
    let pane = element(&runtime, "issues-pane").rect;
    let conversation = element(&runtime, "thread-column").rect;
    assert!(conversation[2] > 0.0 && pane[2] > 0.0);
    assert!(conversation[0] + conversation[2] <= pane[0] + 1.0);
    assert!(runtime.elements().iter().all(|element| element.exiting
        || !matches!(element.key.as_deref(), Some("titlebar-plan" | "plan" | "plan-gate"))));
    runtime.state.open_palette();
    assert!(runtime.state.palette.as_ref().unwrap()
        .items(&runtime.state.snapshot.captains, &runtime.state.palette_projects(), runtime.state.places())
        .iter().all(|item| !item.label.to_lowercase().contains("plan")));
    assert_eq!(runtime.state.page, Page::Thread);
}

#[test]
fn a_conversation_returns_to_its_scroll_position() {
    let mut runtime = scene((1080.0, 720.0));
    runtime.update(|s, _| {
        let thread = s.snapshot.captains.iter_mut().flat_map(|c| &mut c.threads)
            .find(|t| t.id == "worst-thread").unwrap();
        let first = thread.entries[0].clone();
        for n in 0..30 {
            let mut entry = first.clone();
            entry.id = format!("extra-{n}");
            thread.entries.push(entry);
        }
        s.open_thread("worst-thread");
    });
    settle(&mut runtime);
    let rect = element(&runtime, "transcript-scroll").rect;
    runtime.wheel(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0, 450.0);
    settle(&mut runtime);
    let before = element(&runtime, "entries").scrolled[1];
    assert!(before > 0.0);
    runtime.update(|s, _| s.open_thread("empty-thread"));
    settle(&mut runtime);
    click(&mut runtime, "conversation-tab-worst-thread");
    let after = element(&runtime, "entries").scrolled[1];
    assert!((before - after).abs() < 2.0, "{before} != {after}");
}
