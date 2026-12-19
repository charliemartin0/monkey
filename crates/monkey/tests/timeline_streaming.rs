//! The virtualized timeline and paced reply text, headless: windowing at the viewport edges,
//! focus reachability in a long thread, character-chunk streaming with no reflow, settlement
//! under the same keys, and a bounded window at a thousand entries.

use std::sync::Arc;
use std::time::Instant;

use monkey::demo;
use monkey::state::{
    CaptainView, EntryView, Link, LiveView, PartView, State, ThreadView, TurnState, WorkLive,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn scene(entries: Vec<EntryView>, thread_id: &str, size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = monkey::state::Page::Thread;
    state.thread = thread_id.to_string();
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "timeline-bot".into(),
        name: "Timeline bot".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: thread_id.to_string(),
            title: String::new(),
            entries,
            live: LiveView::default(),
        }],
    });
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..60 {
        if !runtime.frame(1.0 / 60.0) && runtime.wake_deadline().is_none() {
            break;
        }
    }
}

fn element(runtime: &Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn drawn(runtime: &Runtime<State>, key: &str) -> bool {
    element(runtime, key).is_some()
}

/// Indices of the entry rows currently built, from keys of the form `entry-eN`.
fn drawn_entries(runtime: &Runtime<State>) -> Vec<usize> {
    let mut indices: Vec<usize> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .filter_map(|key| {
            let rest = key.strip_prefix("entry-e")?;
            if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            rest.parse().ok()
        })
        .collect();
    indices.sort_unstable();
    indices
}

fn active_keys_unique(runtime: &Runtime<State>) -> bool {
    let mut keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .collect();
    let before = keys.len();
    keys.sort();
    keys.dedup();
    keys.len() == before
}

fn long_entries(count: usize) -> Vec<EntryView> {
    (0..count)
        .map(|index| {
            let role = if index % 2 == 0 { "person" } else { "captain" };
            let repeat = (index % 5) + 1;
            let words = format!("Entry {index}: {}", "detail ".repeat(repeat * 4));
            EntryView {
                id: format!("e{index}"),
                role: role.into(),
                parts: vec![PartView::Text(words)],

                route: None,
                reply_to: None,
                duration_ms: None,
            }
        })
        .collect()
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

fn scroll_to(runtime: &mut Runtime<State>, key: &str, y: f32) {
    runtime.update(|_, tx| tx.scroll_to_instant(key.to_string(), 0.0, y));
    settle(runtime);
}

#[test]
fn only_the_visible_window_plus_overscan_is_built_and_scroll_reaches_every_row() {
    let total = 400usize;
    let mut runtime = scene(long_entries(total), "long-thread", (1080.0, 720.0));
    let viewport = element(&runtime, "conversation-scroll-long-thread").expect("the viewport");
    let bottom = viewport.rect[1] + viewport.rect[3];

    // Pinned to the bottom on mount, the tail is built and the top is far away.
    let built = drawn_entries(&runtime);
    assert!(built.len() < 80, "only the window is built, got {} of {total}: {built:?}", built.len());
    assert!(built.contains(&(total - 1)), "the newest row is drawn at the bottom: {built:?}");
    assert!(!built.contains(&0), "the oldest row is not built while at the bottom");
    assert!(element(&runtime, "part-e399-0").is_some());

    // The top is reached by scrolling, and the bottom leaves the window.
    scroll_to(&mut runtime, "conversation-scroll-long-thread", 0.0);
    let top_built = drawn_entries(&runtime);
    assert!(top_built.contains(&0), "scrolling to the top builds the first row: {top_built:?}");
    assert!(!top_built.contains(&(total - 1)), "and unmounts the tail");
    assert!(top_built.len() < 80, "still only a window: {}", top_built.len());

    // Every sampled row anywhere in the thread is reachable.
    for index in [0usize, 37, 113, 246, 317, total - 1] {
        let key = format!("entry-e{index}");
        runtime.update(|_, tx| tx.scroll_into_view(key.clone()));
        settle(&mut runtime);
        let row = element(&runtime, &key).unwrap_or_else(|| panic!("{key} is reachable by scroll"));
        assert!(
            row.rect[1] + row.rect[3] > viewport.rect[1] - 1.0 && row.rect[1] < bottom + 1.0,
            "{key} is visible inside the viewport: {:?} in {:?}",
            row.rect,
            viewport.rect
        );
        assert!(element(&runtime, &format!("part-e{index}-0")).is_some());
        assert!(drawn_entries(&runtime).len() < 80, "reachability does not mount the whole list");
    }
    assert!(active_keys_unique(&runtime));
}

#[test]
fn row_keys_stay_stable_at_the_top_and_bottom_edges_when_rows_arrive() {
    let mut runtime = scene(long_entries(220), "edge-thread", (1080.0, 720.0));
    scroll_to(&mut runtime, "conversation-scroll-edge-thread", 0.0);

    let top_row = element(&runtime, "entry-e0").expect("the first row at the top");
    let anchor = (top_row.key.clone(), top_row.rect[1]);
    runtime.update(|state, _| {
        let thread = thread_mut(state, "edge-thread");
        for index in 220..223 {
            thread.entries.push(EntryView {
                id: format!("e{index}"),
                role: "captain".into(),
                parts: vec![PartView::Text(format!("Appended entry {index}."))],

                route: None,
                reply_to: None,
                duration_ms: None,
            });
        }
    });
    settle(&mut runtime);
    let after_top = element(&runtime, "entry-e0").expect("the first row stays built at the top");
    assert_eq!(after_top.key, anchor.0, "the top row keeps its stable key");
    assert!((after_top.rect[1] - anchor.1).abs() < 0.5, "appending below does not move the top: {} -> {}", anchor.1, after_top.rect[1]);
    assert!(!drawn(&runtime, "entry-e220"), "a far append stays out of the top window");

    // At the bottom, a new row arrives under the same pinned edge, without duplicating rows.
    scroll_to(&mut runtime, "conversation-scroll-edge-thread", 1.0e7);
    settle(&mut runtime);
    let viewport = element(&runtime, "conversation-scroll-edge-thread").expect("the viewport");
    let bottom = viewport.rect[1] + viewport.rect[3];
    let last_before = element(&runtime, "entry-e222").expect("the latest row at the bottom");
    runtime.update(|state, _| {
        let thread = thread_mut(state, "edge-thread");
        thread.entries.push(EntryView {
            id: "e223".into(),
            role: "captain".into(),
            parts: vec![PartView::Text("The newest appended entry.".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
    });
    settle(&mut runtime);
    let last_after = element(&runtime, "entry-e223").expect("the new tail row is built");
    let previous = element(&runtime, "entry-e222").expect("the row before it keeps its key");
    assert!(last_after.rect[1] + last_after.rect[3] <= bottom + 1.0 && last_after.rect[1] >= last_before.rect[1] - 1.0,
        "the new row sits at the pinned bottom: {:?} in bottom {bottom}", last_after.rect);
    assert!(previous.rect[1] <= last_after.rect[1] + 0.5, "and after the row it followed");
    assert!(active_keys_unique(&runtime), "no duplicate row keys at the edge");

    // Sliding the window a small step keeps every still-visible row's key and position.
    let before: Vec<(String, [f32; 4])> = drawn_entries(&runtime)
        .into_iter()
        .filter_map(|index| {
            let key = format!("entry-e{index}");
            element(&runtime, &key).map(|el| (key, el.rect))
        })
        .collect();
    let rect = viewport.rect;
    runtime.wheel(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0, -140.0);
    settle(&mut runtime);
    for (key, old) in before {
        if let Some(now) = element(&runtime, &key) {
            assert_eq!(now.key.as_deref(), Some(key.as_str()));
            assert!(now.rect[1] <= old[1] + 1.0, "{key} moves with the scroll, not jumps: {} -> {}", old[1], now.rect[1]);
        }
    }
    assert!(active_keys_unique(&runtime));
}

#[test]
fn keyboard_focus_reaches_controls_in_a_long_thread() {
    let mut entries = Vec::new();
    for index in 0..120 {
        entries.push(EntryView {
            id: format!("tool-{index}"),
            role: "captain".into(),
            parts: vec![PartView::Tool {
                call: format!("call-{index}"),
                name: "bash".into(),
                command: format!("bash · run step {index}"),
                output: vec![format!("output {index}")],
                done: true,
                exit_code: None, duration_ms: None,
                status: None,
            }],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        entries.push(EntryView {
            id: format!("note-{index}"),
            role: "person".into(),
            parts: vec![PartView::Text(format!("Question {index}: what did step {index} find?"))],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
    }
    let mut runtime = scene(entries, "focus-thread", (1080.0, 720.0));
    assert!(!drawn(&runtime, "tool-group-tool-80-tools-header"), "the far control is not built yet");

    runtime.update(|_, tx| tx.scroll_into_view("tool-group-tool-80"));
    settle(&mut runtime);
    let header_key = "tool-group-tool-80-tools-header";
    let header = element(&runtime, header_key).expect("scrolling to the row builds its control");
    assert!(header.focusable && header.role == "button");
    let viewport = element(&runtime, "conversation-scroll-focus-thread").expect("the viewport");
    assert!(header.rect[1] >= viewport.rect[1] - 1.0 && header.rect[1] + header.rect[3] <= viewport.rect[1] + viewport.rect[3] + 1.0,
        "the focused control is visible: {:?} in {:?}", header.rect, viewport.rect);

    runtime.update(|_, tx| tx.focus(header_key.to_string(), true));
    runtime.frame(0.0);
    let focused = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.focused)
        .and_then(|element| element.key);
    assert_eq!(focused.as_deref(), Some(header_key), "the control takes keyboard focus");
    runtime.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    runtime.frame(0.0);
    assert!(
        runtime.state.expanded_tools.iter().any(|key| key == "tool-group-tool-80-tools"),
        "activating the focused control in the virtual row works"
    );

    // A row focused from state before it is built takes focus once it is shown.
    runtime.update(|_, tx| {
        tx.focus_when_shown("tool-group-tool-20-tools-header".to_string(), true);
        tx.scroll_into_view("tool-group-tool-20");
    });
    settle(&mut runtime);
    let focusable = drawn(&runtime, "tool-group-tool-20-tools-header");
    assert!(focusable, "the target row mounts for focus");
    let focused_after = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.focused)
        .and_then(|element| element.key);
    assert_eq!(
        focused_after.as_deref(),
        Some("tool-group-tool-20-tools-header"),
        "a control focused from state takes focus once its virtual row is built"
    );
    assert!(active_keys_unique(&runtime));
}

fn stream_state(size: (f32, f32)) -> Runtime<State> {
    let entries = vec![EntryView {
        id: "p0".into(),
        role: "person".into(),
        parts: vec![PartView::Text("What gives way first?".into())],

        route: None,
        reply_to: None,
        duration_ms: None,
    }];
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = monkey::state::Page::Thread;
    state.thread = "stream-thread".into();
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "timeline-bot".into(),
        name: "Timeline bot".into(),
        turn: TurnState::Working,
        threads: vec![ThreadView {
            id: "stream-thread".into(),
            title: String::new(),
            entries,
            live: LiveView {
                entry: "reply-1".into(),
                state: TurnState::Working,
                streaming: true,
                works: vec![WorkLive {
                    work: None,
                    entry: "reply-1".into(),
                    text: "Starting".into(),
                    streaming: true,
                    settled: false,
                    ..WorkLive::default()
                }],
                ..LiveView::default()
            },
        }],
    });
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| {
        state.advance(0.0);
    });
    runtime.frame(0.0);
    runtime
}

fn step(runtime: &mut Runtime<State>, clock: &mut f64) {
    *clock += 1.0 / 60.0;
    let t = *clock;
    runtime.update(move |state, _| {
        state.advance(t);
    });
    runtime.frame(1.0 / 60.0);
}

#[test]
fn reply_text_reveals_character_by_character_without_reflow_and_settles_identically() {
    let mut runtime = stream_state((1080.0, 720.0));
    let mut clock = 0.0f64;
    let initial = element(&runtime, "part-reply-1-0").expect("the streamed words");
    assert_eq!(initial.text.as_deref(), Some("Starting"));
    let (left, top, width) = (initial.rect[0], initial.rect[1], initial.rect[2]);
    assert!(drawn(&runtime, "entry-reply-1-mark"), "the working mark rides the live row");

    let chunk = "Starting is the easy part; the eviction pool saturates first under the soak, and the keepalive reaper is behind by two sweeps while the redrive keeps dropping replies it should have held.";
    let target = format!("Starting {chunk}");
    runtime.update(|state, _| {
        let thread = thread_mut(state, "stream-thread");
        thread.live.works[0].text = target.clone();
    });
    runtime.frame(0.0);
    // The first frame after the chunk arrives has not snapped the whole chunk in.
    let first = element(&runtime, "part-reply-1-0").expect("streamed words");
    let first_text = first.text.clone().expect("text");
    assert!(target.starts_with(&first_text));
    assert!(first_text.chars().count() < target.chars().count(), "the chunk is paced, not snapped: {} chars", first_text.chars().count());

    let mut previous = first_text;
    let mut previous_height = first.rect[3];
    let mut saw_mid = false;
    for _ in 0..90 {
        step(&mut runtime, &mut clock);
        let now = element(&runtime, "part-reply-1-0").expect("streamed words");
        let text = now.text.clone().expect("text");
        assert!(text.starts_with(&previous), "text only grows by appending: {previous:?} -> {text:?}");
        let delta = text.chars().count() - previous.chars().count();
        assert!(delta <= 24, "a frame adds a small character chunk, never the whole block: {delta}");
        assert_eq!(now.rect[0], left, "the text keeps its left edge");
        assert_eq!(now.rect[1], top, "and its top: streaming never reflows what is read");
        assert_eq!(now.rect[2], width, "and its width");
        assert!(now.rect[3] >= previous_height - 0.5, "height only grows downward: {previous_height} -> {}", now.rect[3]);
        if text.chars().count() < target.chars().count() {
            saw_mid = true;
            previous_height = now.rect[3];
        }
        previous = text;
        if previous == target {
            break;
        }
    }
    assert!(saw_mid, "there were frames mid-reveal");
    assert_eq!(previous, target, "the reveal catches up to the wire text");
    assert!(element(&runtime, "entry-reply-1-mark").is_some(), "the working mark stays on the live row while it reveals");

    let final_chunk = format!("{target} The retry ceiling is what the soak names next.");
    runtime.update(|state, _| {
        let thread = thread_mut(state, "stream-thread");
        thread.live.works[0].text = final_chunk.clone();
    });
    step(&mut runtime, &mut clock);
    let before_settle = element(&runtime, "part-reply-1-0").expect("streamed words").text.unwrap_or_default();
    assert!(final_chunk.starts_with(&before_settle));

    // The store catches up under the same id: the streamed block becomes the stored entry,
    // continuing from the same prefix, never duplicating or losing the row.
    runtime.update(|state, _| {
        let thread = thread_mut(state, "stream-thread");
        thread.entries.push(EntryView {
            id: "reply-1".into(),
            role: "captain".into(),
            parts: vec![PartView::Text(final_chunk.clone())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        thread.live.works.clear();
        thread.live.streaming = false;
        thread.live.state = TurnState::Idle;
    });
    let mut settled_previous = before_settle.clone();
    let mut caught_up = false;
    for _ in 0..90 {
        step(&mut runtime, &mut clock);
        let shown = element(&runtime, "part-reply-1-0").expect("the reply row stays one row").text.unwrap_or_default();
        assert!(shown.starts_with(&settled_previous), "settling keeps appending the same text: {settled_previous:?} -> {shown:?}");
        assert!(final_chunk.starts_with(&shown));
        settled_previous = shown.clone();
        if shown == final_chunk {
            caught_up = true;
            break;
        }
    }
    assert!(caught_up, "the stored entry drains to its settled text");
    assert!(runtime.state.stream_pace.is_empty(), "no pacing state remains once settled");
    let reply_rows = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.key.as_deref() == Some("entry-reply-1"))
        .count();
    assert_eq!(reply_rows, 1, "one row for the reply through stream and settle");
    let settled = element(&runtime, "part-reply-1-0").expect("the settled words");
    assert_eq!(settled.text.as_deref(), Some(final_chunk.as_str()));
    assert!(active_keys_unique(&runtime));

    // Let the word fade finish, then compare with a fresh render of the settled snapshot.
    for _ in 0..40 {
        runtime.frame(1.0 / 60.0);
    }
    let settled_now = element(&runtime, "part-reply-1-0").expect("the settled words");
    let snapshot = runtime.state.snapshot.clone();
    let mut reference = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    reference.snapshot = snapshot;
    reference.fixture = true;
    reference.page = monkey::state::Page::Thread;
    reference.thread = "stream-thread".into();
    reference.rail_open = false;
    let mut fresh = Runtime::new(reference, monkey::view::view, (1080.0, 720.0), Env::new(true, 1.0));
    fresh.frame(0.0);
    settle(&mut fresh);
    let settled_fresh = element(&fresh, "part-reply-1-0").expect("the fresh settled words");
    assert_eq!(settled_now.text, settled_fresh.text);
    assert_eq!(settled_now.text_color, settled_fresh.text_color);
    assert_eq!(settled_now.text_style, settled_fresh.text_style);
    assert_eq!(settled_now.rect, settled_fresh.rect, "settled text renders identically to a fresh settled transcript");
    assert_eq!(
        element(&runtime, "entry-reply-1").map(|el| el.rect),
        element(&fresh, "entry-reply-1").map(|el| el.rect)
    );
}

#[test]
fn a_turn_has_no_duplicate_or_missing_entry_from_stream_to_settle() {
    let mut runtime = stream_state((1080.0, 720.0));
    let mut clock = 0.0f64;
    let check = |runtime: &Runtime<State>, stage: &str| {
        let rows = runtime
            .elements()
            .into_iter()
            .filter(|element| !element.exiting && element.key.as_deref() == Some("entry-reply-1"))
            .count();
        assert_eq!(rows, 1, "{stage}: exactly one row for the reply");
        assert_eq!(
            runtime.elements().into_iter().filter(|e| !e.exiting && e.key.as_deref() == Some("entry-p0")).count(),
            1,
            "{stage}: the person's row stays"
        );
        assert!(active_keys_unique(runtime), "{stage}: no duplicate element keys");
    };
    check(&runtime, "open");
    for _ in 0..10 {
        step(&mut runtime, &mut clock);
    }
    check(&runtime, "streaming");
    let full = "The eviction pool saturates first, and the retry ceiling is the next thing the soak names.";
    runtime.update(|state, _| {
        let thread = thread_mut(state, "stream-thread");
        thread.live.works[0].text = full.into();
    });
    for _ in 0..12 {
        step(&mut runtime, &mut clock);
    }
    check(&runtime, "mid-chunk");
    runtime.update(|state, _| {
        let thread = thread_mut(state, "stream-thread");
        thread.entries.push(EntryView {
            id: "reply-1".into(),
            role: "captain".into(),
            parts: vec![PartView::Text(full.into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        thread.live.works.clear();
        thread.live.streaming = false;
        thread.live.state = TurnState::Idle;
    });
    for _ in 0..60 {
        step(&mut runtime, &mut clock);
        check(&runtime, "settling");
    }
    let text = element(&runtime, "part-reply-1-0").and_then(|el| el.text).unwrap_or_default();
    assert_eq!(text, full, "the settled transcript carries the whole reply once");
    assert!(runtime.state.stream_pace.is_empty());
}

#[test]
fn a_thousand_entry_thread_draws_a_bounded_window_quickly() {
    let total = 1000usize;
    let mut runtime = scene(long_entries(total), "thousand-thread", (1080.0, 720.0));
    let built = drawn_entries(&runtime);
    assert!(built.len() < 80, "a 1000-entry thread mounts only its window: {} rows", built.len());
    let nodes = runtime.elements().len();
    assert!(nodes < 2500, "the element tree stays bounded at {nodes} nodes");

    let started = Instant::now();
    let mut frames = 0u32;
    let mut worst = 0.0f64;
    let viewport = element(&runtime, "conversation-scroll-thousand-thread").expect("viewport").rect;
    let center = (viewport[0] + viewport[2] / 2.0, viewport[1] + viewport[3] / 2.0);
    for step in 0..60 {
        let frame_start = Instant::now();
        runtime.wheel(center.0, center.1, if step % 20 < 10 { 120.0 } else { -90.0 });
        runtime.frame(1.0 / 60.0);
        let elapsed = frame_start.elapsed().as_secs_f64() * 1000.0;
        worst = worst.max(elapsed);
        frames += 1;
    }
    let total_ms = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "1000-entry timeline: {} rows built, {} nodes, {} scroll frames in {:.1} ms (avg {:.2} ms, worst {:.2} ms)",
        built.len(),
        nodes,
        frames,
        total_ms,
        total_ms / f64::from(frames),
        worst
    );
    assert!(drawn_entries(&runtime).len() < 80, "still only the window after scrolling");
    assert!(total_ms < 15_000.0, "60 frames of scrolling should not hang; took {total_ms:.0} ms");
}
