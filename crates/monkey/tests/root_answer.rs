use std::sync::Arc;

use monkey::{demo, root_answer, state::{EntryView, Link, PartView, State}, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn answer() -> serde_json::Value {
    json!({
        "version": 1, "person_entry_id": "person", "status": "partial",
        "observed_at": "2026-12-21T18:00:00Z", "coverage": ["Some projects were omitted."],
        "sections": [{"kind":"status", "title":"Needs attention",
            "items":[{"text":"An issue is in review.", "refs":["issue:p1:i1"]}]}],
        "sources":[{"ref":"issue:p1:i1", "kind":"issue", "label":"Recorded issue",
            "observed_at":"2026-12-21T18:00:00Z",
            "target":{"kind":"issue","project":"p1","issue":"i1"}}],
        "actions":[{"kind":"open_issue","label":"Open issue","refs":["issue:p1:i1"],
            "target":{"kind":"issue","project":"p1","issue":"i1"}}]
    })
}

#[test]
fn root_card_preserves_earlier_prose_and_only_hides_its_own_fallback() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::proposal_scene(&mut state);
    state.snapshot.asks.clear();
    let thread = state.snapshot.captains.iter_mut().flat_map(|bot| bot.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread").unwrap();
    thread.entries = vec![
        EntryView { id: "earlier".into(), role: "captain".into(),
            parts: vec![PartView::Text("Earlier streamed prose.".into())], ..Default::default() },
        EntryView { id: "final".into(), role: "captain".into(),
            parts: vec![PartView::Text("Fallback summary.".into()),
                PartView::RootAnswer(Box::new(root_answer::parse(&answer()).unwrap()))], ..Default::default() },
    ];
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let shown = runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n");
    assert!(shown.contains("Earlier streamed prose."), "{shown}");
    assert!(shown.contains("An issue is in review."), "{shown}");
    assert!(shown.contains("Partial coverage"), "{shown}");
    assert!(shown.contains("Some projects were omitted."), "{shown}");
    assert!(shown.contains("Recorded issue"), "{shown}");
    assert!(shown.contains("unavailable in the current view"), "{shown}");
    assert!(!shown.contains("Fallback summary."), "{shown}");
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
    runtime.elements().iter().any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn label_of(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key).label.unwrap_or_default()
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n")
}

fn press(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent { key, mods: Mods::default() });
    runtime.frame(0.0);
}

#[test]
fn root_answer_leads_with_finding_keeps_coverage_adjacent_and_discloses_details_from_keyboard() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::proposal_scene(&mut state);
    state.snapshot.asks.clear();
    let thread = state.snapshot.captains.iter_mut().flat_map(|bot| bot.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread").unwrap();
    thread.entries = vec![
        EntryView { id: "answer".into(), role: "captain".into(),
            parts: vec![PartView::RootAnswer(Box::new(root_answer::parse(&answer()).unwrap()))], ..Default::default() },
    ];
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let words = shown(&runtime);
    let finding = words.find("An issue is in review.").expect("finding leads the card");
    let source_label = words.find("Sources: Recorded issue").expect("source label stays close");
    let partial = words.find("Partial coverage").expect("partial coverage is visible");
    let coverage = words.find("Some projects were omitted.").expect("coverage detail is visible");
    let timestamp = words.find("Snapshot · 18:00").expect("one short timestamp is visible");
    assert!(
        finding < source_label && source_label < partial && partial < coverage && coverage < timestamp,
        "finding, source label, partial coverage and short timestamp stay in reading order: {words}"
    );
    assert_eq!(words.matches("18:00").count(), 1, "one short timestamp: {words}");
    for hidden in ["2026-12-21T18:00:00Z", "issue:p1:i1"] {
        assert!(!words.contains(hidden), "raw detail waits in the disclosure: {hidden}: {words}");
    }
    assert!(words.contains("Open issue · unavailable in the current view"), "{words}");
    assert!(!has(&runtime, "root-answer-answer-details"));
    let toggle = element(&runtime, "root-answer-answer-details-toggle");
    assert_eq!(toggle.role, "button");
    assert!(toggle.focusable);
    assert_eq!(toggle.label.as_deref(), Some("Sources & details"));
    assert_eq!(toggle.expanded, Some(false));

    runtime.update(|_, tx| tx.focus("root-answer-answer-details-toggle".to_string(), true));
    runtime.frame(0.0);
    press(&mut runtime, Key::Enter);
    assert!(has(&runtime, "root-answer-answer-details"));
    assert_eq!(label_of(&runtime, "root-answer-answer-details-toggle"), "Hide sources & details");
    assert_eq!(element(&runtime, "root-answer-answer-details-toggle").expanded, Some(true));
    let opened = shown(&runtime);
    for expected in [
        "Snapshot: 2026-12-21T18:00:00Z",
        "Source 1: Recorded issue · issue:p1:i1 · 2026-12-21T18:00:00Z",
        "Needs attention · item 1 sources: issue:p1:i1",
    ] {
        assert!(opened.contains(expected), "missing {expected}: {opened}");
    }
    press(&mut runtime, Key::Text(" ".into()));
    assert!(!has(&runtime, "root-answer-answer-details"));
    assert!(!shown(&runtime).contains("issue:p1:i1"));
    assert_eq!(label_of(&runtime, "root-answer-answer-details-toggle"), "Sources & details");
    assert_eq!(element(&runtime, "root-answer-answer-details-toggle").expanded, Some(false));
}

#[test]
fn root_answer_action_stays_available_and_keyboard_reachable() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::proposal_scene(&mut state);
    state.snapshot.asks.clear();
    let mut issue = demo::issues().into_iter().next().unwrap();
    issue.id = "i1".into();
    issue.project = "p1".into();
    issue.qualified_id = "p1/i1".into();
    state.snapshot.issues.push(issue);
    let thread = state.snapshot.captains.iter_mut().flat_map(|bot| bot.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread").unwrap();
    thread.entries = vec![
        EntryView { id: "answer".into(), role: "captain".into(),
            parts: vec![PartView::RootAnswer(Box::new(root_answer::parse(&answer()).unwrap()))], ..Default::default() },
    ];
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let action = element(&runtime, "root-answer-answer-action-0");
    assert_eq!(action.role, "button");
    assert!(action.focusable);
    assert_eq!(action.label.as_deref(), Some("Open issue"));
    assert_eq!(label_of(&runtime, "root-answer-answer-details-toggle"), "Sources & details");
    runtime.update(|_, tx| tx.focus("root-answer-answer-action-0".to_string(), true));
    runtime.frame(0.0);
    press(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("p1/i1"));
    assert!(runtime.state.issues_open);
}
