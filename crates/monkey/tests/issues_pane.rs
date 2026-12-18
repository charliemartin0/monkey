use std::collections::HashSet;
use std::sync::Arc;

use monkey::{demo, state::{HomeIssue, HomeProject, Link, Page, State, Status}, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn scene(size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::bot_conversation_closed_scene(&mut state);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} not drawn"))
}

/// Runs frames until every spring has landed, so a rect is read where the layout comes to rest.
/// A toggle starts Rune's width transition; one frame after it, the old width is still on screen.
fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
        runtime.frame(0.1);
    }
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn key(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent { key, mods: Mods::default() });
    settle(runtime);
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n")
}

#[test]
fn pane_keeps_conversation_visible_while_list_detail_and_back_work() {
    let mut runtime = scene((1440.0, 900.0));
    let thread = runtime.state.thread.clone();
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(element(&runtime, "titlebar-issues").label.as_deref(), Some("Open issues sidebar"));
    click(&mut runtime, "titlebar-issues");
    assert!(runtime.state.issues_open);
    assert_eq!(element(&runtime, "titlebar-issues").expanded, Some(true));
    let pane = element(&runtime, "issues-pane").rect;
    let chat = element(&runtime, "thread-column").rect;
    let composer = element(&runtime, "composer-field").rect;
    assert!(chat[2] > 0.0 && pane[2] > 0.0);
    assert!(chat[0] + chat[2] <= pane[0] + 1.0, "{chat:?} {pane:?}");
    assert!(composer[0] + composer[2] <= pane[0] + 1.0, "{composer:?} {pane:?}");
    assert!(element(&runtime, "issues-section-in_progress").label.unwrap().contains("In progress"));
    click(&mut runtime, "issues-row-01m9brk0001");
    assert_eq!(runtime.state.thread, thread);
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("01m9brk0001"));
    assert!(element(&runtime, "issues-detail-title").text.is_some());
    assert_eq!(element(&runtime, "issues-detail-filed-by").text.as_deref(),
        Some("Filed by Performance Reviews Quarterly Insights"));
    assert!(element(&runtime, "conversation-heading").text.is_some());
    click(&mut runtime, "issues-detail-status");
    click(&mut runtime, "issues-status-in_review");
    assert_eq!(runtime.state.snapshot.issues.iter().find(|issue| issue.id == "01m9brk0001").unwrap().status,
        Status::InReview);
    click(&mut runtime, "issues-list-tab");
    assert!(runtime.state.selected_issue.is_none());
    assert_eq!(runtime.state.thread, thread);
    assert!(!runtime.elements().iter().any(|element| !element.exiting && element.key.as_deref() == Some("issues-close")),
        "the title bar is the one closer; the pane draws no second");
    assert_eq!(element(&runtime, "titlebar-issues").label.as_deref(), Some("Close issues sidebar"));
    click(&mut runtime, "titlebar-issues");
    assert!(!runtime.state.issues_open);
    assert_eq!(element(&runtime, "titlebar-issues").label.as_deref(), Some("Open issues sidebar"));
    assert_eq!(runtime.state.page, Page::Thread);
    assert!(runtime.elements().iter().all(|element| element.exiting || element.key.as_deref() != Some("issues-pane")));
}

#[test]
fn every_daemon_issue_status_round_trips() {
    for status in Status::ALL {
        assert_eq!(Status::parse(status.as_str()), status);
    }
    assert_eq!(Status::parse("in_review").label(), "In review");
    assert_eq!(Status::parse("canceled").label(), "Canceled");
}

#[test]
fn the_rail_and_the_pane_never_share_a_key() {
    let mut runtime = scene((1440.0, 900.0));
    click(&mut runtime, "titlebar-bots");
    click(&mut runtime, "bot-quality-lead-caret");
    assert!(runtime.elements().iter().any(|element| !element.exiting && element.key.as_deref() == Some("issue-01m9brk0001")),
        "the rail draws the filing the pane will list too");
    click(&mut runtime, "titlebar-issues");
    let mut seen = HashSet::new();
    for element in runtime.elements().into_iter().filter(|element| !element.exiting) {
        if let Some(key) = element.key {
            assert!(seen.insert(key.clone()),
                "{key} is drawn twice while the rail and the pane list the same filing");
        }
    }
}

#[test]
fn the_status_menu_closes_on_a_press_outside_and_keeps_the_pane() {
    let mut runtime = scene((1440.0, 900.0));
    click(&mut runtime, "titlebar-issues");
    click(&mut runtime, "issues-row-01m9brk0001");
    click(&mut runtime, "issues-detail-status");
    assert!(runtime.state.status_menu, "the menu opens");
    click(&mut runtime, "issues-detail-title");
    assert!(!runtime.state.status_menu, "a press anywhere outside closes it");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("01m9brk0001"));
    assert!(runtime.elements().iter().any(|element| !element.exiting && element.key.as_deref() == Some("issues-pane")));
}

#[test]
fn a_pane_status_change_reaches_the_work_page_and_the_daemon_snapshot() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.snapshot.home.projects.push(HomeProject {
        id: "brk1".to_string(),
        name: "Aleksandra Wiśniewska-Kowalczyk".to_string(),
        issues: vec![HomeIssue {
            id: "01m9brk0001".to_string(),
            project: "brk1".to_string(),
            qualified_id: "brk1/01m9brk0001".to_string(),
            title: "Incorrect handling in the nightly sweep summary line".to_string(),
            status: "in_progress".to_string(),
            assignee: None,
            dispatch_running: false,
            pull_request: None,
            ..HomeIssue::default()
        }],
        recently_completed: Vec::new(),
    });
    state.page = Page::Home;
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    click(&mut runtime, "titlebar-issues");
    click(&mut runtime, "issues-row-01m9brk0001");
    click(&mut runtime, "issues-detail-status");
    click(&mut runtime, "issues-status-done");
    assert_eq!(runtime.state.snapshot.issues.iter().find(|issue| issue.id == "01m9brk0001").unwrap().status,
        Status::Done);
    assert_eq!(runtime.state.snapshot.home.projects[0].issues[0].status, "done",
        "Home reads the same change without waiting for a poll");
    assert_eq!(element(&runtime, "issues-detail-status").label.as_deref(), Some("Change status, Done"));
    runtime.update(|state, _| state.page = Page::Work);
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Done"), "the Work row says the new state");
}

#[test]
fn the_pane_opens_its_detail_and_shuts_its_menu_from_the_keyboard() {
    let mut runtime = scene((1440.0, 900.0));
    click(&mut runtime, "titlebar-issues");
    assert!(runtime.state.issues_open);
    key(&mut runtime, Key::Enter);
    assert!(!runtime.state.issues_open, "Enter on the focused sidebar control closes it");
    key(&mut runtime, Key::Text(" ".into()));
    assert!(runtime.state.issues_open, "Space opens it again");

    let focused = |runtime: &Runtime<State>| runtime.elements().into_iter()
        .find(|element| !element.exiting && element.focused).and_then(|element| element.key);
    let mut reached = None;
    for _ in 0..40 {
        key(&mut runtime, Key::Tab);
        if let Some(row) = focused(&runtime).filter(|key| key.starts_with("issues-row-")) {
            reached = Some(row);
            break;
        }
    }
    let row = reached.expect("Tab reaches the pane's rows");
    let id = row.trim_start_matches("issues-row-").to_string();
    key(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.selected_issue.as_deref(), Some(id.as_str()),
        "Enter on the focused row opens its detail");
    assert!(element(&runtime, "issues-detail-title").text.is_some());

    click(&mut runtime, "issues-detail-status");
    assert!(runtime.state.status_menu);
    key(&mut runtime, Key::Escape);
    assert!(!runtime.state.status_menu, "Escape shuts the menu");
}

#[test]
fn a_small_window_shares_itself_between_the_conversation_and_the_pane() {
    let mut runtime = scene((720.0, 720.0));
    click(&mut runtime, "titlebar-issues");
    let pane = element(&runtime, "issues-pane").rect;
    let chat = element(&runtime, "thread-column").rect;
    let reading = element(&runtime, "transcript-column").rect;
    let composer = element(&runtime, "composer-column").rect;
    assert!(pane[2] >= 300.0, "the pane keeps its floor: {pane:?}");
    assert!(chat[2] > 0.0 && composer[2] > 0.0);
    assert!(chat[0] + chat[2] <= pane[0] + 1.0, "{chat:?} {pane:?}");
    assert!(composer[0] + composer[2] <= pane[0] + 1.0, "{composer:?} {pane:?}");
    assert!(reading[0] >= monkey::theme::MARGIN - 0.5,
        "the narrow conversation keeps a margin off the window edge: {reading:?}");
    assert!(composer[0] >= monkey::theme::MARGIN - 0.5,
        "and so does the composer: {composer:?}");
    assert!(reading[2] <= monkey::theme::MEASURE + 0.5 && composer[2] <= monkey::theme::MEASURE + 0.5);
}

#[test]
fn the_open_issues_tab_stays_beside_the_list_and_reopens_it() {
    let mut runtime = scene((1440.0, 900.0));
    click(&mut runtime, "titlebar-issues");
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || element.key.as_deref() != Some("issues-detail-tab")),
        "no issue has been opened, so the strip draws no issue tab"
    );
    click(&mut runtime, "issues-row-01m9brk0001");
    let opened = element(&runtime, "issues-detail-tab");
    assert_eq!(opened.role, "tab");
    let named = opened.label.clone().expect("the issue tab names its issue");
    assert!(named.contains("0001") && named.contains("Incorrect"), "{named}");
    assert_eq!(opened.fill, monkey::theme::raised(), "the open issue's tab is the raised step");
    assert_eq!(element(&runtime, "issues-list-tab").fill, monkey::theme::clear());

    click(&mut runtime, "issues-list-tab");
    assert!(runtime.state.selected_issue.is_none());
    let kept = element(&runtime, "issues-detail-tab");
    assert_eq!(kept.label, Some(named), "the issue's tab stays beside the list");
    assert_eq!(kept.fill, monkey::theme::clear(), "and reads unselected while the list shows");

    let mut reached = false;
    for _ in 0..40 {
        key(&mut runtime, Key::Tab);
        if runtime.elements().into_iter().any(|element| !element.exiting && element.focused
            && element.key.as_deref() == Some("issues-detail-tab"))
        {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the issue's tab");
    key(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("01m9brk0001"),
        "Enter on the issue tab re-opens its detail");
    assert_eq!(element(&runtime, "issues-detail-tab").fill, monkey::theme::raised());
    assert!(element(&runtime, "issues-detail-title").text.is_some());
}

#[test]
fn a_folded_section_stays_folded_through_detail_and_a_closed_pane() {
    let mut runtime = scene((1440.0, 900.0));
    let todo: Vec<String> = runtime.state.snapshot.issues.iter()
        .filter(|issue| issue.status == Status::Todo)
        .map(|issue| format!("issues-row-{}", issue.id))
        .collect();
    assert!(!todo.is_empty(), "the fixture carries todos to fold");
    click(&mut runtime, "titlebar-issues");
    assert_eq!(element(&runtime, "issues-section-todo").expanded, Some(true));
    assert!(todo.iter().all(|key| runtime.elements().iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key.as_str()))));
    click(&mut runtime, "issues-section-todo");
    assert_eq!(element(&runtime, "issues-section-todo").expanded, Some(false));
    assert!(todo.iter().all(|key| runtime.elements().iter()
        .all(|element| element.exiting || element.key.as_deref() != Some(key.as_str()))),
        "the folded section hides its rows");

    click(&mut runtime, "issues-section-done");
    assert_eq!(element(&runtime, "issues-section-done").expanded, Some(true));
    click(&mut runtime, "issues-row-01m9brk0001");
    click(&mut runtime, "issues-list-tab");
    assert_eq!(element(&runtime, "issues-section-todo").expanded, Some(false),
        "a trip to the detail and back keeps the fold");
    assert_eq!(element(&runtime, "issues-section-done").expanded, Some(true));

    click(&mut runtime, "titlebar-issues");
    assert!(!runtime.state.issues_open);
    click(&mut runtime, "titlebar-issues");
    click(&mut runtime, "issues-list-tab");
    assert_eq!(element(&runtime, "issues-section-todo").expanded, Some(false),
        "closing and reopening the pane keeps it too");
    assert_eq!(element(&runtime, "issues-section-done").expanded, Some(true));
}

#[test]
fn the_list_comes_back_to_where_it_was_scrolled() {
    let mut runtime = scene((1440.0, 900.0));
    click(&mut runtime, "titlebar-issues");
    let list = element(&runtime, "issues-list").rect;
    let (x, y) = (list[0] + list[2] * 0.5, list[1] + list[3] * 0.5);
    for _ in 0..3 {
        runtime.wheel(x, y, -300.0);
        settle(&mut runtime);
    }
    let scrolled = element(&runtime, "issues-list").scrolled[1];
    assert!(scrolled > 0.0, "the wheel moves the list: {scrolled}");

    let viewport = element(&runtime, "issues-list-scroll").rect;
    let visible_row = runtime
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.key.as_deref().is_some_and(|key| key.starts_with("issues-row-"))
                && element.rect[1] >= viewport[1]
                && element.rect[1] + element.rect[3] <= viewport[1] + viewport[3]
        })
        .and_then(|element| element.key)
        .expect("a two-line row sits in the scrolled viewport");
    click(&mut runtime, &visible_row);
    click(&mut runtime, "issues-list-tab");
    let after_detail = element(&runtime, "issues-list").scrolled[1];
    assert!((after_detail - scrolled).abs() < 1.0,
        "the list returns where it was: {after_detail} against {scrolled}");

    click(&mut runtime, "titlebar-issues");
    click(&mut runtime, "titlebar-issues");
    click(&mut runtime, "issues-list-tab");
    let after_reopen = element(&runtime, "issues-list").scrolled[1];
    assert!((after_reopen - scrolled).abs() < 1.0,
        "and comes back there after the pane closes: {after_reopen} against {scrolled}");
}
