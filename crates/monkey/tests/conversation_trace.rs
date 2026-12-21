//! Wave 2a conversation trace polish and the item-6 row/rail states, headless: the working
//! header's duration and reduced-motion behaviour, thought/tool trace rows toggling by mouse
//! and keyboard with their expanded content, the terminal block's optional footer, hover and
//! focus affordances, and the rail/session/tab row states.

use std::sync::Arc;

use monkey::demo;
use monkey::state::{
    CaptainView, EntryView, Link, LiveView, Page, PartView, State, ThreadView, TurnState,
};
use monkey::theme;
use monkey::view::view;
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn element(runtime: &Runtime<State>, key: &str) -> ElementInfo {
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

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..80 {
        if !runtime.frame(1.0 / 60.0) && runtime.wake_deadline().is_none() {
            break;
        }
    }
}

fn frames(runtime: &mut Runtime<State>, count: usize) {
    for _ in 0..count {
        runtime.frame(1.0 / 60.0);
    }
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn key_event(key: Key) -> KeyEvent {
    KeyEvent { key, mods: Mods::default() }
}

fn press(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(key_event(key));
    runtime.frame(0.0);
    settle(runtime);
}

fn focus(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|_, tx| tx.focus_when_shown(key.to_string(), true));
    runtime.frame(0.0);
    frames(runtime, 4);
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

fn thinking_scene(state: &mut State) {
    demo::thinking_fixture_scene(state);
    let thread = thread_mut(state, "thinking-thread");
    if let Some(work) = thread.live.works.first_mut() {
        work.started_at = Some(monkey::state::now_ms().saturating_sub(19_000));
    }
}

fn root_thinking_scene(state: &mut State) {
    thinking_scene(state);
    let owner = state.snapshot.captains.iter()
        .find(|captain| captain.threads.iter().any(|thread| thread.id == "thinking-thread"))
        .unwrap();
    state.snapshot.home.root_bot = owner.id.clone();
}

#[test]
fn root_progress_is_only_shown_while_the_turn_is_confirmed_running() {
    let mut runtime = scene((1440.0, 900.0), root_thinking_scene);
    assert_eq!(element(&runtime, "entry-live-answer-working").text.as_deref(), Some("One sec, I’m on it…"));
    assert!(!drawn(&runtime, "entry-live-answer-working-dots"));
    runtime.update(|state, tx| {
        state.daemon_offline = true;
        tx.instant();
    });
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "entry-live-answer-working"));
    assert!(drawn(&runtime, "entry-live-answer-unconfirmed"));
}

/// The working header reads its duration from the wire's real start, ticks with the wall
/// clock, and disappears cleanly when the turn settles; reduced motion keeps a still ellipsis.
#[test]
fn working_header_ticks_from_the_real_start_and_clears_on_settle() {
    let mut runtime = scene((1440.0, 900.0), thinking_scene);
    let working = element(&runtime, "entry-live-answer-working");
    assert_eq!(working.text.as_deref(), Some("Working for 19s"));
    let dots = element(&runtime, "entry-live-answer-working-dots");
    assert_eq!(dots.text.as_deref(), Some("⋯"));
    assert!(dots.loop_phase.is_some(), "the ellipsis is a continuous quiet loop");
    let attribution = element(&runtime, "entry-live-answer-attribution").rect;

    runtime.update(|state, tx| {
        let thread = thread_mut(state, "thinking-thread");
        thread.live.works[0].started_at = Some(monkey::state::now_ms().saturating_sub(65_000));
        tx.instant();
    });
    runtime.frame(0.0);
    assert_eq!(
        element(&runtime, "entry-live-answer-working").text.as_deref(),
        Some("Working for 1m 5s"),
        "the duration reads from started_at, not a counter"
    );
    assert_eq!(
        element(&runtime, "entry-live-answer-attribution").rect,
        attribution,
        "the duration ticks without moving the attribution line"
    );

    runtime.update(|state, tx| {
        let thread = thread_mut(state, "thinking-thread");
        thread.live = LiveView::default();
        thread.entries.push(EntryView {
            id: "live-answer".into(),
            role: "captain".into(),
            parts: vec![PartView::Text("The eviction pool gives way first.".into())],
            route: None,
            reply_to: None,
            duration_ms: None,
        });
        tx.instant();
    });
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "entry-live-answer-working"), "no stale Working line settles");
    assert!(!drawn(&runtime, "entry-live-answer-working-dots"));
    assert!(shown(&runtime).contains("The eviction pool gives way first."));

    let mut reduced_state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    reduced_state.snapshot = demo::snapshot();
    reduced_state.fixture = true;
    thinking_scene(&mut reduced_state);
    let mut reduced = Runtime::new(reduced_state, view, (1440.0, 900.0), Env::new(true, 1.0));
    reduced.set_system_reduced_motion(true);
    reduced.frame(0.0);
    assert!(reduced.state.view_reduced_motion());
    let still = element(&reduced, "entry-live-answer-working-dots");
    assert_eq!(still.text.as_deref(), Some("⋯"));
    assert!(still.loop_phase.is_none(), "reduced motion keeps the ellipsis still");
}

/// A trace row is a real button: its label and expanded state are exposed, mouse and keyboard
/// both toggle it, hover/focus brightens the label and reveals the chevron without moving it,
/// and the expanded block keeps its place under the row.
#[test]
fn trace_rows_toggle_by_mouse_and_keyboard_and_show_their_expanded_content() {
    let mut runtime = scene((1440.0, 900.0), thinking_scene);
    let thinking_header = element(&runtime, "entry-live-answer-thinking-header");
    assert_eq!(thinking_header.role, "button");
    assert_eq!(thinking_header.expanded, Some(false));
    assert!(
        thinking_header.label.as_deref().is_some_and(|label| label.contains("thinking")),
        "the row's accessible name says what it opens"
    );
    let resting_rect = thinking_header.rect;
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header-chevron").opacity, 0.0);

    let center = [resting_rect[0] + resting_rect[2] / 2.0, resting_rect[1] + resting_rect[3] / 2.0];
    runtime.pointer_move(center[0], center[1]);
    frames(&mut runtime, 16);
    let hovered = element(&runtime, "entry-live-answer-thinking-header-chevron");
    assert!(hovered.opacity > 0.9, "hover reveals the quiet chevron: {}", hovered.opacity);
    assert_eq!(
        element(&runtime, "entry-live-answer-thinking-header").rect,
        resting_rect,
        "hover never shifts the row"
    );
    runtime.pointer_leave();
    frames(&mut runtime, 16);
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header-chevron").opacity, 0.0);

    focus(&mut runtime, "entry-live-answer-thinking-header");
    assert!(element(&runtime, "entry-live-answer-thinking-header").focused);
    let focused_chevron = element(&runtime, "entry-live-answer-thinking-header-chevron");
    assert!(focused_chevron.opacity > 0.9, "keyboard focus shows the same affordance");
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header").rect, resting_rect);

    press(&mut runtime, Key::Text(" ".into()));
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header").expanded, Some(true));
    let thought = element(&runtime, "entry-live-answer-thinking-text");
    assert_eq!(thought.text_color, Some(theme::muted()));
    assert_eq!(thought.text_style.as_ref().expect("type").size, 13.0);
    assert_eq!(thought.inset[0], 26.0, "expanded thought prose is indented under its row");

    click(&mut runtime, "entry-live-answer-thinking-header");
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header").expanded, Some(false));
    assert!(!drawn(&runtime, "entry-live-answer-thinking-text"));

    // Tool run: the counts row opens its per-call trace rows; each call opens the terminal.
    click(&mut runtime, "entry-live-answer-tools-header");
    let tool_header = element(&runtime, "live-tool-call-soak-header");
    assert_eq!(tool_header.role, "button");
    assert_eq!(tool_header.expanded, Some(false));
    assert!(
        tool_header.label.as_deref().is_some_and(|label| label.contains("bash")),
        "the tool row's accessible name names the call"
    );
    assert_eq!(
        element(&runtime, "live-tool-call-soak-command").text.as_deref(),
        Some("bash · tail -n 200 /var/log/queue/soak.err")
    );
    focus(&mut runtime, "live-tool-call-soak-header");
    press(&mut runtime, Key::Enter);
    assert_eq!(element(&runtime, "live-tool-call-soak-header").expanded, Some(true));
    let terminal = element(&runtime, "live-tool-call-soak-output-terminal");
    assert_eq!(terminal.fill, theme::raised());
    assert_eq!(terminal.border_color, Some(theme::line()));
    assert_eq!(element(&runtime, "live-tool-call-soak-output-prompt").text.as_deref(), Some("$"));
    assert_eq!(
        element(&runtime, "live-tool-call-soak-output-command").text.as_deref(),
        Some("tail -n 200 /var/log/queue/soak.err")
    );
    assert_eq!(
        element(&runtime, "live-tool-call-soak-output-out-38").text.as_deref(),
        Some("00:04:31.556 WARN eviction pool saturated: 12,000/12,000 idle=3,204")
    );
    assert_eq!(
        element(&runtime, "live-tool-call-soak-output-clamp").text.as_deref(),
        Some("… 38 lines above · Show all 40")
    );
    assert!(!drawn(&runtime, "live-tool-call-soak-output-footer"), "no invented exit or duration");

    click(&mut runtime, "live-tool-call-soak-header");
    assert_eq!(element(&runtime, "live-tool-call-soak-header").expanded, Some(false));
    assert!(!drawn(&runtime, "live-tool-call-soak-output-terminal"));
}

/// The terminal block carries the command, stdout and a footer only for the exit code and
/// duration the wire actually sent; a call without them has no footer and no duration.
#[test]
fn terminal_block_renders_exit_and_duration_only_when_the_payload_has_them() {
    let mut runtime = scene((1440.0, 900.0), |state| {
        demo::busy_tools_fixture_scene(state);
        state.expanded_tools.push("tool-group-tool-1-tools".into());
        state.expanded_tools.push("part-tool-1-0-row".into());
        state.expanded_tools.push("part-tool-2-0-row".into());
    });
    let thread = thread_mut(&mut runtime.state, "busy-tools-thread");
    let tool2 = thread
        .entries
        .iter_mut()
        .flat_map(|entry| entry.parts.iter_mut())
        .find_map(|part| match part {
            PartView::Tool { call, exit_code, duration_ms, .. } if call == "call-tool-2" => {
                *exit_code = None;
                *duration_ms = None;
                Some(())
            }
            _ => None,
        });
    assert!(tool2.is_some());
    runtime.update(|_, tx| tx.instant());
    runtime.frame(0.05);

    assert_eq!(
        element(&runtime, "part-tool-1-0-duration").text.as_deref(),
        Some("0.7s"),
        "the tool row shows the wire's duration at its right"
    );
    let terminal = element(&runtime, "part-tool-1-0-output-terminal");
    assert_eq!(terminal.fill, theme::raised());
    assert_eq!(terminal.border_color, Some(theme::line()));
    assert_eq!(element(&runtime, "part-tool-1-0-output-prompt").text.as_deref(), Some("$"));
    assert_eq!(
        element(&runtime, "part-tool-1-0-output-command").text.as_deref(),
        Some("cargo test --workspace")
    );
    assert_eq!(
        element(&runtime, "part-tool-1-0-output-out-0").text.as_deref(),
        Some("test result: ok. 377 passed")
    );
    assert_eq!(element(&runtime, "part-tool-1-0-output-exit").text.as_deref(), Some("exit 0"));
    assert_eq!(element(&runtime, "part-tool-1-0-output-exit").text_color, Some(theme::success()));
    assert_eq!(element(&runtime, "part-tool-1-0-output-duration").text.as_deref(), Some("0.7s"));

    assert!(!drawn(&runtime, "part-tool-2-0-duration"), "no duration, no number");
    assert!(!drawn(&runtime, "part-tool-2-0-output-footer"), "no exit or duration, no footer");
    assert!(!drawn(&runtime, "part-tool-2-0-output-exit"));
    assert!(!drawn(&runtime, "part-tool-2-0-output-duration"));
}

/// The rail defaults closed, collapses to one small top-left toggle that is keyboard
/// reachable, reflows Home and the centred conversation to the remaining width, and remembers
/// its open state while the window lives.
#[test]
fn rail_defaults_expanded_and_collapses_from_a_remembered_keyboard_control() {
    let fresh = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    assert!(!fresh.rail_open, "the bot rail starts closed");

    let mut runtime = scene((1440.0, 900.0), |state| {
        demo::attention_threads_fixture_scene(state);
        state.open_thread("worst-thread");
        state.rail_open = true;
    });
    assert_eq!(element(&runtime, "rail").rect[2], theme::RAIL_W);
    let main_open = element(&runtime, "main").rect[2];
    let column_open = element(&runtime, "transcript-column").rect;
    assert_eq!(column_open[2], theme::MEASURE, "the conversation column stays 600pt");
    let centre_open = column_open[0] + column_open[2] / 2.0;
    let main_centre_open = element(&runtime, "main").rect[0] + main_open / 2.0;
    assert!(
        (centre_open - main_centre_open).abs() < 2.0,
        "the conversation stays centred in the remaining width: {centre_open} vs {main_centre_open}"
    );

    click(&mut runtime, "titlebar-bots");
    assert!(!drawn(&runtime, "rail"), "collapse removes the rail entirely");
    assert_eq!(element(&runtime, "titlebar-bots").label.as_deref(), Some("Open bots sidebar"));
    assert_eq!(element(&runtime, "titlebar-bots").expanded, Some(false));
    let main_collapsed = element(&runtime, "main").rect[2];
    assert!(
        main_collapsed >= main_open + theme::RAIL_W - 1.0,
        "content reflows to the full width: {main_open} -> {main_collapsed}"
    );
    let column_collapsed = element(&runtime, "transcript-column").rect;
    assert_eq!(column_collapsed[2], theme::MEASURE);
    let main_rect = element(&runtime, "main").rect;
    assert!((column_collapsed[0] + column_collapsed[2] / 2.0 - (main_rect[0] + main_rect[2] / 2.0)).abs() < 2.0);

    // Home stays full width in the same collapsed state.
    runtime.state.go_home();
    runtime.update(|_, tx| tx.instant());
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "rail"), "the collapsed state is remembered across navigation");
    assert_eq!(element(&runtime, "main").rect[2], main_collapsed);

    // Keyboard reaches the small toggle and opens the rail again.
    focus(&mut runtime, "titlebar-bots");
    press(&mut runtime, Key::Enter);
    assert!(drawn(&runtime, "rail"), "Enter on the toggle opens the rail");
    assert_eq!(element(&runtime, "titlebar-bots").label.as_deref(), Some("Close bots sidebar"));
    assert_eq!(element(&runtime, "rail").rect[2], theme::RAIL_W);
    assert_eq!(element(&runtime, "main").rect[2], main_open);

    // Space closes it too and reopening keeps the state during the window.
    focus(&mut runtime, "titlebar-bots");
    press(&mut runtime, Key::Text(" ".into()));
    assert!(!drawn(&runtime, "rail"));
    runtime.state.open_thread("worst-thread");
    runtime.update(|_, tx| tx.instant());
    runtime.frame(0.05);
    assert!(!drawn(&runtime, "rail"));
}

/// Rail bot rows, conversation tabs and Work session rows get the rounded raised hover/focus
/// fill with a brightened, underlined label; unread weight belongs only to rows that list real
/// threads, and the session metadata line uses only fields the thread brief carries.
#[test]
fn rows_show_hover_focus_underlines_and_unread_weight_only_on_thread_rows() {
    let mut runtime = scene((1440.0, 900.0), |state| {
        demo::attention_threads_fixture_scene(state);
        state.page = Page::Work;
    });

    // Rail bot row hover and focus.
    let bot = element(&runtime, "bot-quality-lead");
    assert_eq!(bot.role, "button");
    assert!(bot.focusable);
    let before = bot.rect;
    let bot_rect = bot.rect;
    runtime.pointer_move(bot_rect[0] + bot_rect[2] / 2.0, bot_rect[1] + bot_rect[3] / 2.0);
    frames(&mut runtime, 16);
    assert!(
        element(&runtime, "bot-quality-lead-underline").opacity > 0.9,
        "hover underlines the rail row label"
    );
    assert_eq!(element(&runtime, "bot-quality-lead").rect, before, "no layout shift");
    runtime.pointer_leave();
    frames(&mut runtime, 16);
    assert_eq!(element(&runtime, "bot-quality-lead-underline").opacity, 0.0);
    focus(&mut runtime, "bot-quality-lead");
    assert!(element(&runtime, "bot-quality-lead").focused);
    assert!(element(&runtime, "bot-quality-lead-underline").opacity > 0.9);
    assert_eq!(element(&runtime, "bot-quality-lead-name").text_style.as_ref().expect("type").size, 13.0);

    // Work session rows: unread is bold and brighter; read is normal and muted.
    let unread_name = element(&runtime, "work-thread-worst-thread-name");
    let read_name = element(&runtime, "work-thread-py-thread-name");
    assert_eq!(unread_name.text_style.as_ref().expect("type").weight, 600.0);
    assert_eq!(unread_name.text_color, Some(theme::text()));
    assert_eq!(read_name.text_style.as_ref().expect("type").weight, 400.0);
    assert_eq!(read_name.text_color, Some(theme::muted()));
    let meta = element(&runtime, "work-thread-worst-thread-meta");
    let meta_text = meta.text.unwrap_or_default();
    assert!(meta_text.contains("12:02"), "the real last-message stamp is kept: {meta_text}");
    assert!(!meta_text.to_lowercase().contains("model"), "no invented model field: {meta_text}");
    assert!(!meta_text.to_lowercase().contains("lock"), "no invented lock field: {meta_text}");

    let row_rect = element(&runtime, "work-thread-worst-thread").rect;
    runtime.pointer_move(row_rect[0] + 20.0, row_rect[1] + row_rect[3] / 2.0);
    frames(&mut runtime, 16);
    assert!(element(&runtime, "work-thread-worst-thread-underline").opacity > 0.9);
    assert_eq!(element(&runtime, "work-thread-worst-thread").rect, row_rect);
    runtime.pointer_leave();
    frames(&mut runtime, 16);

    // Conversation-tab titles carry unread weight only when the wire says unread.
    assert_eq!(
        element(&runtime, "conversation-tab-worst-thread-title").text_style.as_ref().expect("type").weight,
        600.0
    );
    assert_eq!(
        element(&runtime, "conversation-tab-worst-thread-title").text_color,
        Some(theme::text())
    );
    assert_eq!(
        element(&runtime, "conversation-tab-live-thread-title").text_style.as_ref().expect("type").weight,
        500.0
    );
    assert_eq!(
        element(&runtime, "conversation-tab-live-thread-title").text_color,
        Some(theme::muted())
    );
    let tab_rect = element(&runtime, "conversation-tab-live-thread").rect;
    runtime.pointer_move(tab_rect[0] + tab_rect[2] / 2.0, tab_rect[1] + tab_rect[3] / 2.0);
    frames(&mut runtime, 16);
    assert!(element(&runtime, "conversation-tab-live-thread-underline").opacity > 0.9);
    assert_eq!(element(&runtime, "conversation-tab-live-thread").rect, tab_rect);
}

/// Expanding a trace row deep in a long virtualized timeline keeps the list virtualized and
/// its keys unique, with the opened block drawn under its row.
#[test]
fn expanded_tool_rows_keep_the_virtualized_timeline_stable() {
    let mut entries = Vec::new();
    for index in 0..80 {
        entries.push(EntryView {
            id: format!("tool-{index}"),
            role: "captain".into(),
            parts: vec![PartView::Tool {
                call: format!("call-{index}"),
                name: "bash".into(),
                command: format!("bash · run step {index}"),
                output: vec![format!("output {index}")],
                done: true,
                exit_code: None,
                duration_ms: None,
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
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = "trace-long".into();
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "trace-bot".into(),
        name: "Trace bot".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: "trace-long".into(),
            title: String::new(),
            entries,
            live: LiveView::default(),
        }],
    });
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);

    let before_keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .collect();
    assert!(before_keys.len() < 600, "the long thread stays windowed: {}", before_keys.len());

    click(&mut runtime, "tool-group-tool-79-tools-header");
    assert!(drawn(&runtime, "part-tool-79-0-header"));
    click(&mut runtime, "part-tool-79-0-header");
    assert!(drawn(&runtime, "part-tool-79-0-output-terminal"));
    assert_eq!(
        element(&runtime, "part-tool-79-0-output-command").text.as_deref(),
        Some("run step 79")
    );
    assert!(!drawn(&runtime, "tool-group-tool-10-tools-header"), "far rows stay unmounted");

    let mut keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .collect();
    let total = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), total, "expanded rows keep every active key unique");
}
