use std::sync::Arc;

use monkey::{demo, root_answer, state::{EntryView, Link, PartView, State}, view::view};
use rune::{Env, Runtime};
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
