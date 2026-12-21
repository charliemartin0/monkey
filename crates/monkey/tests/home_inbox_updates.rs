use std::sync::Arc;

use monkey::demo;
use monkey::state::{AskResolution, BotInboxRow, BotInboxView, Link, State};
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

fn row(ask: &monkey::state::AskView) -> BotInboxRow {
    BotInboxRow {
        bot: ask.captain.clone(),
        thread: ask.thread.clone(),
        project: None,
        audience: "person".into(),
        actionable: true,
        ask: ask.clone(),
    }
}

fn scene(size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
    demo::home_inbox_cards_fixture(&mut state);
    if let Some(ask) = state.snapshot.asks.iter_mut().find(|ask| ask.id == "mission-free") {
        ask.captain = "monkey".into();
    }
    let asks = state
        .snapshot
        .asks
        .iter()
        .filter(|ask| matches!(ask.resolution, AskResolution::Open))
        .map(row)
        .collect();
    state.bot_inbox = Some((
        "monkey".into(),
        Some(Ok(BotInboxView {
            bot: "monkey".into(),
            kind: "root".into(),
            asks,
            completions: Vec::new(),
        })),
    ));
    state.home_decision_initialized = true;
    state.home_decision = Some(("monkey".into(), "mission-free".into()));
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

fn element(runtime: &Runtime<State>, key: &str) -> ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn key(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
}

#[test]
fn incoming_authoritative_row_preserves_the_active_draft_focus_scroll_and_identity() {
    let mut runtime = scene((1080.0, 320.0));
    runtime.update(|_, tx| tx.scroll_to_y("mission-home-scroll", 100.0));
    for _ in 0..60 {
        runtime.frame(1.0 / 60.0);
    }
    runtime.update(|_, tx| tx.focus("ask-mission-free-answer", true));
    runtime.frame(0.0);
    for ch in "Hold at three".chars() {
        key(&mut runtime, Key::Text(ch.to_string()));
    }
    assert!(element(&runtime, "ask-mission-free-answer").focused);
    assert_eq!(
        runtime.state.home_ask_drafts["mission-free"].text,
        "Hold at three"
    );
    let before = element(&runtime, "home-column").scrolled[1];
    assert!(before > 0.0, "the draft is reached by scrolling: {before}");

    let mut incoming = runtime
        .state
        .snapshot
        .asks
        .iter()
        .find(|ask| ask.id == "mission-free")
        .unwrap()
        .clone();
    incoming.id = "new-authoritative-ask".into();
    incoming.question = "Should the next deployment wait for the soak test?".into();
    runtime.update(|state, _| {
        let inbox = state
            .bot_inbox
            .as_mut()
            .unwrap()
            .1
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap();
        inbox.asks.push(row(&incoming));
    });
    runtime.frame(0.0);
    runtime.frame(0.0);

    element(&runtime, "home-decision-monkey-new-authoritative-ask");
    assert_eq!(
        runtime.state.home_decision.as_ref(),
        Some(&("monkey".into(), "mission-free".into()))
    );
    assert!(element(&runtime, "ask-mission-free-answer").focused);
    assert_eq!(
        runtime.state.home_ask_drafts["mission-free"].text,
        "Hold at three"
    );
    let after = element(&runtime, "home-column").scrolled[1];
    assert!(
        (after - before).abs() < 1.0,
        "scroll changed from {before} to {after}"
    );
    key(&mut runtime, Key::Text("!".into()));
    assert_eq!(
        runtime.state.home_ask_drafts["mission-free"].text,
        "Hold at three!"
    );
}

#[test]
fn incoming_question_does_not_expand_after_an_initial_empty_selection() {
    let mut runtime = scene((1080.0, 700.0));
    runtime.update(|state, _| {
        state.home_decision = None;
        state.home_decision_initialized = true;
    });
    runtime.frame(0.0);
    let mut incoming = runtime.state.snapshot.asks.iter()
        .find(|ask| ask.id == "mission-free").unwrap().clone();
    incoming.id = "late-question".into();
    runtime.update(|state, _| {
        state.bot_inbox.as_mut().unwrap().1.as_mut().unwrap()
            .as_mut().unwrap().asks.push(row(&incoming));
    });
    runtime.frame(0.0);
    element(&runtime, "home-decision-monkey-late-question");
    assert!(!runtime.elements().iter().any(|item|
        !item.exiting && item.key.as_deref() == Some("ask-late-question")));
    assert!(runtime.state.home_decision.is_none());
}

#[test]
fn narrow_home_wraps_options_and_scrolls_the_final_action_into_view() {
    let mut runtime = scene((560.0, 420.0));
    let options = vec![
        "Run the complete verification suite".to_string(),
        "Wait for the scheduled maintenance window".to_string(),
        "Continue after the deployment review".to_string(),
    ];
    runtime.update(|state, _| {
        let ask = state
            .snapshot
            .asks
            .iter_mut()
            .find(|ask| ask.id == "mission-check")
            .unwrap();
        ask.options = options.clone();
        let inbox = state
            .bot_inbox
            .as_mut()
            .unwrap()
            .1
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap();
        inbox
            .asks
            .iter_mut()
            .find(|item| item.ask.id == "mission-check")
            .unwrap()
            .ask
            .options = options.clone();
        state.home_decision = Some(("monkey".into(), "mission-check".into()));
    });
    runtime.frame(0.0);
    runtime.frame(0.0);
    let first = element(&runtime, "ask-mission-check-opt-0").rect;
    let last = element(&runtime, "ask-mission-check-opt-2").rect;
    assert!(
        last[1] > first[1],
        "options wrap to another line: {first:?}, {last:?}"
    );

    runtime.update(|_, tx| tx.scroll_into_view("ask-mission-check-decline"));
    runtime.frame(0.0);
    runtime.frame(0.0);
    let viewport = element(&runtime, "mission-home-scroll").rect;
    let final_action = element(&runtime, "ask-mission-check-decline").rect;
    assert!(
        final_action[0] >= viewport[0] - 1.0
            && final_action[0] + final_action[2] <= viewport[0] + viewport[2] + 1.0,
        "final action stays within the narrow viewport: {final_action:?} vs {viewport:?}"
    );
    assert!(
        final_action[1] >= viewport[1] - 1.0
            && final_action[1] + final_action[3] <= viewport[1] + viewport[3] + 1.0,
        "final action is reachable by scrolling: {final_action:?} vs {viewport:?}"
    );
    assert!(element(&runtime, "ask-mission-check-decline").focusable);
}
