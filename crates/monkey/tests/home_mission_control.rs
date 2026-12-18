//! Home as mission control: asks answered in place, live work mirrored from `works[]`,
//! settled dispatches with their landing choices, attention from real data, resumable
//! conversations and honest empty states — all headless against fixture scenes.

use std::sync::Arc;

use monkey::state::{
    AskResolution, ConversationDispatch, ConversationResult, LandingKind, LandingRefusal, Link,
    LiveReply, LiveToolView, ProposalState, State, ThreadBrief, ThreadLive, TurnState, WorkLive,
};
use monkey::{demo, theme};
use rune::{Env, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State), rail_open: bool) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
    setup(&mut state);
    state.rail_open = rail_open;
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn drawn(runtime: &Runtime<State>, key: &str) -> bool {
    runtime
        .elements()
        .into_iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn labels(runtime: &Runtime<State>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.label)
        .collect()
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
        runtime.frame(0.05);
    }
}

fn ink(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .text_color
        .map(|color| color.hex().to_lowercase())
        .unwrap_or_default()
}

fn top(runtime: &Runtime<State>, key: &str) -> f32 {
    element(runtime, key).rect[1]
}

#[test]
fn home_is_a_person_inbox_with_attention_asks_compact_live_rows_and_landing_choices() {
    let runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    let text = shown(&runtime);
    for caption in ["Attention", "Inbox", "Active work", "Landing"] {
        assert!(text.contains(caption), "caption {caption} is drawn: {text}");
    }
    assert!(
        top(&runtime, "home-section-attention") < top(&runtime, "home-section-inbox")
            && top(&runtime, "home-section-inbox") < top(&runtime, "home-section-active")
            && top(&runtime, "home-section-active") < top(&runtime, "home-section-landing"),
        "the person inbox reads top to bottom: attention, inbox, active work, landing"
    );
    for dropped in ["Recent dispatches", "Projects", "Conversations"] {
        assert!(!text.contains(dropped), "Home no longer lists {dropped}: {text}");
    }
    for dropped in ["home-section-projects", "home-section-conversations"] {
        assert!(!drawn(&runtime, dropped));
    }

    assert_eq!(element(&runtime, "home-title").text.as_deref(), Some("Monkey"));
    assert_eq!(element(&runtime, "home-title").text_color, Some(theme::text()));
    assert!(text.contains("Two asks are waiting, a dispatch is running, and one run failed to start."));
    let root = element(&runtime, "home-root-conversation");
    assert_eq!(root.label.as_deref(), Some("Open root conversation"));

    // Attention: open asks, the failed dispatch, and the engine's own status.
    assert!(drawn(&runtime, "home-attention-ask-mission-check"));
    assert!(drawn(&runtime, "home-attention-ask-ask-prop-1"));
    assert!(drawn(&runtime, "home-attention-failed-d-failed"));
    assert_eq!(text.matches("The engine exited before the work began.").count(), 1, "the failure lives in Attention");
    assert!(ink(&runtime, "home-attention-failed-d-failed-state").starts_with("#e5484d"));
    assert_eq!(element(&runtime, "home-attention-engine-label").text.as_deref(), Some("omp · Check failed"));
    assert_eq!(element(&runtime, "home-attention-engine-detail").text.as_deref(), Some("omp 19.6.1 was not found on PATH"));
    assert!(ink(&runtime, "home-attention-engine-state").starts_with("#e5484d"));

    // Inbox: the open ask, the proposal as one ask, and the decided ask kept muted.
    assert!(drawn(&runtime, "ask-mission-check"));
    assert!(drawn(&runtime, "ask-mission-check-opt-0"));
    assert!(drawn(&runtime, "ask-mission-check-opt-1"));
    assert!(drawn(&runtime, "proposal-prop-1"));
    assert_eq!(element(&runtime, "proposal-prop-1-name").text.as_deref(), Some("Release helper"));
    assert!(drawn(&runtime, "proposal-prop-1-accept"));
    assert!(drawn(&runtime, "proposal-prop-1-decline"));
    assert_eq!(
        runtime
            .elements()
            .into_iter()
            .filter(|element| !element.exiting && element.key.as_deref() == Some("proposal-prop-1"))
            .count(),
        1,
        "a proposal in needs.asks and needs.proposals is drawn once"
    );
    assert_eq!(element(&runtime, "ask-mission-decided-resolution").text.as_deref(), Some("“Leave it” · 14:14"));
    assert!(ink(&runtime, "ask-mission-decided-resolution").starts_with("#a29d8f"));
    assert_eq!(element(&runtime, "ask-mission-decided-question").text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "ask-mission-decided-opt-0"), "decided asks have no verbs");
    assert_eq!(element(&runtime, "ask-mission-check-question").text_color, Some(theme::text()));
    assert_eq!(element(&runtime, "ask-mission-check-detail").text.as_deref(), Some("checks / release · pnpm test"));

    // Active work is a compact live status row only: no mirrored thinking, text or tools.
    assert!(drawn(&runtime, "home-work-worst-thread-turn"));
    let turn_row = element(&runtime, "home-work-worst-thread-turn");
    assert!(turn_row.rect[3] <= 28.0, "a live row is one compact line: {:?}", turn_row.rect);
    assert_eq!(element(&runtime, "home-work-worst-thread-turn-project").text.as_deref(), Some("monkey"));
    let turn_state = element(&runtime, "home-work-worst-thread-turn-state");
    assert_eq!(turn_state.text.as_deref(), Some("working"));
    assert_eq!(turn_state.text_color, Some(theme::muted()));
    assert!(drawn(&runtime, "home-work-worst-thread-turn-open"));
    for detail in [
        "home-work-worst-thread-turn-thinking-header",
        "home-work-worst-thread-turn-thinking-text",
        "home-work-worst-thread-turn-text",
        "home-work-worst-thread-turn-tools-counts",
        "home-work-worst-thread-turn-snapshot",
    ] {
        assert!(!drawn(&runtime, detail), "{detail} is not on Home");
    }
    assert!(!text.contains("Reading the queue worker and retry policy before I summarize the throughput run."));
    assert!(!text.contains("Thinking · "));
    assert!(!text.contains("bash × 1"));
    assert!(drawn(&runtime, "home-work-d-active"));
    let dispatch_state = element(&runtime, "home-work-d-active-state");
    assert_eq!(dispatch_state.text.as_deref(), Some("working"));
    assert_eq!(dispatch_state.text_color, Some(theme::muted()));
    assert_eq!(element(&runtime, "home-work-d-active-project").text.as_deref(), Some("monkey"));
    for detail in [
        "home-work-d-active-progress-tools-header",
        "home-work-d-active-progress-tools-counts",
        "home-work-d-active-progress-tool-0",
        "home-work-d-active-text",
        "home-work-d-active-snapshot",
    ] {
        assert!(!drawn(&runtime, detail), "{detail} is not on Home");
    }
    assert!(!text.contains("Reading crates/queue/src/retry.rs and the worker."));
    assert!(!text.contains("pub fn retry_limit()"));

    // Landing: only settled work still waiting on the person's apply or draft choice.
    let settled = element(&runtime, "home-dispatch-d-settled-summary");
    assert_eq!(settled.text.as_deref(), Some("Reviewed the queue worker and updated the retry policy."));
    assert_eq!(settled.text_color, Some(theme::text()));
    assert!(drawn(&runtime, "home-dispatch-d-settled-apply"));
    assert!(drawn(&runtime, "home-dispatch-d-settled-draft"));
    assert!(!drawn(&runtime, "home-dispatch-d-settled-changed"), "the card is a decision, not a result log");
    assert!(!drawn(&runtime, "home-dispatch-d-settled-findings"));
    assert!(!text.contains("Retries now use bounded jitter."));
    assert!(!drawn(&runtime, "home-dispatch-d-failed"));
    assert!(!drawn(&runtime, "home-dispatch-d-failed-apply"));
    assert!(!drawn(&runtime, "home-dispatch-d-failed-draft"));
    assert!(!drawn(&runtime, "home-dispatch-d-landed"), "a fully landed record drops out of Home");
    assert!(!drawn(&runtime, "home-dispatch-d-landed-applied"));
    assert!(!drawn(&runtime, "home-dispatch-d-landed-draft-line"));
    assert!(!text.contains("Summarized the soak run and opened a draft."));
    assert!(!text.contains("fixture-issue · #7"));
    assert!(!text.contains("github.com"), "a draft is its number, never the URL");
    let empty_labels = labels(&runtime);
    assert!(
        empty_labels.iter().all(|label| {
            let lower = label.to_lowercase();
            !lower.contains("merge") && !lower.contains("ready") && !lower.contains("approve")
        }),
        "no merge, ready or approve choice is offered: {empty_labels:?}"
    );

    // Projects and Conversations are not person items on Home; the Work page still owns them.
    assert!(!text.contains("Fix the build"));
    assert!(!text.contains("Bound the retry backoff"));
    assert!(!drawn(&runtime, "work-issue-fixture-issue"));
    assert!(!drawn(&runtime, "work-thread-worst-thread"));
    assert!(!drawn(&runtime, "work-thread-py-thread"));
    assert!(!drawn(&runtime, "work-thread-monkey-thread"));
}

#[test]
fn home_asks_answer_inline_and_keep_their_decided_state_muted() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    click(&mut runtime, "ask-mission-check-opt-0");
    let resolved = element(&runtime, "ask-mission-check-resolution");
    assert!(resolved.text.as_deref().is_some_and(|line| line.starts_with("“Investigate”")), "{:?}", resolved.text);
    assert_eq!(resolved.text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "ask-mission-check-opt-0"), "the verbs gave way to the record");
    assert!(matches!(
        &runtime.state.snapshot.asks.iter().find(|ask| ask.id == "mission-check").unwrap().resolution,
        AskResolution::Answered { answer, .. } if answer == "Investigate"
    ));

    click(&mut runtime, "proposal-prop-1-accept");
    settle(&mut runtime);
    let record = element(&runtime, "proposal-prop-1-record");
    assert_eq!(record.text.as_deref(), Some("Accepted · 10:14"));
    assert_eq!(record.text_color, Some(theme::muted()));
    assert_eq!(element(&runtime, "proposal-prop-1-name").text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "proposal-prop-1-accept"));
    assert_eq!(
        runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "ask-prop-1")
            .and_then(|ask| ask.proposal.as_ref())
            .map(|proposal| proposal.state),
        Some(ProposalState::Accepted)
    );

    let mut declined = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    click(&mut declined, "proposal-prop-1-decline");
    settle(&mut declined);
    let record = element(&declined, "proposal-prop-1-record");
    assert_eq!(record.text.as_deref(), Some("Declined · 10:14"));
    assert_eq!(record.text_color, Some(theme::muted()));
    assert_ne!(record.text_color, Some(theme::danger()));
    assert!(!drawn(&declined, "home-attention-ask-ask-prop-1"), "a decided proposal leaves the attention list");
}

#[test]
fn a_refused_answer_shows_the_daemons_words_under_the_ask() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    let error = "POST /asks/ask-mission-check/answer: connection reset";
    runtime.update(|state, tx| {
        state.error = Some(error.into());
        state.error_of_command = true;
        state.ask_failures.insert("mission-check".into(), error.into());
        tx.instant();
    });
    runtime.frame(0.05);
    let inline = element(&runtime, "home-ask-mission-check-error");
    assert_eq!(inline.text.as_deref(), Some(error));
    assert_eq!(inline.text_color, Some(theme::danger()));
    assert!(!drawn(&runtime, "header-error"), "the refusal is said once, under its ask");
    assert!(drawn(&runtime, "ask-mission-check-opt-0"), "nothing was recorded, so the verbs stay");
    assert!(!drawn(&runtime, "ask-mission-check-resolution"));
    click(&mut runtime, "home-ask-mission-check-dismiss");
    assert!(!drawn(&runtime, "home-ask-mission-check-error"));
    assert!(runtime.state.error.is_none());
    assert!(runtime.state.ask_failures.is_empty());
}

#[test]
fn landing_choices_follow_the_records_state_and_show_typed_errors() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    assert!(drawn(&runtime, "home-dispatch-d-settled-apply"));
    assert!(drawn(&runtime, "home-dispatch-d-settled-draft"));

    runtime.update(|state, tx| {
        state.record_landing(
            "d-settled",
            LandingKind::Apply,
            Err(LandingRefusal {
                status: 409,
                error: "the project has uncommitted changes outside this dispatch".into(),
            }),
        );
        tx.instant();
    });
    runtime.frame(0.05);
    let refusal = element(&runtime, "home-dispatch-d-settled-apply-refused");
    assert!(refusal.text.as_deref().is_some_and(|line| line.contains("uncommitted changes")), "{:?}", refusal.text);
    assert!(drawn(&runtime, "home-dispatch-d-settled-apply"), "the action is the retry");
    assert!(drawn(&runtime, "home-dispatch-d-settled-draft"));

    runtime.update(|state, tx| {
        state.record_landing(
            "d-settled",
            LandingKind::Apply,
            Ok(ConversationDispatch {
                id: "d-settled".into(),
                state: "settled".into(),
                applied: true,
                ..ConversationDispatch::default()
            }),
        );
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(element(&runtime, "home-dispatch-d-settled-applied").text.as_deref(), Some("Applied"));
    assert!(!drawn(&runtime, "home-dispatch-d-settled-apply"));
    assert!(drawn(&runtime, "home-dispatch-d-settled-draft"), "apply and draft are independent");
    assert!(drawn(&runtime, "home-dispatch-d-settled-summary"), "the result survives the landing answer");

    runtime.update(|state, tx| {
        state.record_landing(
            "d-settled",
            LandingKind::Draft,
            Err(LandingRefusal {
                status: 409,
                error: "cannot push feat/queue: permission denied".into(),
            }),
        );
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(
        element(&runtime, "home-dispatch-d-settled-pull-refused").text.as_deref(),
        Some("cannot push feat/queue: permission denied")
    );
    assert!(drawn(&runtime, "home-dispatch-d-settled-draft"));

    runtime.update(|state, tx| {
        let settled = state
            .snapshot
            .home
            .changed_dispatches
            .iter_mut()
            .find(|dispatch| dispatch.id == "d-settled")
            .unwrap();
        settled.state = "running".into();
        tx.instant();
    });
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "home-dispatch-d-settled-apply"), "a running record cannot land");
    assert!(!drawn(&runtime, "home-dispatch-d-settled-draft"));
    assert!(drawn(&runtime, "home-work-d-settled"), "the running record joins active work");
}

#[test]
fn landing_section_drops_a_dispatch_once_both_choices_are_done() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    assert!(drawn(&runtime, "home-dispatch-d-settled"));
    runtime.update(|state, tx| {
        state.record_landing(
            "d-settled",
            LandingKind::Apply,
            Ok(ConversationDispatch {
                id: "d-settled".into(),
                state: "settled".into(),
                applied: true,
                pull: Some(monkey::state::ConversationPull {
                    url: "https://github.com/example/monkey/pull/8".into(),
                    number: 8,
                }),
                result: Some(ConversationResult {
                    summary: "Reviewed the queue worker and updated the retry policy.".into(),
                    ..ConversationResult::default()
                }),
                ..ConversationDispatch::default()
            }),
        );
        tx.instant();
    });
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "home-dispatch-d-settled"), "fully landed work leaves Home");
    assert_eq!(element(&runtime, "home-landing-empty").text.as_deref(), Some("Nothing waiting to land."));
    assert!(!shown(&runtime).contains("github.com"), "a draft is its number, never the URL");
}

#[test]
fn home_active_work_mirrors_works_as_compact_rows_and_settles_without_duplicates() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    assert_eq!(
        runtime.state.home_active_work().iter().filter(|work| work.work.as_deref() == Some("d-active")).count(),
        1,
        "a running dispatch with a live work row and a record is listed once"
    );
    assert!(drawn(&runtime, "home-work-worst-thread-turn"));
    assert_eq!(element(&runtime, "home-work-worst-thread-turn-state").text.as_deref(), Some("working"));
    assert!(!drawn(&runtime, "home-work-worst-thread-turn-thinking-header"), "thinking detail stays off Home");
    assert!(!drawn(&runtime, "home-work-worst-thread-turn-tools-counts"), "tool detail stays off Home");
    assert!(drawn(&runtime, "home-work-d-active"));
    assert_eq!(element(&runtime, "home-work-d-active-state").text.as_deref(), Some("working"));
    assert!(!drawn(&runtime, "home-work-d-active-progress-tools-header"), "tool detail stays off Home");
    assert!(!drawn(&runtime, "home-dispatch-d-active"), "the running record is not repeated in landing");

    // Settle the dispatch: the live row leaves and the landing choice takes its place once.
    runtime.update(|state, tx| {
        let settled = state
            .snapshot
            .home
            .changed_dispatches
            .iter_mut()
            .find(|dispatch| dispatch.id == "d-active")
            .unwrap();
        settled.state = "settled".into();
        settled.result = Some(ConversationResult {
            summary: "Reviewed the retry path.".into(),
            ..ConversationResult::default()
        });
        state.snapshot.apply_live(&LiveReply {
            threads: vec![ThreadLive {
                thread: "monkey-thread".into(),
                status: TurnState::Idle,
                works: Vec::new(),
                ..ThreadLive::default()
            }],
            ..LiveReply::default()
        });
        tx.instant();
    });
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "home-work-d-active"), "the live row is gone");
    assert!(drawn(&runtime, "home-dispatch-d-active"), "the settled record returns");
    assert_eq!(shown(&runtime).matches("Reviewed the retry path.").count(), 1, "once, not twice");
    assert!(drawn(&runtime, "home-dispatch-d-active-apply"));
    assert!(!runtime.state.home_active_work().iter().any(|work| work.work.as_deref() == Some("d-active")));
}

#[test]
fn snapshot_live_apply_mirrors_works_and_drops_settled_ones() {
    let mut snapshot = demo::snapshot();
    snapshot.home_works.clear();
    snapshot.home.threads = vec![ThreadBrief {
        id: "t9".into(),
        bot: "b9".into(),
        bot_kind: monkey::state::BotKind::Specialist,
        project: Some("p1".into()),
        status: TurnState::Working,
        open_asks: 0,
        last_at: String::new(),
        last_text: String::new(),
    }];
    let record = ConversationDispatch {
        id: "d9".into(),
        bot: "b9".into(),
        thread: Some("t9".into()),
        project: "p1".into(),
        assignment: "Review".into(),
        state: "running".into(),
        ..ConversationDispatch::default()
    };
    snapshot.home.changed_dispatches = vec![record.clone()];
    let live = LiveReply {
        threads: vec![ThreadLive {
            thread: "t9".into(),
            status: TurnState::Working,
            works: vec![
                WorkLive {
                    work: None,
                    entry: "m8".into(),
                    thinking: "Weighing the retry path.".into(),
                    text: "Reading the worker.".into(),
                    tools: vec![LiveToolView {
                        call: "c1".into(),
                        name: "read".into(),
                        summary: "retry.rs".into(),
                        tail: vec!["let n = 1;".into()],
                        lines: 4,
                        done: false,
                    }],
                    streaming: true,
                    settled: false,
                    steps: Some(2),
                    last_tool: Some("read".into()),
                    last_activity: None,
                },
                WorkLive {
                    work: Some("d9".into()),
                    entry: "m9".into(),
                    text: "Checking the queue.".into(),
                    streaming: true,
                    settled: false,
                    ..WorkLive::default()
                },
                WorkLive {
                    work: Some("d-done".into()),
                    entry: "m10".into(),
                    text: "Already settled.".into(),
                    streaming: true,
                    settled: true,
                    ..WorkLive::default()
                },
            ],
            dispatches: Some(vec![record.clone()]),
            ..ThreadLive::default()
        }],
        ..LiveReply::default()
    };
    snapshot.apply_live(&live);
    assert_eq!(snapshot.home_works.len(), 2, "the settled work is not collected");
    assert_eq!(snapshot.home_works[0].thinking, "Weighing the retry path.");
    assert_eq!(snapshot.home_works[0].tools[0].name, "read");
    assert_eq!(snapshot.home_works[1].work.as_deref(), Some("d9"));
    assert_eq!(snapshot.home_works[1].dispatch.as_ref().map(|d| d.id.as_str()), Some("d9"));

    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = snapshot;
    let active = state.home_active_work();
    assert_eq!(active.len(), 2, "one conversation turn and one dispatch, no record duplicate");
    assert_eq!(active.iter().filter(|work| work.work.as_deref() == Some("d9")).count(), 1);
    assert!(state.home_settled_dispatches().is_empty());

    state.snapshot.home.changed_dispatches = vec![ConversationDispatch {
        state: "settled".into(),
        result: Some(ConversationResult {
            summary: "Done.".into(),
            ..ConversationResult::default()
        }),
        ..record
    }];
    let idle = LiveReply {
        threads: vec![ThreadLive {
            thread: "t9".into(),
            status: TurnState::Idle,
            works: Vec::new(),
            ..ThreadLive::default()
        }],
        ..LiveReply::default()
    };
    state.snapshot.apply_live(&idle);
    assert!(state.snapshot.home_works.is_empty(), "the idle thread clears its live rows");
    assert!(state.home_active_work().is_empty(), "a terminal record is not active");
    let settled = state.home_settled_dispatches();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].id, "d9");
    assert_eq!(settled[0].state, "settled");
    assert_eq!(settled[0].result.as_ref().unwrap().summary, "Done.");
}

#[test]
fn home_empty_states_are_honest_and_engine_ok_is_not_an_alarm() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_empty_fixture_scene, false);
    let text = shown(&runtime);
    assert!(text.contains("Nothing needs attention."));
    assert!(text.contains("No asks waiting."));
    assert!(text.contains("Nothing is running right now."));
    assert!(text.contains("Nothing waiting to land."));
    assert!(!text.contains("No projects yet."), "Projects left Home; the Work page owns them");
    assert!(!text.contains("No conversations yet."), "Conversations left Home; the rail owns bots");
    assert!(!drawn(&runtime, "home-section-projects"));
    assert!(!drawn(&runtime, "home-section-conversations"));
    assert!(!drawn(&runtime, "home-attention-engine"), "an ok engine is not an attention item");
    assert!(drawn(&runtime, "home-root-conversation"));
    assert!(drawn(&runtime, "composer-field"));

    runtime.update(|state, tx| {
        state.engine = monkey::engine::EngineConfig::from_config(&serde_json::json!({
            "kind": "omp",
            "label": "omp",
            "status": "missing_binary",
            "detail": "omp was not found on PATH",
            "engines": []
        }));
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(element(&runtime, "home-attention-engine-label").text.as_deref(), Some("omp · Not installed"));
    assert_eq!(element(&runtime, "home-attention-engine-detail").text.as_deref(), Some("omp was not found on PATH"));
    assert!(ink(&runtime, "home-attention-engine-state").starts_with("#e5484d"));
}

#[test]
fn home_stays_full_width_and_inside_the_window_from_1280_to_1920() {
    for (width, height, rail_open) in [
        (1280.0, 900.0, false),
        (1280.0, 900.0, true),
        (1440.0, 900.0, false),
        (1440.0, 900.0, true),
        (1920.0, 1200.0, false),
        (1920.0, 1200.0, true),
    ] {
        let runtime = scene((width, height), demo::home_mission_fixture_scene, rail_open);
        let left = if rail_open { theme::RAIL_W } else { 0.0 } + theme::MARGIN;
        let available = width - if rail_open { theme::RAIL_W } else { 0.0 } - 2.0 * theme::MARGIN;
        for key in [
            "home-section-attention",
            "home-section-inbox",
            "home-section-active",
            "home-section-landing",
            "composer-field",
        ] {
            let rect = element(&runtime, key).rect;
            assert!(
                rect[2] > available - 60.0,
                "{key} uses the dashboard width at {width} (rail {rail_open}): {rect:?} vs {available}"
            );
            assert!(
                rect[0] >= left - 1.0 && rect[0] + rect[2] <= width + 1.0,
                "{key} stays inside the window at {width} (rail {rail_open}): {rect:?}"
            );
        }
        let root = element(&runtime, "home-root-conversation").rect;
        assert!(root[0] + root[2] <= width + 1.0);
    }
}
