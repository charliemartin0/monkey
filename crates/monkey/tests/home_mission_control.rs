//! Home as the person's inbox and completed-work list: Inbox cards unchanged, Landing a
//! visual list of recently completed issues with linked-PR status or an honest landed
//! state, no Attention / Active work sections and no root-conversation door — all headless
//! against fixture scenes.

use std::sync::Arc;

use monkey::state::{
    AskResolution, Link, LiveReply, LiveToolView, ProposalState, State, ThreadBrief, ThreadLive,
    TurnState, WorkLive,
};
use monkey::{demo, theme};
use rune::{Env, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State), rail_open: bool) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
    setup(&mut state);
    let asks = state.snapshot.asks.iter()
        .filter(|ask| matches!(ask.resolution, AskResolution::Open))
        .map(|ask| monkey::state::BotInboxRow {
            bot: ask.captain.clone(),
            thread: ask.thread.clone(),
            project: None,
            audience: "person".into(),
            actionable: true,
            ask: ask.clone(),
        }).collect();
    state.bot_inbox = Some(("monkey".into(), Some(Ok(monkey::state::BotInboxView {
        bot: "monkey".into(), kind: "root".into(), asks, completions: Vec::new(),
    }))));
    state.home_decision_initialized = true;
    state.home_decision = Some(("monkey".into(), "mission-check".into()));
    state.rail_open = rail_open;
    state.landing_history_open = true;
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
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
fn home_is_a_person_inbox_and_recently_completed_landing_list() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    let text = shown(&runtime);
    for caption in ["Needs you", "Landing"] {
        assert!(text.contains(caption), "caption {caption} is drawn: {text}");
    }
    for dropped in ["Attention", "Active work", "Recent dispatches", "Projects", "Conversations"] {
        assert!(!text.contains(dropped), "Home no longer draws {dropped}: {text}");
    }
    for dropped in [
        "home-section-attention",
        "home-section-active",
        "home-section-projects",
        "home-section-conversations",
    ] {
        assert!(!drawn(&runtime, dropped), "{dropped} is not drawn");
    }
    assert!(
        top(&runtime, "home-section-inbox") < top(&runtime, "home-section-landing"),
        "the person inbox reads before the completed list"
    );

    assert_eq!(element(&runtime, "home-title").text.as_deref(), Some("Monkey"));
    assert_eq!(element(&runtime, "home-title").text_color, Some(theme::text()));
    let caption = element(&runtime, "home-caption-inbox");
    assert_eq!(
        caption.text_style.as_ref().map(|style| (style.size, style.weight)),
        Some((18.0, 600.0)),
        "section names carry the 18 pt hierarchy"
    );
    assert_eq!(caption.text_color, Some(theme::text()));
    assert_eq!(
        element(&runtime, "home-welcome").text.as_deref(),
        Some("Two asks are waiting, a dispatch is running, and one run failed to start.")
    );
    assert!(!text.contains("Your space to review what needs you."));
    assert!(
        !drawn(&runtime, "home-root-conversation")
            && !text.contains("Open root conversation"),
        "Home no longer carries a root-conversation door"
    );

    // Attention is gone: open asks live only in the Inbox, failures and engine trouble are
    // not repeated in a second band.
    assert!(!drawn(&runtime, "home-attention-ask-mission-check"));
    assert!(!drawn(&runtime, "home-attention-failed-d-failed"));
    assert!(!drawn(&runtime, "home-attention-engine"));
    assert!(!text.contains("The engine exited before the work began."));
    assert!(!text.contains("omp 19.6.1 was not found on PATH"));

    // Inbox: the open ask, the proposal as one ask, and the decided ask kept muted.
    assert!(drawn(&runtime, "ask-mission-check"));
    assert!(drawn(&runtime, "ask-mission-check-opt-0"));
    assert!(drawn(&runtime, "ask-mission-check-opt-1"));
    click(&mut runtime, "home-decision-monkey-ask-prop-1");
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
    click(&mut runtime, "home-history-toggle");
    assert_eq!(element(&runtime, "ask-mission-decided-resolution").text.as_deref(), Some("“Leave it” · 14:14"));
    assert!(ink(&runtime, "ask-mission-decided-resolution").starts_with(&theme::muted().hex()[..7]));
    assert_eq!(element(&runtime, "ask-mission-decided-question").text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "ask-mission-decided-opt-0"), "decided asks have no verbs");
    click(&mut runtime, "home-decision-monkey-mission-check");
    assert_eq!(element(&runtime, "ask-mission-check-question").text_color, Some(theme::text()));
    assert_eq!(element(&runtime, "ask-mission-check-detail").text.as_deref(), Some("checks / release · pnpm test"));

    // Active work and landing actions are gone from Home.
    for dropped in [
        "home-work-worst-thread-turn",
        "home-work-d-active",
        "home-dispatch-d-settled",
        "home-dispatch-d-settled-apply",
        "home-dispatch-d-settled-draft",
        "home-dispatch-d-failed",
        "home-dispatch-d-landed",
    ] {
        assert!(!drawn(&runtime, dropped), "{dropped} is not on Home");
    }
    assert!(!text.contains("Reviewed the queue worker and updated the retry policy."));
    assert!(!text.contains("Summarized the soak run and opened a draft."));
    assert!(!text.contains("fixture-issue · #7"));

    // Landing: the daemon's recently_completed rows in its own order, one visual row each.
    assert!(drawn(&runtime, "home-landing-list"));
    let order = [
        "fixture-done-7f3a",
        "fixture-done-b2c4",
        "fixture-done-c9d1",
        "fixture-done-d4e5",
    ];
    let tops: Vec<f32> = order
        .iter()
        .map(|id| top(&runtime, &format!("home-completed-{id}")))
        .collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "completed rows keep the daemon's order: {tops:?}"
    );
    for id in order {
        let glyph = element(&runtime, &format!("home-completed-{id}-glyph"));
        assert_eq!([glyph.rect[2], glyph.rect[3]], [12.0, 12.0], "{id} carries a 12pt done glyph");
    }

    // Row 1: linked PR #84, draft, failing checks in danger ink.
    assert_eq!(element(&runtime, "home-completed-fixture-done-7f3a-short").text.as_deref(), Some("7F3A"));
    let title = element(&runtime, "home-completed-fixture-done-7f3a-title");
    assert_eq!(title.text.as_deref(), Some("Bound the retry backoff and document the cap"));
    assert_eq!(title.text_color, Some(theme::text()));
    assert!(title.wrap && !title.truncate);
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-7f3a-meta").text.as_deref(),
        Some("monkey · Performance Reviews Quarterly Insights")
    );
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-7f3a-meta").text_color,
        Some(theme::muted())
    );
    let pr = element(&runtime, "home-completed-fixture-done-7f3a-pr");
    assert_eq!(pr.role, "button");
    assert_eq!(pr.label.as_deref(), Some("Open pull request charliemartin0/monkey#84"));
    assert!(pr.focusable);
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-7f3a-pr-number").text.as_deref(),
        Some("charliemartin0/monkey#84")
    );
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-7f3a-pr-state").text.as_deref(),
        Some("Draft")
    );
    let verdict = element(&runtime, "home-completed-fixture-done-7f3a-pr-verdict");
    assert_eq!(verdict.text.as_deref(), Some("Failing · 1 of 6 checks"));
    assert!(ink(&runtime, "home-completed-fixture-done-7f3a-pr-verdict").starts_with(&theme::danger().hex()[..7]));
    let verdict_glyph = element(&runtime, "home-completed-fixture-done-7f3a-pr-glyph");
    assert_eq!([verdict_glyph.rect[2], verdict_glyph.rect[3]], [10.0, 10.0]);

    // Row 2: no linked PR, a tied settled dispatch applied its changes -> Applied.
    assert_eq!(element(&runtime, "home-completed-fixture-done-b2c4-short").text.as_deref(), Some("B2C4"));
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-b2c4-meta").text.as_deref(),
        Some("monkey · PyLines")
    );
    let applied = element(&runtime, "home-completed-fixture-done-b2c4-landed");
    assert_eq!(applied.text.as_deref(), Some("Applied"));
    assert_eq!(applied.text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "home-completed-fixture-done-b2c4-pr"));

    // Row 3: no linked PR and no landed dispatch record -> Done.
    assert_eq!(element(&runtime, "home-completed-fixture-done-c9d1-meta").text.as_deref(), Some("monkey · Jo"));
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-c9d1-landed").text.as_deref(),
        Some("Done")
    );
    assert!(!drawn(&runtime, "home-completed-fixture-done-c9d1-pr"));

    // Row 4: linked PR #81, open, passing checks in success ink.
    assert_eq!(element(&runtime, "home-completed-fixture-done-d4e5-short").text.as_deref(), Some("D4E5"));
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-d4e5-pr-number").text.as_deref(),
        Some("charliemartin0/monkey#81")
    );
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-d4e5-pr-state").text.as_deref(),
        Some("Open")
    );
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-d4e5-pr-verdict").text.as_deref(),
        Some("Passing · 4 checks")
    );
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-d4e5-pr-verdict").text_color,
        Some(theme::success())
    );

    assert!(!text.contains("github.com"), "a linked pull request is its repo#number, never the URL");
    let all_labels = labels(&runtime);
    assert!(
        all_labels.iter().all(|label| {
            let lower = label.to_lowercase();
            !lower.contains("merge") && !lower.contains("ready") && !lower.contains("approve")
        }),
        "no merge, ready or approve choice is offered: {all_labels:?}"
    );
}

#[test]
fn home_asks_answer_inline_and_keep_their_decided_state_muted() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    click(&mut runtime, "ask-mission-check-opt-0");
    settle(&mut runtime);
    assert!(!drawn(&runtime, "ask-mission-check"), "the confirmed decision clears the card");
    assert!(matches!(
        &runtime.state.snapshot.asks.iter().find(|ask| ask.id == "mission-check").unwrap().resolution,
        AskResolution::Answered { answer, .. } if answer == "Investigate"
    ));

    click(&mut runtime, "home-decision-monkey-ask-prop-1");
    click(&mut runtime, "proposal-prop-1-accept");
    settle(&mut runtime);
    assert!(!drawn(&runtime, "proposal-prop-1"));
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
    click(&mut declined, "home-decision-monkey-ask-prop-1");
    click(&mut declined, "proposal-prop-1-decline");
    settle(&mut declined);
    assert!(!drawn(&declined, "proposal-prop-1"));
    assert!(!drawn(&declined, "home-section-attention"), "Home has no attention section");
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
fn completed_issues_keep_the_daemons_order_and_read_landed_facts_from_the_records() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_mission_fixture_scene(&mut state);
    let completed = state.completed_issues();
    let ids: Vec<&str> = completed.iter().map(|issue| issue.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "fixture-done-7f3a",
            "fixture-done-b2c4",
            "fixture-done-c9d1",
            "fixture-done-d4e5",
        ],
        "the window keeps the route's order and never sorts"
    );
    assert_eq!(completed[0].pull_request.as_deref(), Some(demo::FIXTURE_PULL_URL));
    assert!(!completed[0].applied);
    assert!(completed[1].applied, "a tied settled dispatch with applied carries the no-PR state");
    assert_eq!(completed[1].pull_request, None);
    assert!(!completed[2].applied);
    assert_eq!(completed[3].pull_request.as_deref(), Some(demo::FIXTURE_SECOND_PULL_URL));

    // Reversing the wire order reverses the list: no page-level ordering rule hides here.
    let project = &mut state.snapshot.home.projects[0];
    project.recently_completed.reverse();
    let reversed: Vec<String> = state
        .completed_issues()
        .into_iter()
        .map(|issue| issue.id)
        .collect();
    assert_eq!(
        reversed,
        [
            "fixture-done-d4e5",
            "fixture-done-c9d1",
            "fixture-done-b2c4",
            "fixture-done-7f3a",
        ]
    );

    // An assignee absent from the route falls back to a tied dispatch's bot, never a guess.
    let project = &mut state.snapshot.home.projects[0];
    project.recently_completed.reverse();
    let row = project
        .recently_completed
        .iter_mut()
        .find(|issue| issue.id == "fixture-done-b2c4")
        .unwrap();
    row.assignee = None;
    assert_eq!(
        state
            .completed_issues()
            .into_iter()
            .find(|issue| issue.id == "fixture-done-b2c4")
            .and_then(|issue| issue.assignee),
        Some("py-lines".to_string()),
        "the tied dispatch names the bot when the row does not"
    );
}

#[test]
fn landing_without_a_linked_pull_request_shows_applied_or_done_honestly() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-b2c4-landed").text.as_deref(),
        Some("Applied")
    );
    runtime.update(|state, tx| {
        let dispatch = state
            .snapshot
            .home
            .changed_dispatches
            .iter_mut()
            .find(|dispatch| dispatch.id == "d-done-applied")
            .unwrap();
        dispatch.applied = false;
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-b2c4-landed").text.as_deref(),
        Some("Done"),
        "without an applied dispatch record the row says only what the issue carries"
    );
    assert!(!drawn(&runtime, "home-completed-fixture-done-b2c4-pr"));

    runtime.update(|state, tx| {
        let dispatch = state
            .snapshot
            .home
            .changed_dispatches
            .iter_mut()
            .find(|dispatch| dispatch.id == "d-done-applied")
            .unwrap();
        dispatch.applied = true;
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-b2c4-landed").text.as_deref(),
        Some("Applied")
    );
    assert_eq!(
        element(&runtime, "home-completed-fixture-done-c9d1-landed").text.as_deref(),
        Some("Done"),
        "a completed issue with no dispatch record stays honestly Done"
    );
}

#[test]
fn the_rail_shows_the_working_mark_that_active_work_used_to_carry() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_open_scene, true);
    // The fixture's live works put quality-lead to work and Home's root thread is Working;
    // neither has an Active work section any more — the rail carries both marks.
    assert!(!drawn(&runtime, "home-section-active"));
    let working = element(&runtime, "bot-quality-lead-turn");
    assert_eq!([working.rect[2], working.rect[3]], [12.0, 12.0]);
    assert_eq!(working.label.as_deref(), Some("Working"));
    let root = element(&runtime, "home-link-turn");
    assert_eq!(root.label.as_deref(), Some("Working"));
    assert!(!drawn(&runtime, "bot-py-lines-turn"), "an idle bot draws no mark");
    let waiting = element(&runtime, "bot-jo-turn");
    assert_eq!(waiting.label.as_deref(), Some("Waiting"), "Jo's open ask still draws the waiting disc");

    runtime.update(|state, tx| {
        state.snapshot.home_works.clear();
        for brief in &mut state.snapshot.home.threads {
            brief.status = TurnState::Idle;
        }
        for dispatch in &mut state.snapshot.home.changed_dispatches {
            if !dispatch.terminal() {
                dispatch.state = "settled".into();
            }
        }
        tx.instant();
    });
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "bot-quality-lead-turn"), "the mark leaves when the bot is idle");
    assert!(!drawn(&runtime, "home-link-turn"), "the root mark leaves when the root is idle");
}

#[test]
fn home_active_work_mirrors_works_and_settles_without_duplicates() {
    let mut runtime = scene((1440.0, 1000.0), demo::home_mission_fixture_scene, false);
    assert_eq!(
        runtime.state.home_active_work().iter().filter(|work| work.work.as_deref() == Some("d-active")).count(),
        1,
        "a running dispatch with a live work row and a record is listed once"
    );
    assert!(!drawn(&runtime, "home-work-worst-thread-turn"), "active work is not a Home section");
    assert!(!drawn(&runtime, "home-work-d-active"), "active work is not a Home section");

    runtime.update(|state, tx| {
        let settled = state
            .snapshot
            .home
            .changed_dispatches
            .iter_mut()
            .find(|dispatch| dispatch.id == "d-active")
            .unwrap();
        settled.state = "settled".into();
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
    let record = monkey::state::ConversationDispatch {
        id: "d9".into(),
        bot: "b9".into(),
        thread: Some("t9".into()),
        project: "p1".into(),
        assignment: "Review".into(),
        state: "running".into(),
        ..monkey::state::ConversationDispatch::default()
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
                        duration_ms: None,
                        exit_code: None,
                        status: None,
                    }],
                    streaming: true,
                    settled: false,
                    steps: Some(2),
                    last_tool: Some("read".into()),
                    last_activity: None,
                    started_at: None,
                    thinking_blocks: Vec::new(),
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
    assert_eq!(state.turn_of("b9"), TurnState::Working, "live works feed the rail mark");
    let active = state.home_active_work();
    assert_eq!(active.len(), 2, "one conversation turn and one dispatch, no record duplicate");
    assert_eq!(active.iter().filter(|work| work.work.as_deref() == Some("d9")).count(), 1);
    assert!(state.home_settled_dispatches().is_empty());

    state.snapshot.home.changed_dispatches = vec![monkey::state::ConversationDispatch {
        state: "settled".into(),
        result: Some(monkey::state::ConversationResult {
            summary: "Done.".into(),
            ..monkey::state::ConversationResult::default()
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
    assert!(text.contains("No asks waiting."));
    assert!(text.contains("No completed issues yet."));
    for gone in [
        "Nothing needs attention.",
        "Nothing is running right now.",
        "Nothing waiting to land.",
        "No projects yet.",
        "No conversations yet.",
        "Open root conversation",
    ] {
        assert!(!text.contains(gone), "Home no longer says {gone:?}: {text}");
    }
    for dropped in [
        "home-section-attention",
        "home-section-active",
        "home-section-projects",
        "home-section-conversations",
        "home-root-conversation",
        "home-attention-engine",
    ] {
        assert!(!drawn(&runtime, dropped));
    }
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
    assert!(
        !drawn(&runtime, "home-attention-engine")
            && !shown(&runtime).contains("omp was not found on PATH"),
        "engine trouble has no Attention band on Home"
    );
}

#[test]
fn home_is_centered_capped_and_inside_the_window_from_1280_to_1920() {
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
        let dashboard = element(&runtime, "home-column").rect;
        assert!((dashboard[2] - available.min(1120.0)).abs() < 1.0,
            "the dashboard is capped at {width} (rail {rail_open}): {dashboard:?}");
        assert!((dashboard[0] + dashboard[2] / 2.0 - (left + available / 2.0)).abs() < 2.0,
            "the dashboard is centered at {width} (rail {rail_open}): {dashboard:?}");
        let decisions = element(&runtime, "home-decisions").rect;
        let results = element(&runtime, "home-results").rect;
        assert!(decisions[0] + decisions[2] <= results[0] + 1.0,
            "wide Home places decisions beside results: {decisions:?} {results:?}");
        assert!(decisions[2] > results[2], "decisions get the wider column");
        for key in ["home-section-inbox", "home-section-landing", "home-landing-list"] {
            let rect = element(&runtime, key).rect;
            assert!(
                rect[0] >= dashboard[0] - 1.0 && rect[0] + rect[2] <= dashboard[0] + dashboard[2] + 1.0,
                "{key} stays inside the dashboard at {width} (rail {rail_open}): {rect:?}"
            );
        }
        let composer = element(&runtime, "composer-field").rect;
        assert!((composer[2] - theme::MEASURE).abs() < 1.0);
        assert!((composer[0] + composer[2] / 2.0 - (left + available / 2.0)).abs() < 2.0);
        for id in [
            "fixture-done-7f3a",
            "fixture-done-b2c4",
            "fixture-done-c9d1",
            "fixture-done-d4e5",
        ] {
            let rect = element(&runtime, &format!("home-completed-{id}")).rect;
            assert!(
                rect[0] >= left - 1.0 && rect[0] + rect[2] <= width + 1.0,
                "the completed row {id} stays inside the window at {width}: {rect:?}"
            );
        }
    }
}
