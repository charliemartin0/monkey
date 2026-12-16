use std::sync::Arc;

use monkey::{demo, state::{Link, Page, State}, view::view};
use rune::{Env, Runtime};

fn scene() -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_dashboard_fixture_scene(&mut state);
    state.rail_open = false;
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn info(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime.elements().into_iter().find(|element|
        !element.exiting && element.key.as_deref() == Some(key)
    ).unwrap_or_else(|| panic!("{key} is missing"))
}

#[test]
fn titlebar_controls_are_named_and_toggle_independently_on_home_and_thread() {
    let mut runtime = scene();
    assert_eq!(info(&runtime, "titlebar-bots").label.as_deref(), Some("Open bots sidebar"));
    assert_eq!(info(&runtime, "titlebar-bots").expanded, Some(false));
    assert_eq!(info(&runtime, "titlebar-plan").label.as_deref(), Some("Open plan sidebar"));
    runtime.click("titlebar-bots");
    runtime.frame(0.0);
    assert!(runtime.state.rail_open);
    assert_eq!(info(&runtime, "titlebar-bots").label.as_deref(), Some("Close bots sidebar"));
    assert_eq!(info(&runtime, "titlebar-bots").expanded, Some(true));
    runtime.click("titlebar-plan");
    runtime.frame(0.0);
    assert!(runtime.state.plan_open);
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("plan")));
    runtime.update(|state, tx| { demo::thread_scene(state); tx.instant(); });
    runtime.frame(0.0);
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(info(&runtime, "titlebar-bots").label.as_deref(), Some("Close bots sidebar"));
    assert_eq!(info(&runtime, "titlebar-plan").label.as_deref(), Some("Close plan sidebar"));
}

#[test]
fn only_a_plan_with_both_explicit_owners_is_linked_in_its_project() {
    let mut runtime = scene();
    runtime.update(|state, tx| {
        state.snapshot.home.changed_plans = vec![
            monkey::state::PlanGateView {
                project: "fixture-project".into(), plan: "missing".into(), title: "Unowned".into(),
                gate: "open".into(), bot: None, thread: None,
            },
            monkey::state::PlanGateView {
                project: "fixture-project".into(), plan: "owned".into(), title: "Owned".into(),
                gate: "open".into(), bot: Some("quality-lead".into()), thread: Some("worst-thread".into()),
            },
        ];
        tx.instant();
    });
    runtime.frame(0.0);
    assert!(!runtime.elements().iter().any(|element| element.key.as_deref() == Some("work-plan-missing")));
    assert_eq!(info(&runtime, "work-plan-owned").label.as_deref(), Some("Owned — gate open"));
    runtime.click("work-plan-owned");
    runtime.frame(0.0);
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "worst-thread");
}
