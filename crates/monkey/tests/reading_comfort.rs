//! Reading comfort, headless: a settled entry's quiet Copy control appears on hover and on
//! keyboard focus, copies through Rune's clipboard action with a brief non-jumping Copied
//! state, never appears on a live row; jump-to-latest appears only when scrolled away from
//! the bottom of a long virtualized thread, stays keyboard reachable and returns to the newest
//! entry.

use std::sync::Arc;

use monkey::demo;
use monkey::state::{
    CaptainView, EntryView, Link, LiveView, Page, PartView, State, ThreadView, TurnState, WorkLive,
};
use monkey::theme;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const THREAD: &str = "reading-thread";

fn settle(runtime: &mut Runtime<State>) {
    let mut quiet = 0;
    for _ in 0..240 {
        let drew = runtime.frame(1.0 / 60.0);
        if drew || runtime.wake_deadline().is_some() {
            quiet = 0;
        } else {
            quiet += 1;
            if quiet >= 2 {
                break;
            }
        }
    }
}

fn frame(runtime: &mut Runtime<State>) {
    runtime.frame(1.0 / 60.0);
}

fn element(runtime: &Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn shown(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .and_then(|element| element.text)
        .unwrap_or_default()
}

fn rect(runtime: &Runtime<State>, key: &str) -> [f32; 4] {
    element(runtime, key)
        .unwrap_or_else(|| panic!("{key} is drawn"))
        .rect
}

fn entry(id: &str, role: &str, text: &str) -> EntryView {
    EntryView {
        id: id.to_string(),
        role: role.to_string(),
        parts: vec![PartView::Text(text.to_string())],

        route: None,
        reply_to: None,
        duration_ms: None,
    }
}

fn scene(entries: Vec<EntryView>, live: LiveView, size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = THREAD.to_string();
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "reading-bot".into(),
        name: "Reading bot".into(),
        turn: if live.state == TurnState::Working { TurnState::Working } else { TurnState::Idle },
        threads: vec![ThreadView {
            id: THREAD.to_string(),
            title: String::new(),
            entries,
            live,
        }],
    });
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn long_entries(count: usize) -> Vec<EntryView> {
    (0..count)
        .map(|index| {
            let role = if index % 2 == 0 { "person" } else { "captain" };
            let repeat = (index % 5) + 1;
            let words = format!("Entry {index}: {}", "detail ".repeat(repeat * 4));
            entry(&format!("e{index}"), role, &words)
        })
        .collect()
}

fn scroll_to(runtime: &mut Runtime<State>, key: &str, y: f32) {
    runtime.update(|_, tx| tx.scroll_to_instant(key.to_string(), 0.0, y));
    settle(runtime);
}

#[test]
fn a_settled_entry_reveals_copy_on_hover_and_focus_and_copies_with_a_brief_copied_state() {
    let entries = vec![
        entry("p0", "person", "What gives way first?"),
        entry("r0", "captain", "The eviction pool saturates first."),
        entry("routine0", "routine", "read the notes"),
    ];
    let mut runtime = scene(entries, LiveView::default(), (1080.0, 720.0));
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.frame(0.0);

    // Both a person's entry and a bot reply carry a quiet, focusable Copy control; the
    // routine line is not a reply and carries none.
    let person_copy = element(&runtime, "entry-p0-copy").expect("the person's Copy control");
    let bot_copy = element(&runtime, "entry-r0-copy").expect("the bot's Copy control");
    assert_eq!(person_copy.role, "button");
    assert_eq!(bot_copy.role, "button");
    assert!(person_copy.focusable && bot_copy.focusable);
    assert_eq!(person_copy.label.as_deref(), Some("Copy entry"));
    assert_eq!(person_copy.opacity, 0.0, "quiet at rest");
    assert_eq!(bot_copy.opacity, 0.0, "quiet at rest");
    assert_eq!(shown(&runtime, "entry-p0-copy-label"), "Copy");
    assert_eq!(shown(&runtime, "entry-r0-copy-label"), "Copy");
    assert!(element(&runtime, "entry-routine0-copy").is_none(), "a routine line has no Copy control");

    // Tab reaches both Copy controls without a pointer.
    let mut tabbed = Vec::new();
    for _ in 0..40 {
        runtime.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        frame(&mut runtime);
        if let Some(focused) = runtime.elements().into_iter().find(|e| !e.exiting && e.focused).and_then(|e| e.key)
            && !tabbed.contains(&focused)
        {
            tabbed.push(focused);
        }
    }
    assert!(tabbed.iter().any(|key| key == "entry-p0-copy"), "Tab reaches the person's Copy control: {tabbed:?}");
    assert!(tabbed.iter().any(|key| key == "entry-r0-copy"), "Tab reaches the bot's Copy control: {tabbed:?}");
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);

    let before = (
        rect(&runtime, "entry-p0"),
        rect(&runtime, "part-p0-0"),
        rect(&runtime, "entry-p0-author"),
        rect(&runtime, "entry-p0-copy"),
    );

    // Hover anywhere on the entry lights only its Copy control and moves nothing.
    let body = rect(&runtime, "part-p0-0");
    runtime.pointer_move(body[0] + 12.0, body[1] + body[3] / 2.0);
    frame(&mut runtime);
    frame(&mut runtime);
    let hovered = element(&runtime, "entry-p0-copy").expect("the person's Copy control");
    assert!(hovered.opacity > 0.99, "hover shows the Copy control: {}", hovered.opacity);
    let other = element(&runtime, "entry-r0-copy").expect("the bot's Copy control");
    assert_eq!(other.opacity, 0.0, "the other entry stays quiet");
    assert_eq!(rect(&runtime, "entry-p0"), before.0, "hover does not move the row");
    assert_eq!(rect(&runtime, "part-p0-0"), before.1, "hover does not reflow the body");
    assert_eq!(rect(&runtime, "entry-p0-author"), before.2, "hover does not move the attribution");
    assert_eq!(rect(&runtime, "entry-p0-copy"), before.3, "the control keeps its slot");

    // Clicking copies the entry's words through Rune's clipboard action and says "Copied"
    // briefly, in the same fixed slot, without moving the row or reflowing the text.
    runtime.click("entry-p0-copy");
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("What gives way first?"),
        "the clipboard holds the entry's text"
    );
    assert_eq!(shown(&runtime, "entry-p0-copy-label"), "Copied");
    assert_eq!(element(&runtime, "entry-p0-copy").expect("copy").label.as_deref(), Some("Copied"));
    assert_eq!(rect(&runtime, "entry-p0"), before.0, "Copied does not move the row");
    assert_eq!(rect(&runtime, "part-p0-0"), before.1, "Copied does not reflow the body");
    assert_eq!(rect(&runtime, "entry-p0-copy"), before.3, "Copied fits the same fixed slot");

    // Brief: half a second in it still says Copied; after the hold it returns to Copy.
    runtime.update(|state, _| {
        state.advance(0.5);
    });
    runtime.frame(0.0);
    assert_eq!(shown(&runtime, "entry-p0-copy-label"), "Copied");
    runtime.update(|state, _| {
        state.advance(1.3);
    });
    runtime.frame(0.0);
    assert_eq!(shown(&runtime, "entry-p0-copy-label"), "Copy");
    assert!(!runtime.state.copied_entry("p0"));

    // Keyboard focus alone reveals the bot's Copy control, and Enter copies its reply.
    runtime.pointer_leave();
    frame(&mut runtime);
    let bot_copy = element(&runtime, "entry-r0-copy").expect("the bot's Copy control");
    assert_eq!(bot_copy.opacity, 0.0, "back to quiet after the pointer leaves");
    runtime.update(|_, tx| tx.focus("entry-r0-copy".to_string(), true));
    frame(&mut runtime);
    frame(&mut runtime);
    let focused = element(&runtime, "entry-r0-copy").expect("the bot's Copy control");
    assert!(focused.focused, "the Copy control takes keyboard focus");
    assert!(focused.opacity > 0.99, "keyboard focus shows it without a pointer: {}", focused.opacity);
    runtime.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert_eq!(
        board.text().as_deref().map(String::as_str),
        Some("The eviction pool saturates first."),
        "Enter copies the bot reply's text"
    );
    assert_eq!(shown(&runtime, "entry-r0-copy-label"), "Copied");
    let after = (
        rect(&runtime, "entry-p0"),
        rect(&runtime, "part-p0-0"),
        rect(&runtime, "entry-p0-author"),
        rect(&runtime, "entry-p0-copy"),
    );
    assert_eq!(after, before, "nothing in the entry moved across hover, copy or focus");
}

#[test]
fn a_streaming_row_has_no_copy_control_until_it_settles() {
    let live = LiveView {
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
    };
    let mut runtime = scene(
        vec![entry("p0", "person", "What gives way first?")],
        live,
        (1080.0, 720.0),
    );
    assert!(element(&runtime, "entry-reply-1").is_some(), "the live row is drawn");
    assert!(element(&runtime, "entry-p0-copy").is_some(), "the settled person's row keeps its Copy control");
    assert!(
        element(&runtime, "entry-reply-1-copy").is_none(),
        "the live/streaming row has no Copy control mid-stream"
    );

    // The store names the entry while the wire still says it is streaming: still not settled.
    runtime.update(|state, _| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == THREAD)
            .expect("the fixture thread");
        thread.entries.push(entry("reply-1", "captain", "Starting to answer"));
        thread.live.works[0].text = "Starting to answer".into();
    });
    settle(&mut runtime);
    assert!(element(&runtime, "entry-reply-1-copy").is_none(), "a stored row still streaming is not settled");

    // Once the turn comes to rest it is an ordinary settled entry with a Copy control.
    runtime.update(|state, _| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == THREAD)
            .expect("the fixture thread");
        thread.entries.last_mut().expect("the reply").parts = vec![PartView::Text("The eviction pool saturates first.".into())];
        thread.live.works.clear();
        thread.live.streaming = false;
        thread.live.state = TurnState::Idle;
        thread.live.text.clear();
    });
    settle(&mut runtime);
    assert!(element(&runtime, "entry-reply-1-copy").is_some(), "the settled reply gains its Copy control");
}

#[test]
fn jump_to_latest_appears_only_when_scrolled_away_and_returns_in_a_long_virtual_thread() {
    let total = 1000usize;
    let mut runtime = scene(long_entries(total), LiveView::default(), (1080.0, 720.0));
    let scroll = "conversation-scroll-reading-thread";
    let viewport = rect(&runtime, scroll);
    let composer = rect(&runtime, "composer");
    let column = rect(&runtime, "transcript-column");

    // At the bottom the control is hidden and the newest entry is drawn.
    assert!(element(&runtime, "entry-e999").is_some(), "the tail is built at the bottom");
    assert!(element(&runtime, "jump-to-latest").is_none(), "no jump control at the bottom");
    assert!(runtime.state.transcript_at_bottom());

    // Scrolled away (to the top): the control appears, quiet, small, above the fade and the
    // composer, at the right edge of the reading column.
    scroll_to(&mut runtime, scroll, 0.0);
    assert!(element(&runtime, "entry-e0").is_some(), "the top row is built");
    let jump = element(&runtime, "jump-to-latest").expect("jump-to-latest shows when scrolled up");
    assert_eq!(jump.role, "button");
    assert_eq!(jump.label.as_deref(), Some("Jump to latest"));
    assert!(jump.focusable, "the jump control is keyboard focusable");
    assert_eq!(shown(&runtime, "jump-to-latest-label"), "Jump to latest");
    let label = element(&runtime, "jump-to-latest-label").expect("the label");
    assert_eq!(label.text_color, Some(theme::muted()), "muted ink, not accent");
    assert_eq!(jump.border_color, Some(theme::line()), "a hairline border");
    assert_eq!(jump.fill, theme::panel(), "no accent fill");
    assert_ne!(jump.fill, theme::accent());
    assert!((jump.rect[0] + jump.rect[2] - (column[0] + column[2])).abs() < 1.5,
        "the control sits at the transcript column's right edge: {:?} vs {:?}", jump.rect, column);
    assert!(jump.rect[1] + jump.rect[3] <= viewport[1] + viewport[3] - 20.0,
        "clear of the 20pt bottom edge fade: {:?} in {:?}", jump.rect, viewport);
    assert!(jump.rect[1] + jump.rect[3] <= composer[1] + 0.5,
        "above the composer, never over it: {:?} vs {:?}", jump.rect, composer);
    assert!(jump.rect[3] <= 30.0, "a small affordance: {:?}", jump.rect);
    assert!(!runtime.state.transcript_at_bottom());

    // Keyboard reach: Tab reaches the control and Enter returns to the newest entry.
    let mut reached = false;
    for _ in 0..40 {
        runtime.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        frame(&mut runtime);
        if element(&runtime, "jump-to-latest").is_some_and(|el| el.focused) {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the jump control without walking every entry");
    runtime.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(&mut runtime);
    assert!(element(&runtime, "jump-to-latest").is_none(), "at the bottom the control hides again");
    assert!(element(&runtime, "entry-e999").is_some(), "the newest entry is built at the bottom");
    assert!(element(&runtime, "entry-e0").is_none(), "the virtualized window returned to the tail");
    let newest = rect(&runtime, "entry-e999");
    let viewport = rect(&runtime, scroll);
    assert!(newest[1] + newest[3] <= viewport[1] + viewport[3] + 1.0 && newest[1] >= viewport[1] - 1.0,
        "the newest entry sits inside the viewport: {:?} in {:?}", newest, viewport);
    assert!(runtime.state.transcript_at_bottom(), "the transcript reads at its bottom again");

    // Pointer path: the press glides back to the bottom and the control hides when it lands.
    scroll_to(&mut runtime, scroll, 0.0);
    assert!(element(&runtime, "jump-to-latest").is_some(), "scrolled to the top again");
    runtime.click("jump-to-latest");
    let mut landed = false;
    for _ in 0..180 {
        frame(&mut runtime);
        if element(&runtime, "jump-to-latest").is_none()
            && element(&runtime, "entry-e999").is_some()
        {
            landed = true;
            break;
        }
    }
    assert!(landed, "the glide lands at the bottom and hides the control");
    assert!(runtime.state.transcript_at_bottom());
}

#[test]
fn wheel_scrolling_over_the_transcript_still_works_with_the_jump_layer() {
    let mut runtime = scene(long_entries(80), LiveView::default(), (1080.0, 720.0));
    let scroll = "conversation-scroll-reading-thread";
    let viewport = rect(&runtime, scroll);
    assert!(element(&runtime, "jump-to-latest").is_none(), "starts at the bottom");
    runtime.wheel(viewport[0] + viewport[2] / 2.0, viewport[1] + viewport[3] / 2.0, 400.0);
    settle(&mut runtime);
    assert!(element(&runtime, "jump-to-latest").is_some(), "the wheel scrolls up through the overlay and shows the control");
}
