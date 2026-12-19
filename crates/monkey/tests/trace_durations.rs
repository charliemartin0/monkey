//! MONK-104 trace durations in the window, headless: terminal footers composed from the
//! wire's exit code, duration and status; the settled `Worked for` line beside the route
//! reason; `Thought for` rows; live tool rows and dispatch durations — and the per-engine
//! null honesty (Claude Code / Grok Build) that draws nothing the wire did not carry.

use std::sync::Arc;

use monkey::demo;
use monkey::state::{EntryView, Link, PartView, State, ThreadView};
use monkey::theme;
use monkey::view::view;
use rune::{Env, Runtime};

fn scene(setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

fn redraw(runtime: &mut Runtime<State>) {
    runtime.update(|_, tx| tx.instant());
    for _ in 0..12 {
        runtime.frame(1.0 / 60.0);
    }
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

fn all_text(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn thread_mut<'a>(state: &'a mut State, id: &str) -> &'a mut ThreadView {
    state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == id)
        .expect("the fixture thread")
}

fn entry_mut<'a>(state: &'a mut State, thread: &str, entry: &str) -> &'a mut EntryView {
    thread_mut(state, thread)
        .entries
        .iter_mut()
        .find(|entry_view| entry_view.id == entry)
        .expect("the fixture entry")
}

fn tool_part_mut<'a>(state: &'a mut State, thread: &str, entry: &str) -> &'a mut PartView {
    entry_mut(state, thread, entry)
        .parts
        .iter_mut()
        .find(|part| matches!(part, PartView::Tool { .. }))
        .expect("the fixture tool part")
}

/// The terminal footer composes only the fields the wire carried: exit and duration join with
/// the existing separator, either may appear alone, both null draws no footer, and a failed
/// status wears danger even when an exit code happens to be zero.
#[test]
fn terminal_footer_composes_exit_duration_and_failed_status_honestly() {
    let mut runtime = scene(demo::trace_tool_footer_fixture_scene);

    // exit 0 · 0.7s, success tone.
    assert_eq!(element(&runtime, "part-trace-tool-ok-0-duration").text.as_deref(), Some("0.7s"));
    assert_eq!(element(&runtime, "part-trace-tool-ok-0-output-exit").text.as_deref(), Some("exit 0"));
    assert_eq!(element(&runtime, "part-trace-tool-ok-0-output-exit").text_color, Some(theme::success()));
    assert_eq!(element(&runtime, "part-trace-tool-ok-0-output-duration").text.as_deref(), Some("0.7s"));
    assert_eq!(element(&runtime, "part-trace-tool-ok-0-command").text_color, Some(theme::muted()), "ok adds no noise");

    // exit 3 · 1.2s, danger on the code and a quiet danger tone on the row label.
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-duration").text.as_deref(), Some("1.2s"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-exit").text.as_deref(), Some("exit 3"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-exit").text_color, Some(theme::danger()));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-duration").text.as_deref(), Some("1.2s"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-command").text_color, Some(theme::danger()));

    // exit only.
    runtime.update(|state, tx| {
        if let PartView::Tool { duration_ms, .. } = tool_part_mut(state, "trace-tools-thread", "trace-tool-failed") {
            *duration_ms = None;
        }
        tx.instant();
    });
    redraw(&mut runtime);
    assert!(drawn(&runtime, "part-trace-tool-failed-0-output-footer"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-exit").text.as_deref(), Some("exit 3"));
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-output-duration"));
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-duration"), "no row duration either");

    // duration only.
    runtime.update(|state, tx| {
        if let PartView::Tool { exit_code, duration_ms, .. } = tool_part_mut(state, "trace-tools-thread", "trace-tool-failed") {
            *exit_code = None;
            *duration_ms = Some(1200);
        }
        tx.instant();
    });
    redraw(&mut runtime);
    assert!(drawn(&runtime, "part-trace-tool-failed-0-output-footer"));
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-output-exit"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-duration").text.as_deref(), Some("1.2s"));

    // failed status with both metrics null: no fake footer, but the row stays quietly danger.
    runtime.update(|state, tx| {
        if let PartView::Tool { exit_code, duration_ms, status, .. } = tool_part_mut(state, "trace-tools-thread", "trace-tool-failed") {
            *exit_code = None;
            *duration_ms = None;
            *status = Some("failed".into());
        }
        tx.instant();
    });
    redraw(&mut runtime);
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-output-footer"), "status alone never invents a footer");
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-output-exit"));
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-output-duration"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-command").text_color, Some(theme::danger()));

    // failed status overrides a zero exit code's green tone.
    runtime.update(|state, tx| {
        if let PartView::Tool { exit_code, duration_ms, status, .. } = tool_part_mut(state, "trace-tools-thread", "trace-tool-failed") {
            *exit_code = Some(0);
            *duration_ms = Some(700);
            *status = Some("failed".into());
        }
        tx.instant();
    });
    redraw(&mut runtime);
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-exit").text.as_deref(), Some("exit 0"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-output-exit").text_color, Some(theme::danger()));

    // both null and ok: no footer at all, muted row.
    runtime.update(|state, tx| {
        if let PartView::Tool { exit_code, duration_ms, status, .. } = tool_part_mut(state, "trace-tools-thread", "trace-tool-failed") {
            *exit_code = None;
            *duration_ms = None;
            *status = Some("ok".into());
        }
        tx.instant();
    });
    redraw(&mut runtime);
    assert!(!drawn(&runtime, "part-trace-tool-failed-0-output-footer"));
    assert_eq!(element(&runtime, "part-trace-tool-failed-0-command").text_color, Some(theme::muted()));
}

/// The settled turn line shows `Worked for 2m 14s` beside the unchanged #105 route reason
/// when the entry carries duration_ms; a null duration keeps exactly the route-only line, and
/// a duration without a route still shows the elapsed line alone.
#[test]
fn settled_turn_line_shows_worked_for_with_route_reason_and_omits_when_null() {
    let mut runtime = scene(demo::trace_worked_fixture_scene);
    let duration = element(&runtime, "entry-trace-worked-answer-duration");
    assert_eq!(duration.text.as_deref(), Some("Worked for 2m 14s"));
    assert_eq!(duration.text_color, Some(theme::muted()));
    let route = element(&runtime, "entry-trace-worked-answer-route");
    let route_text = route.text.clone().unwrap_or_default();
    assert!(route_text.contains("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"), "{route_text}");
    assert!(route_text.contains("prefer_subscription: usage 12.3%"), "{route_text}");
    assert_eq!(route.text_color, Some(theme::muted()));
    assert!(
        duration.rect[1] < route.rect[1],
        "the elapsed line sits above the route reason without replacing it"
    );
    assert_eq!(
        all_text(&runtime).matches("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017").count(),
        1,
        "model and reason are never duplicated"
    );

    // Null duration: exactly the #120/#105 settled route line, no placeholder.
    runtime.update(|state, tx| {
        entry_mut(state, "trace-worked-thread", "trace-worked-answer").duration_ms = None;
        tx.instant();
    });
    redraw(&mut runtime);
    assert!(!drawn(&runtime, "entry-trace-worked-answer-settled"));
    assert!(!drawn(&runtime, "entry-trace-worked-answer-duration"));
    assert!(!all_text(&runtime).contains("Worked for"));
    let route_after = element(&runtime, "entry-trace-worked-answer-route");
    assert_eq!(route_after.text.as_deref(), Some(route_text.as_str()));
    assert_eq!(route_after.text_color, Some(theme::muted()));

    // Duration without a route still shows the elapsed line.
    runtime.update(|state, tx| {
        let entry = entry_mut(state, "trace-worked-thread", "trace-worked-answer");
        entry.route = None;
        entry.duration_ms = Some(63_000);
        tx.instant();
    });
    redraw(&mut runtime);
    assert_eq!(
        element(&runtime, "entry-trace-worked-answer-duration").text.as_deref(),
        Some("Worked for 1m 3s")
    );
    assert!(!drawn(&runtime, "entry-trace-worked-answer-route"));

    // Neither: no settled line at all.
    runtime.update(|state, tx| {
        entry_mut(state, "trace-worked-thread", "trace-worked-answer").duration_ms = None;
        tx.instant();
    });
    redraw(&mut runtime);
    assert!(!drawn(&runtime, "entry-trace-worked-answer-settled"));
    assert!(!drawn(&runtime, "entry-trace-worked-answer-duration"));
    assert!(!drawn(&runtime, "entry-trace-worked-answer-route"));
}

/// Thinking rows read `Thought for 19s` when the block carries a measured duration; a block
/// without one — streaming, or Claude/Grok/Codex — keeps the live word-count wording.
#[test]
fn thinking_rows_show_thought_for_with_duration_and_keep_live_wording_without() {
    let mut runtime = scene(demo::trace_thought_fixture_scene);
    assert_eq!(
        element(&runtime, "entry-trace-thought-live-thinking-caption").text.as_deref(),
        Some("Thought for 19s")
    );
    assert_eq!(
        element(&runtime, "entry-trace-thought-live-thinking-header").label.as_deref(),
        Some("Show thinking, Thought for 19s")
    );

    runtime.update(|state, tx| {
        thread_mut(state, "trace-thought-thread").live.works[0].thinking_blocks[0].duration_ms = None;
        tx.instant();
    });
    redraw(&mut runtime);
    assert_eq!(
        element(&runtime, "entry-trace-thought-live-thinking-caption").text.as_deref(),
        Some("Thinking · 24 words"),
        "a streaming block without a duration keeps the live wording"
    );
    assert!(!all_text(&runtime).contains("Thought for"));

    let nulls = scene(demo::trace_null_engine_fixture_scene);
    assert_eq!(
        element(&nulls, "entry-trace-null-live-thinking-caption").text.as_deref(),
        Some("Thinking · 9 words")
    );
    assert!(!all_text(&nulls).contains("Thought for"));
}

/// Live tool rows use the live tools[] fields the same way as stored parts: duration right
/// aligned and in the terminal footer once reported, exit code toned, running calls null.
#[test]
fn live_tool_rows_and_footers_use_wire_metrics_and_stay_null_while_running() {
    let mut runtime = scene(demo::trace_live_tool_fixture_scene);
    assert_eq!(element(&runtime, "live-tool-call-soak-duration").text.as_deref(), Some("0.7s"));
    assert_eq!(element(&runtime, "live-tool-call-soak-command").text_color, Some(theme::muted()));
    assert_eq!(element(&runtime, "live-tool-call-soak-output-exit").text.as_deref(), Some("exit 0"));
    assert_eq!(element(&runtime, "live-tool-call-soak-output-exit").text_color, Some(theme::success()));
    assert_eq!(element(&runtime, "live-tool-call-soak-output-duration").text.as_deref(), Some("0.7s"));

    assert!(!drawn(&runtime, "live-tool-call-retry-duration"), "a running call has no duration");
    assert!(!drawn(&runtime, "live-tool-call-retry-output-footer"));
    assert!(!drawn(&runtime, "live-tool-call-retry-output-exit"));
    assert!(!drawn(&runtime, "live-tool-call-retry-output-duration"));
    assert_eq!(element(&runtime, "live-tool-call-retry-command").text_color, Some(theme::muted()));

    // A failed live call is danger on the row and a non-zero exit.
    runtime.update(|state, tx| {
        let tool = &mut thread_mut(state, "trace-live-tools-thread").live.works[0].tools[1];
        tool.done = true;
        tool.duration_ms = Some(1200);
        tool.exit_code = Some(3);
        tool.status = Some("failed".into());
        tx.instant();
    });
    redraw(&mut runtime);
    assert_eq!(element(&runtime, "live-tool-call-retry-duration").text.as_deref(), Some("1.2s"));
    assert_eq!(element(&runtime, "live-tool-call-retry-command").text_color, Some(theme::danger()));
    assert_eq!(element(&runtime, "live-tool-call-retry-output-exit").text.as_deref(), Some("exit 3"));
    assert_eq!(element(&runtime, "live-tool-call-retry-output-exit").text_color, Some(theme::danger()));
    assert_eq!(element(&runtime, "live-tool-call-retry-output-duration").text.as_deref(), Some("1.2s"));
}

/// Claude Code / Grok Build populate only status: no footer, no duration, the route reason
/// alone on a settled turn, and the current word-count thinking wording.
#[test]
fn null_engine_metrics_render_as_absent_with_current_wording() {
    let runtime = scene(demo::trace_null_engine_fixture_scene);
    let text = all_text(&runtime);
    assert!(!drawn(&runtime, "entry-trace-null-answer-duration"));
    assert!(!text.contains("Worked for"));
    assert!(drawn(&runtime, "entry-trace-null-answer-route"), "the route reason stays");
    assert_eq!(
        element(&runtime, "entry-trace-null-live-thinking-caption").text.as_deref(),
        Some("Thinking · 9 words")
    );
    assert!(!drawn(&runtime, "live-tool-call-claude-duration"));
    assert!(!drawn(&runtime, "live-tool-call-claude-output-footer"));
    assert!(!drawn(&runtime, "live-tool-call-claude-output-exit"));
    assert!(!drawn(&runtime, "live-tool-call-claude-output-duration"));
    assert!(!text.contains("exit 0"));
    assert!(!text.contains("exit null"));
    assert_eq!(
        element(&runtime, "live-tool-call-claude-command").text_color,
        Some(theme::muted()),
        "an ok status adds no tone or noise"
    );
}

/// A settled dispatch shows its elapsed duration on the existing quiet metadata line when
/// the wire carries duration_ms, and draws nothing extra when it is null. The same holds for
/// an issue's linked dispatch chip and a terminal journal entry.
#[test]
fn dispatch_duration_renders_only_when_present_on_settled_lines() {
    let runtime = scene(demo::trace_dispatch_fixture_scene);
    let meta = element(&runtime, "part-turn-1-meta");
    let with_duration = meta.text.clone().unwrap_or_default();
    assert!(with_duration.starts_with("14:26 · $0.41 · 2m 3s"), "{with_duration}");
    assert!(with_duration.contains("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"), "{with_duration}");
    assert!(with_duration.contains("prefer_subscription: usage 12.3%"), "{with_duration}");
    assert_eq!(meta.text_color, Some(theme::muted()));

    let absent = scene(demo::dispatch_settled_scene);
    assert_eq!(element(&absent, "part-turn-1-meta").text.as_deref(), Some("14:26 · $0.41"));
    assert!(!all_text(&absent).contains("2m 3s"));

    let cleared = scene(|state| {
        demo::trace_dispatch_fixture_scene(state);
        if let Some(captain) = state.snapshot.captains.iter_mut().find(|captain| captain.id == "monkey") {
            for thread in &mut captain.threads {
                for dispatch in thread.live.dispatches.values_mut() {
                    dispatch.duration_ms = None;
                }
            }
        }
    });
    let meta = element(&cleared, "part-turn-1-meta");
    let text = meta.text.clone().unwrap_or_default();
    assert!(!text.contains("2m 3s"), "{text}");
    assert!(text.contains("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"), "{text}");

    let mut chips = scene(|state| {
        demo::issue_detail_chips_fixture_scene(state);
        let issue = state.snapshot.issues.iter_mut()
            .find(|issue| issue.id == "01m9brk0001")
            .expect("the fixture issue");
        issue.dispatches[0].duration_ms = Some(123_000);
    });
    assert_eq!(
        element(&chips, "issues-detail-dispatch-0-duration").text.as_deref(),
        Some("2m 3s")
    );
    assert!(!drawn(&chips, "issues-detail-dispatch-1-duration"), "a running chip carries no duration");

    chips.update(|state, tx| {
        demo::issue_detail_chips_fixture_scene(state);
        tx.instant();
    });
    redraw(&mut chips);
    assert!(!drawn(&chips, "issues-detail-dispatch-0-duration"), "null duration draws no chip duration");

    let journal = scene(|state| {
        demo::dispatch_journal_fixture_scene(state);
        if let Some(captain) = state.snapshot.captains.iter_mut().find(|captain| captain.id == "quality-lead") {
            let thread = captain.threads.iter_mut()
                .find(|thread| thread.id == "journal-fixture-thread")
                .expect("the journal thread");
            let failed = thread.entries.iter_mut().find(|entry| entry.id == "failed").expect("the failed entry");
            failed.duration_ms = Some(8_400);
        }
    });
    assert!(
        all_text(&journal).contains("8.4s"),
        "the terminal journal entry's duration rides its settled dispatch meta"
    );
}
