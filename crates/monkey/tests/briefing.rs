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
    let mut runtime = render(Some(Ok(briefing)));
    assert!(shown(&runtime).contains("Checks unknown"));
    runtime.click("home-result-completion-done-toggle");
    runtime.frame(0.0);
    let words = shown(&runtime);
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
    runtime.click("home-result-completion-done-toggle");
    runtime.frame(0.0);
    runtime.click("home-result-evidence-done");
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Observed evidence"));
    assert!(runtime.state.dispatch_diff.is_some());
}

#[test]
fn results_limit_rows_and_expand_the_full_list_without_inventing_checks() {
    let completed = (0..4).map(|i| BriefingCompletion {
        dispatch: ConversationDispatch {
            id: format!("work-{i}"),
            assignment: format!("Result {i}"),
            state: "settled".into(),
            pull: Some(ConversationPull { url: format!("https://github.com/a/b/pull/{i}"), number: i }),
            ..Default::default()
        },
        issue_title: None,
        evidence: Vec::new(),
    }).collect();
    let mut runtime = render(Some(Ok(GroundedBriefing {
        generated_at: "now".into(), active: Vec::new(), completed,
    })));
    let words = shown(&runtime);
    assert!(words.contains("Result 0"));
    assert!(words.contains("Result 2"));
    assert!(!words.contains("Result 3"));
    assert!(words.contains("Checks unknown"));
    runtime.click("results-view-all");
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Result 3"));
    runtime.click("results-view-all");
    runtime.frame(0.0);
    assert!(!shown(&runtime).contains("Result 3"));
}

#[test]
fn result_displays_failed_checks_without_a_success_count() {
    use monkey::state::{HomePullStatus, PullChecksView, PullVerdict};
    let url = "https://github.com/a/b/pull/1";
    let briefing = GroundedBriefing {
        generated_at: "now".into(), active: Vec::new(),
        completed: vec![BriefingCompletion {
            dispatch: ConversationDispatch {
                id: "done".into(), state: "settled".into(), assignment: "Repair".into(),
                pull: Some(ConversationPull { url: url.into(), number: 1 }),
                ..Default::default()
            },
            issue_title: None, evidence: Vec::new(),
        }],
    };
    let mut runtime = render(Some(Ok(briefing)));
    runtime.update(|state, _| {
        state.home_pulls.insert(url.into(), HomePullStatus {
            url: url.into(),
            checks: Some(PullChecksView {
                repo: "a/b".into(), number: 1, verdict: PullVerdict::Failing,
                total: 6, failing: Vec::new(), pending: Vec::new(),
            }),
            ..Default::default()
        });
    });
    runtime.frame(0.0);
    let words = shown(&runtime);
    assert!(words.contains("Recorded draft #1 · Checks failed"));
    assert!(!words.contains("6 checks"));
}
