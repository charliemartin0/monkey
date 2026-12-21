use std::sync::Arc;

use monkey::state::{BriefingCompletion, BriefingEvidence, ConversationDispatch, ConversationPull, ConversationResult, GroundedBriefing, Link, State};
use monkey::{demo, view::view};
use rune::{Env, Runtime};

fn render(result: Option<Result<GroundedBriefing, String>>) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.briefing = result;
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n")
}

#[test]
fn briefing_shows_snapshot_results_and_recorded_not_current_pr_state() {
    let briefing = GroundedBriefing {
        generated_at: "2026-12-21T10:00:00Z".into(),
        active: vec![ConversationDispatch { id: "active".into(), state: "running".into(), assignment: "Investigate".into(), ..Default::default() }],
        completed: vec![BriefingCompletion {
            dispatch: ConversationDispatch {
                id: "done".into(), state: "settled".into(), assignment: "Repair".into(),
                result: Some(ConversationResult { summary: "Fixed the retry.".into(), ..Default::default() }),
                pull: Some(ConversationPull { url: "https://github.com/a/b/pull/1".into(), number: 1 }),
                ..Default::default()
            },
            issue_title: Some("Retry issue".into()),
            evidence: vec![BriefingEvidence { label: "Run log".into(), available: false }],
        }],
    };
    let words = shown(&render(Some(Ok(briefing))));
    for expected in ["Snapshot: 2026-12-21T10:00:00Z", "Running", "Investigate", "Retry issue", "Fixed the retry.", "Evidence: Run log · unavailable", "Recorded draft #1"] {
        assert!(words.contains(expected), "missing {expected}: {words}");
    }
    assert!(!words.contains("Checks passed"));
}

#[test]
fn briefing_loading_and_failure_are_not_presented_as_empty_success() {
    assert!(shown(&render(None)).contains("Loading work update"));
    let words = shown(&render(Some(Err("Briefing unavailable".into()))));
    assert!(words.contains("Briefing unavailable"));
    assert!(!words.contains("No active or settled dispatches"));
}

#[test]
fn briefing_evidence_opens_the_existing_detail_pane() {
    use monkey::evidence::{EvidenceBody, EvidenceItem, EvidenceKind};
    let briefing = GroundedBriefing {
        generated_at: "2026-12-21T10:00:00Z".into(),
        active: vec![],
        completed: vec![BriefingCompletion {
            dispatch: ConversationDispatch {
                id: "done".into(), state: "settled".into(), assignment: "Repair".into(),
                result: Some(ConversationResult {
                    summary: "Fixed.".into(),
                    evidence: vec![EvidenceItem {
                        index: 0, kind: EvidenceKind::Note, label: "Note".into(),
                        size: None, body: EvidenceBody::Inline("Observed evidence".into()),
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            },
            issue_title: None,
            evidence: vec![BriefingEvidence { label: "Note".into(), available: true }],
        }],
    };
    let mut runtime = render(Some(Ok(briefing)));
    runtime.click("briefing-evidence-done");
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Observed evidence"));
    assert!(runtime.state.dispatch_diff.is_some());
}
