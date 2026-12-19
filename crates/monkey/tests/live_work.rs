//! Thinking and a running dispatch, headless: the window's half of the published `works[]`
//! wire, proven against hand-built fixture states. The fixtures are the only source of these
//! values — the fields are copied, never derived — so this file proves the rendering, not the
//! daemon's contract.

use std::sync::Arc;

use monkey::demo;
use monkey::state::{Link, State};
use monkey::theme;
use rune::{Env, Runtime};

fn scene(setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 720.0), Env::new(true, 1.0));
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

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
        runtime.frame(0.05);
    }
}

/// The model's thinking starts collapsed to a quiet muted hint that there is thinking — its
/// word count, never the thought text. Expanding shows muted lead prose above the answer; the
/// answer stays text ink and body-sized, so the two never read as one voice.
#[test]
fn thinking_reads_as_thinking_and_never_as_the_answer() {
    let mut runtime = scene(demo::thinking_fixture_scene);
    let caption = element(&runtime, "entry-live-answer-thinking-caption");
    assert_eq!(caption.text.as_deref(), Some("Thinking · 24 words"));
    assert_eq!(caption.text_color, Some(theme::muted()));
    let header = element(&runtime, "entry-live-answer-thinking-header");
    assert_eq!(header.expanded, Some(false), "thinking starts collapsed");
    assert_eq!(header.role, "button");
    assert!(!drawn(&runtime, "entry-live-answer-thinking-text"), "the thought text waits behind the hint");
    assert!(
        !shown(&runtime).contains("eviction pool saturates"),
        "collapsed thinking never draws the thought itself"
    );

    click(&mut runtime, "entry-live-answer-thinking-header");
    settle(&mut runtime);
    assert_eq!(
        element(&runtime, "entry-live-answer-thinking-header").expanded,
        Some(true),
        "the header opens the thinking"
    );
    let thinking = element(&runtime, "entry-live-answer-thinking-text");
    assert_eq!(thinking.text_color, Some(theme::muted()), "palette-muted, not answer ink");
    assert_eq!(
        thinking.text_style.as_ref().expect("type").size,
        13.0,
        "thought-sized, set apart"
    );
    assert!(
        thinking.text.as_deref().is_some_and(|line| line.contains("eviction pool saturates")),
        "the daemon's words, shown as they came"
    );

    let answer = element(&runtime, "part-live-answer-0");
    assert_eq!(answer.text_color, Some(theme::text()), "the answer is text ink");
    assert_eq!(answer.text_style.as_ref().expect("type").size, 14.0, "body size");
    assert!(
        thinking.rect[1] + thinking.rect[3] <= answer.rect[1],
        "thinking comes before the words it is thinking toward"
    );
    assert!(drawn(&runtime, "entry-live-answer-mark"), "the live row keeps its breathing mark");
}

/// Thinking is a live field: once the turn settles the row is gone, and with it the hint
/// and the muted prose. Nothing of it is left in the transcript.
#[test]
fn thinking_is_gone_once_the_turn_settles() {
    let mut runtime = scene(demo::thinking_fixture_scene);
    click(&mut runtime, "entry-live-answer-thinking-header");
    settle(&mut runtime);
    assert!(drawn(&runtime, "entry-live-answer-thinking-text"));
    runtime.update(|state, tx| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "thinking-thread")
            .expect("the fixture thread");
        thread.entries.push(monkey::state::EntryView {
            id: "live-answer".into(),
            role: "captain".into(),
            parts: vec![monkey::state::PartView::Text("The answer, settled.".into())],
            route: None,
            reply_to: None,
            duration_ms: None,
        });
        thread.live = monkey::state::LiveView::default();
        tx.instant();
    });
    runtime.frame(0.05);

    assert!(!drawn(&runtime, "entry-live-answer-thinking-header"));
    assert!(!drawn(&runtime, "entry-live-answer-thinking-caption"));
    assert!(!drawn(&runtime, "entry-live-answer-thinking-text"));
    assert!(!shown(&runtime).contains("Thinking ·"), "no thinking is left behind");
    assert!(shown(&runtime).contains("The answer, settled."), "the stored turn is the truth");
}

#[test]
fn thinking_and_tools_show_before_any_answer_text() {
    let mut runtime = scene(demo::thinking_fixture_scene);
    runtime.update(|state, tx| {
        let thread = state.snapshot.captains.iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "thinking-thread").unwrap();
        thread.live.works[0].text.clear();
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(
        element(&runtime, "entry-live-answer-tools-counts").text.as_deref(),
        Some("bash × 1"),
        "the call in flight is one compact count"
    );
    assert!(!drawn(&runtime, "entry-live-answer-thinking-text"), "collapsed by default");
    assert!(!drawn(&runtime, "live-tool-call-soak-command"), "per-call detail waits behind the summary");
    assert!(!drawn(&runtime, "part-live-answer-0"));

    click(&mut runtime, "entry-live-answer-thinking-header");
    click(&mut runtime, "entry-live-answer-tools-header");
    settle(&mut runtime);
    assert!(drawn(&runtime, "entry-live-answer-thinking-text"));
    assert!(drawn(&runtime, "live-tool-call-soak-command"));
    assert!(!drawn(&runtime, "part-live-answer-0"));
}

#[test]
fn journal_terminal_state_supersedes_stale_live_work() {
    let mut runtime = scene(demo::dispatch_journal_fixture_scene);
    runtime.update(|state, tx| {
        state.snapshot.home.changed_dispatches[0].id = "journal-work".into();
        tx.instant();
    });
    runtime.frame(0.05);
    assert!(shown(&runtime).contains("[Assignment redacted]"));
    assert!(drawn(&runtime, "journal-work-journal-work-state"));
    assert_eq!(element(&runtime, "journal-work-journal-work-state").text.as_deref(), Some("failed"));
    assert!(!shown(&runtime).contains("Stale live thinking"));
    assert!(!drawn(&runtime, "live-dispatch-journal-work"));
    assert!(!shown(&runtime).contains("Dispatch queued"));
    assert!(!shown(&runtime).contains("Dispatch running"));
    assert_eq!(element(&runtime, "journal-work-journal-work-meta").text.as_deref(),
        Some("14:26 · $0.41"));
}

#[test]
fn settled_journal_result_is_one_unit_even_with_a_stale_live_snapshot() {
    let mut runtime = scene(demo::dispatch_journal_fixture_scene);
    runtime.update(|state, tx| {
        let thread = state.snapshot.captains.iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "journal-fixture-thread").unwrap();
        let journal = thread.entries.last_mut().unwrap().parts.iter_mut().find_map(|part| {
            if let monkey::state::PartView::WorkJournal { state, result, .. } = part {
                Some((state, result))
            } else { None }
        }).unwrap();
        *journal.0 = Some("settled".into());
        *journal.1 = Some(monkey::state::ConversationResult {
            summary: "Reviewed the retry path.".into(),
            changed: vec!["src/retry.rs".into()],
            findings: vec!["No loss observed.".into()],
            questions: vec!["Check staging?".into()],
            report: Some("Full report".into()),
            evidence: Vec::new(),
        });
        tx.instant();
    });
    runtime.frame(0.05);
    let text = shown(&runtime);
    assert_eq!(text.matches("Reviewed the retry path.").count(), 1, "{text}");
    assert!(text.contains("src/retry.rs") && text.contains("No loss observed."), "{text}");
    assert!(text.contains("Questions are in") && text.contains("Show report"), "{text}");
    assert!(!text.contains("Stale live thinking"), "{text}");
    assert!(!drawn(&runtime, "live-dispatch-journal-work"));
}

/// A running dispatch is its own live row, in start order after the conversation's turn, and
/// it streams the child's own text and the tools it is running — not only a state word. The
/// record's group steps aside while the work is live, so one dispatch is never said twice.
#[test]
fn a_running_dispatch_is_its_own_live_row_with_the_childs_words_and_tools() {
    let mut runtime = scene(demo::dispatch_progress_fixture_scene);
    let turn = element(&runtime, "entry-live-turn");
    let dispatch = element(&runtime, "live-dispatch-dispatch-live");
    assert!(
        turn.rect[1] + turn.rect[3] <= dispatch.rect[1],
        "the turn, then the dispatch: {} then {}",
        turn.rect[1],
        dispatch.rect[1]
    );

    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-state").text.as_deref(),
        Some("working"),
        "the record names the state"
    );
    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-text").text.as_deref(),
        Some("Reading crates/queue/src/retry.rs and the worker."),
        "the child's streamed text is drawn"
    );
    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-text").text_color,
        Some(theme::text()),
        "words being said read at the answer's weight, and the eyebrow's identity stays muted"
    );
    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-bot").text_color,
        Some(theme::muted()),
        "the dispatch's own identity is the quiet part of its eyebrow"
    );
    let thinking = element(&runtime, "live-dispatch-dispatch-live-thinking-caption");
    assert!(thinking.text.as_deref().is_some_and(|line| line.starts_with("Thinking · ")), "thinking starts as a quiet hint");
    assert_eq!(thinking.text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "live-dispatch-dispatch-live-thinking-text"), "the dispatch's thoughts start collapsed");
    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-progress-tools-counts").text.as_deref(),
        Some("read × 1 · grep × 1"),
        "one count per tool name the record names"
    );
    assert!(
        !drawn(&runtime, "live-dispatch-dispatch-live-progress-tool-0"),
        "per-call detail waits collapsed"
    );
    click(&mut runtime, "live-dispatch-dispatch-live-progress-tools-header");
    settle(&mut runtime);
    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-progress-tool-0").text.as_deref(),
        Some("read"),
        "the running tool's identity, without arguments"
    );
    assert_eq!(
        element(&runtime, "live-dispatch-dispatch-live-progress-tool-1").text.as_deref(),
        Some("grep")
    );
    assert!(!drawn(&runtime, "dispatch-dispatch-live"), "the record is not drawn twice");
}

/// The settled record takes the live row's place, with its typed result; and a daemon that
/// carries only the record's `progress` still says what the dispatch is doing.
#[test]
fn the_record_group_returns_when_the_work_settles() {
    let mut runtime = scene(demo::dispatch_progress_fixture_scene);
    runtime.update(|state, tx| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "dispatch-progress-thread")
            .expect("the fixture thread");
        thread.live.works.clear();
        let dispatch = thread
            .live
            .dispatches
            .get_mut("dispatch-live")
            .expect("the fixture record");
        dispatch.state = "settled".into();
        dispatch.progress = None;
        dispatch.result = Some(monkey::state::ConversationResult {
            summary: "Reviewed the retry path.".into(),
            ..monkey::state::ConversationResult::default()
        });
        tx.instant();
    });
    runtime.frame(0.05);

    assert!(!drawn(&runtime, "live-dispatch-dispatch-live"), "the live row is gone");
    assert!(shown(&runtime).contains("Reviewed the retry path."), "{}", shown(&runtime));
    assert_eq!(
        element(&runtime, "dispatch-dispatch-live-state").text.as_deref(),
        Some("settled")
    );
}

/// A daemon that has not published `works` yet carries the dispatch's progress on the record:
/// the same text under the same eyebrow, with the tools it names and no invented values.
#[test]
fn a_record_only_progress_still_says_what_the_dispatch_is_doing() {
    let mut runtime = scene(demo::dispatch_progress_fixture_scene);
    runtime.update(|state, tx| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "dispatch-progress-thread")
            .expect("the fixture thread");
        thread.live.works.clear();
        tx.instant();
    });
    runtime.frame(0.05);

    assert!(!drawn(&runtime, "live-dispatch-dispatch-live"));
    assert!(drawn(&runtime, "dispatch-dispatch-live"));
    assert_eq!(
        element(&runtime, "dispatch-dispatch-live-progress").text.as_deref(),
        Some("Reading crates/queue/src/retry.rs and the worker.")
    );
    assert_eq!(
        element(&runtime, "dispatch-dispatch-live-progress-tools-counts").text.as_deref(),
        Some("read × 1 · grep × 1")
    );
    assert!(
        !drawn(&runtime, "dispatch-dispatch-live-progress-tool-0"),
        "the progress detail waits behind the summary"
    );
    click(&mut runtime, "dispatch-dispatch-live-progress-tools-header");
    settle(&mut runtime);
    assert_eq!(
        element(&runtime, "dispatch-dispatch-live-progress-tool-0").text.as_deref(),
        Some("read")
    );
    assert_eq!(
        element(&runtime, "dispatch-dispatch-live-progress-tool-1").text.as_deref(),
        Some("grep")
    );
}
