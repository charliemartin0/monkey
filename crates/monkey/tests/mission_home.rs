use std::sync::Arc;

use monkey::{demo, state::{AskResolution, Link, Page, State}, theme, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn scene(setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n")
}

#[test]
fn home_opens_the_two_doors_without_the_transcript() {
    let mut runtime = scene(demo::home_scene);
    let text = shown(&runtime);
    assert!(!text.contains("See existing work and sessions"));
    assert!(!text.contains("Triage a new issue"));
    assert!(!text.contains("The release gate is open"));
    runtime.update(|state, _| state.rail_open = true);
    runtime.frame(0.0);
    runtime.click("home-add-project");
    runtime.frame(0.0);
    assert!(runtime.state.add_project_open);
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("project-modal")));
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("project-repo")));
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("project-folder")));
    assert_eq!(runtime.state.page, Page::Home);
    runtime.key(KeyEvent { key: Key::Text("x".into()), mods: Mods::default() });
    runtime.frame(0.0);
    assert_eq!(runtime.state.project_repo.text, "x", "the repository field receives initial focus");
    runtime.update(|state, _| state.project_repo = rune::TextEdit::new("owner/repo"));
    runtime.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    runtime.frame(0.0);
    assert!(!runtime.state.add_project_open);
    assert_eq!(runtime.state.project_repo.text, "owner/repo");
    assert!(!runtime.state.project_adding);
    assert!(runtime.elements().iter().all(|element| element.exiting || element.key.as_deref() != Some("project-modal")));
}

#[test]
fn fixture_suggestions_remain_under_the_issue_and_answer_in_place() {
    let mut runtime = scene(demo::home_work_fixture_scene);
    let text = shown(&runtime);
    assert!(text.contains("Fix the build"));
    assert!(text.contains("In review"));
    assert_eq!(runtime.state.snapshot.home.projects[0].issues[0].status, "in_review");
    runtime.update(|state, _| state.snapshot.home.projects[0].issues[0].status = "canceled".into());
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Canceled"));
    assert_eq!(runtime.state.snapshot.home.projects[0].issues[0].status, "canceled");
    assert!(!text.contains("Who should work on this issue?"), "asks are not duplicated on the dashboard");
    runtime.update(|state, tx| { state.open_bot("monkey"); tx.instant(); });
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("From the last recorded poll."));
    assert!(shown(&runtime).contains("Who should work on this issue?"));
    runtime.click("ask-fixture-idle-opt-1");
    runtime.frame(0.0);
    assert!(matches!(&runtime.state.snapshot.asks[0].resolution,
        AskResolution::Answered { answer, .. } if answer == "Leave it"));
    assert_eq!(runtime.state.page, Page::Thread);
}

#[test]
fn dashboard_is_centered_and_capped_while_conversation_stays_centered() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_dashboard_fixture_scene(&mut state);
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.frame(0.0);
    let rect = |runtime: &Runtime<State>, key: &str| runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn")).rect;
    let home = rect(&runtime, "mission-home");
    let dashboard = rect(&runtime, "home-column");
    assert!((dashboard[2] - 1120.0).abs() < 1.0, "the dashboard is capped");
    assert!((dashboard[0] + dashboard[2] / 2.0 - home[0] - home[2] / 2.0).abs() < 1.0,
        "the dashboard is centered in the Home pane");
    let decisions = rect(&runtime, "home-decisions");
    let results = rect(&runtime, "home-results");
    assert!(decisions[0] + decisions[2] <= results[0] + 1.0, "wide Home has two columns");
    assert!(decisions[2] > results[2], "decisions get the wider column");
    assert!((rect(&runtime, "composer-field")[2] - theme::MEASURE).abs() < 1.0);
    assert!(shown(&runtime).contains("The linked check failed."), "open asks are Home's person items");
    assert!(!shown(&runtime).contains("Unassigned"), "project issue status is not mirrored on Home");
    assert!(runtime.elements().iter().all(|element| element.exiting || element.key.as_deref() != Some("work-issue-fixture-issue")));
    let rail_name = runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some("bot-quality-lead-name"))
        .expect("project bot name is drawn");
    assert_eq!(rail_name.text.as_deref(), Some("Performance Reviews…"));
    assert!(rail_name.rect[3] <= 40.0, "the rail name takes at most two lines");
    assert_eq!(runtime.state.bot("quality-lead").unwrap().name, "Performance Reviews Quarterly Insights");
    runtime.update(|state, _| demo::thread_scene(state));
    runtime.frame(0.0);
    assert!((rect(&runtime, "composer-column")[2] - 600.0).abs() < 1.0);
}
