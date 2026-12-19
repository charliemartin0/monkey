//! Thinking folds and tool-call counting, headless: the window's own motion state and the
//! real wire shapes the fixtures copy. The fixtures are hand-built states, never a live daemon.

use std::sync::Arc;

use monkey::demo;
use monkey::state::{
    CaptainView, ConversationDispatch, DispatchProgress, EntryView, Link, LiveToolView, Page,
    PartView, State, ThreadView, TurnState, WorkLive,
};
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

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..60 {
        runtime.frame(1.0 / 60.0);
    }
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
}

/// Expand and collapse are one spring with real in-between frames, and a reverse mid-flight
/// turns the same spring around without snapping to either end.
#[test]
fn thinking_expand_and_collapse_are_animated_and_interruptible() {
    let mut runtime = scene(demo::thinking_fixture_scene);
    let collapsed_fold = element(&runtime, "entry-live-answer-thinking").rect[3];
    let collapsed_answer = element(&runtime, "part-live-answer-0").rect[1];
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header").expanded, Some(false));

    click(&mut runtime, "entry-live-answer-thinking-header");
    runtime.frame(1.0 / 60.0);
    runtime.frame(1.0 / 60.0);
    let opening = element(&runtime, "entry-live-answer-thinking").rect[3];
    let opening_answer = element(&runtime, "part-live-answer-0").rect[1];
    assert!(
        opening > collapsed_fold + 0.5,
        "the fold grows from its collapsed height: {collapsed_fold} -> {opening}"
    );
    assert!(
        opening_answer > collapsed_answer + 0.5,
        "the answer moves down as the thinking opens: {collapsed_answer} -> {opening_answer}"
    );
    assert!(drawn(&runtime, "entry-live-answer-thinking-text"));

    settle(&mut runtime);
    let expanded_fold = element(&runtime, "entry-live-answer-thinking").rect[3];
    let expanded_answer = element(&runtime, "part-live-answer-0").rect[1];
    assert!(
        expanded_fold > opening + 0.5,
        "the opening was mid-flight, not a snap: {opening} -> {expanded_fold}"
    );
    assert!(expanded_answer > opening_answer + 0.5);

    click(&mut runtime, "entry-live-answer-thinking-header");
    runtime.frame(1.0 / 60.0);
    runtime.frame(1.0 / 60.0);
    let closing = element(&runtime, "entry-live-answer-thinking").rect[3];
    assert!(
        closing < expanded_fold - 0.5 && closing > collapsed_fold + 0.5,
        "collapsing glides back: {expanded_fold} -> {closing} -> {collapsed_fold}"
    );
    // Reverse mid-flight: the same spring carries the velocity it had, turns around, and
    // climbs back — never snapping to either end between frames.
    click(&mut runtime, "entry-live-answer-thinking-header");
    assert_eq!(element(&runtime, "entry-live-answer-thinking-header").expanded, Some(true));
    let mut heights = Vec::new();
    for _ in 0..30 {
        runtime.frame(1.0 / 60.0);
        heights.push(element(&runtime, "entry-live-answer-thinking").rect[3]);
    }
    assert!(
        heights[0] > collapsed_fold + 0.5 && heights[0] < expanded_fold - 0.5,
        "the reverse starts where the fold was, not at an end: {closing} -> {}",
        heights[0]
    );
    assert!(
        heights.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 25.0),
        "no single frame jumps: {heights:?}"
    );
    assert!(
        heights.iter().any(|height| *height > closing + 0.5),
        "the interrupted close turns around and climbs: {closing} -> {heights:?}"
    );
    settle(&mut runtime);
    assert!((element(&runtime, "entry-live-answer-thinking").rect[3] - expanded_fold).abs() < 0.5);
}

fn append_thought(state: &mut State, extra: &str) {
    let thread = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "thinking-thread")
        .expect("the fixture thread");
    if let Some(work) = thread.live.works.first_mut() {
        work.thinking.push_str(extra);
    }
}

/// Collapsed, the teaser updates its word count without moving the row or leaking the words.
/// Expanded, new thought words fade in and the block grows between frames instead of jumping.
#[test]
fn streamed_thoughts_populate_smoothly_collapsed_and_expanded() {
    let mut runtime = scene(demo::thinking_fixture_scene);
    let collapsed_header = element(&runtime, "entry-live-answer-thinking-header").rect;
    let collapsed_answer = element(&runtime, "part-live-answer-0").rect[1];
    assert_eq!(
        element(&runtime, "entry-live-answer-thinking-caption").text.as_deref(),
        Some("Thinking · 24 words")
    );

    runtime.update(|state, _| append_thought(state, " The keepalive is the second limit."));
    runtime.frame(1.0 / 60.0);
    assert_eq!(
        element(&runtime, "entry-live-answer-thinking-caption").text.as_deref(),
        Some("Thinking · 30 words"),
        "the collapsed teaser follows the stream"
    );
    let after_header = element(&runtime, "entry-live-answer-thinking-header").rect;
    let after_answer = element(&runtime, "part-live-answer-0").rect[1];
    assert_eq!(after_header, collapsed_header, "the collapsed hint does not jump");
    assert!((after_answer - collapsed_answer).abs() < 0.01, "nor the answer under it");
    assert!(!drawn(&runtime, "entry-live-answer-thinking-text"));
    assert!(!shown(&runtime).contains("keepalive is the second limit"));

    click(&mut runtime, "entry-live-answer-thinking-header");
    settle(&mut runtime);
    let before_top = element(&runtime, "part-live-answer-0").rect[1];
    let before_fold = element(&runtime, "entry-live-answer-thinking").rect[3];
    let extra = " The retry backoff is converging with jitter, but the connection table says the eviction pool saturates first, and the 65-second keepalive is what keeps 2,900 of those descriptors idle. Hold the count against the keepalive before naming the limit.";
    runtime.update(|state, _| append_thought(state, extra));
    runtime.frame(1.0 / 60.0);
    let text = element(&runtime, "entry-live-answer-thinking-text");
    assert!(
        text.text.as_deref().is_some_and(|line| line.contains("65-second keepalive")),
        "the newly streamed words are in the block"
    );
    assert!(text.revealing, "new thought words are fading in, not appearing in chunks");
    let mid_top = element(&runtime, "part-live-answer-0").rect[1];
    let mid_fold = element(&runtime, "entry-live-answer-thinking").rect[3];
    assert!(mid_fold >= before_fold, "the fold only grows: {before_fold} -> {mid_fold}");
    assert!(
        mid_top >= before_top,
        "the answer moves down, never up: {before_top} -> {mid_top}"
    );
    settle(&mut runtime);
    let final_top = element(&runtime, "part-live-answer-0").rect[1];
    let final_fold = element(&runtime, "entry-live-answer-thinking").rect[3];
    assert!(
        final_fold > before_fold + 10.0,
        "the added thought lines grow the block: {before_fold} -> {final_fold}"
    );
    assert!(
        mid_fold < final_fold - 0.5,
        "the first frame was mid-glide, not a snap: {mid_fold} vs {final_fold}"
    );
    assert!(final_top > before_top + 0.5);
    assert!(
        !element(&runtime, "entry-live-answer-thinking-text").revealing,
        "the reveal settles once its words have arrived"
    );
}

fn push_counting_tools(runtime: &mut Runtime<State>, names: &[&str]) {
    for name in names {
        let name = (*name).to_string();
        runtime.update(move |state, _| {
            let thread = state
                .snapshot
                .captains
                .iter_mut()
                .flat_map(|captain| captain.threads.iter_mut())
                .find(|thread| thread.id == "counting-thread")
                .expect("the counting fixture thread");
            let work = thread.live.works.first_mut().expect("the live work");
            let position = work.tools.len();
            work.tools.push(LiveToolView {
                call: format!("count-call-{position}-{name}"),
                name: name.clone(),
                summary: format!("summary for {name}"),
                tail: Vec::new(),
                lines: 0,
                done: true,
                duration_ms: None,
                exit_code: None,
                status: None,
            });
        });
        runtime.frame(1.0 / 60.0);
    }
}

/// Counts come from the real tool names that arrive, tick up as calls arrive, and invent no
/// kind or cap. Per-call detail stays collapsed until asked for.
#[test]
fn tool_counts_increment_from_real_tool_events() {
    let mut runtime = scene(|state| {
        demo::tool_counting_fixture_scene(state);
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "counting-thread")
            .expect("the counting fixture thread");
        let work = thread.live.works.first_mut().expect("the live work");
        work.tools.clear();
        work.thinking = "Reading the queue.".into();
        work.text = "Working.".into();
        state.expanded_tools.retain(|key| key != "entry-live-count-tools");
    });
    assert!(!drawn(&runtime, "entry-live-count-tools-counts"), "no calls, no summary");

    let steps: &[(&str, &str)] = &[
        ("bash", "bash × 1"),
        ("read", "bash × 1 · read × 1"),
        ("bash", "bash × 2 · read × 1"),
        ("grep", "bash × 2 · read × 1 · grep × 1"),
        ("edit", "bash × 2 · read × 1 · grep × 1 · edit × 1"),
        ("read", "bash × 2 · read × 2 · grep × 1 · edit × 1"),
        ("bash", "bash × 3 · read × 2 · grep × 1 · edit × 1"),
        ("custom_tool", "bash × 3 · read × 2 · grep × 1 · edit × 1 · custom_tool × 1"),
    ];
    for (step, (name, expected)) in steps.iter().enumerate() {
        push_counting_tools(&mut runtime, &[name]);
        let counts = element(&runtime, "entry-live-count-tools-counts");
        assert_eq!(counts.text.as_deref(), Some(*expected), "after {step} events");
        assert_eq!(counts.text_color, Some(theme::muted()));
        assert_eq!(counts.text_style.as_ref().expect("type").size, 13.0, "trace-row ink");
        let header = element(&runtime, "entry-live-count-tools-header");
        assert_eq!(header.expanded, Some(false), "detail remains collapsed");
        assert_eq!(header.role, "button");
        assert!(
            !drawn(&runtime, &format!("live-tool-count-call-{step}-{name}")),
            "no call row is drawn while collapsed"
        );
    }

    click(&mut runtime, "entry-live-count-tools-header");
    settle(&mut runtime);
    assert_eq!(element(&runtime, "entry-live-count-tools-header").expanded, Some(true));
    assert_eq!(
        element(&runtime, "live-tool-count-call-0-bash-command").text.as_deref(),
        Some("bash · summary for bash")
    );
    assert_eq!(
        element(&runtime, "live-tool-count-call-7-custom_tool-command").text.as_deref(),
        Some("custom_tool · summary for custom_tool")
    );
    assert_eq!(
        element(&runtime, "entry-live-count-tools-counts").text.as_deref(),
        Some("bash × 3 · read × 2 · grep × 1 · edit × 1 · custom_tool × 1"),
        "counts stay put while detail is open"
    );
}

/// Settling freezes the counts in the stored transcript and keeps the per-call detail one
/// expansion away.
#[test]
fn settled_tool_counts_freeze_and_detail_opens() {
    let mut runtime = scene(|state| {
        demo::tool_counting_fixture_scene(state);
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "counting-thread")
            .expect("the counting fixture thread");
        thread.live.works[0].tools = vec![
            LiveToolView {
                call: "c1".into(),
                name: "bash".into(),
                summary: "rg -n 'eviction' /var/log/queue/soak.err".into(),
                ..Default::default()
            },
            LiveToolView {
                call: "c2".into(),
                name: "read".into(),
                summary: "crates/queue/src/retry.rs".into(),
                ..Default::default()
            },
            LiveToolView {
                call: "c3".into(),
                name: "bash".into(),
                summary: "tail -n 200 /var/log/queue/soak.err".into(),
                ..Default::default()
            },
        ];
        thread.live.works[0].text = "Reading the queue.".into();
    });
    let live_line = "bash × 2 · read × 1";
    assert_eq!(
        element(&runtime, "entry-live-count-tools-counts").text.as_deref(),
        Some(live_line)
    );

    runtime.update(|state, tx| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "counting-thread")
            .expect("the counting fixture thread");
        thread.live.works.clear();
        thread.live.streaming = false;
        thread.live.state = TurnState::Idle;
        for (index, (name, command)) in [
            ("bash", "bash · rg -n 'eviction' /var/log/queue/soak.err"),
            ("read", "read · crates/queue/src/retry.rs"),
            ("bash", "bash · tail -n 200 /var/log/queue/soak.err"),
        ]
        .iter()
        .enumerate()
        {
            thread.entries.push(EntryView {
                id: format!("stored-{index}"),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: format!("c{index}"),
                    name: (*name).into(),
                    command: (*command).into(),
                    output: vec![format!("{name} line {index}")],
                    done: true,
                    exit_code: None, duration_ms: None,
                    status: None,
                }],

                route: None,
                reply_to: None,
                duration_ms: None,
            });
        }
        thread.entries.push(EntryView {
            id: "stored-answer".into(),
            role: "captain".into(),
            parts: vec![PartView::Text("The eviction pool gives way first.".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        tx.instant();
    });
    runtime.frame(0.05);

    assert!(!drawn(&runtime, "entry-live-count-tools-counts"), "the live row is gone");
    let settled = element(&runtime, "tool-group-stored-0-tools-counts");
    assert_eq!(settled.text.as_deref(), Some(live_line), "counts freeze at settle");
    assert_eq!(settled.text_color, Some(theme::muted()));
    assert_eq!(
        element(&runtime, "tool-group-stored-0-tools-header").expanded,
        Some(false),
        "detail starts closed at settle"
    );
    assert!(
        !drawn(&runtime, "part-stored-0-0-command"),
        "the stored calls are not one row each"
    );
    assert!(shown(&runtime).contains("The eviction pool gives way first."));

    click(&mut runtime, "tool-group-stored-0-tools-header");
    settle(&mut runtime);
    assert_eq!(element(&runtime, "tool-group-stored-0-tools-header").expanded, Some(true));
    assert_eq!(
        element(&runtime, "part-stored-0-0-command").text.as_deref(),
        Some("bash · rg -n 'eviction' /var/log/queue/soak.err")
    );
    assert_eq!(
        element(&runtime, "part-stored-1-0-command").text.as_deref(),
        Some("read · crates/queue/src/retry.rs")
    );
    assert_eq!(
        element(&runtime, "part-stored-2-0-command").text.as_deref(),
        Some("bash · tail -n 200 /var/log/queue/soak.err")
    );
    assert_eq!(
        element(&runtime, "tool-group-stored-0-tools-counts").text.as_deref(),
        Some(live_line),
        "opening the detail never changes the frozen counts"
    );
}

fn two_tool_thread(id: &str) -> ThreadView {
    ThreadView {
        id: id.into(),
        title: String::new(),
        entries: vec![
            EntryView {
                id: format!("{id}-tool-1"),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: "c1".into(),
                    name: "bash".into(),
                    command: "bash · cargo test".into(),
                    output: vec!["ok".into()],
                    done: true,
                    exit_code: None, duration_ms: None,
                    status: None,
                }],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: format!("{id}-tool-2"),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: "c2".into(),
                    name: "read".into(),
                    command: "read · crates/monkey/src/view.rs".into(),
                    output: vec!["fn view".into()],
                    done: true,
                    exit_code: None, duration_ms: None,
                    status: None,
                }],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: format!("{id}-answer"),
                role: "captain".into(),
                parts: vec![PartView::Text("The answer.".into())],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ],
        live: Default::default(),
    }
}

/// Root, bot and dispatch rows draw the same activity summary from the same real names.
#[test]
fn root_bot_and_dispatch_share_the_activity_summary() {
    let mut runtime = scene(|state| {
        state.page = Page::Thread;
        state.thread = "root-tools".into();
        state.rail_open = false;
        let root_thread = two_tool_thread("root-tools");
        if let Some(root) = state.snapshot.bots.iter_mut().find(|bot| bot.kind == monkey::state::BotKind::Root) {
            root.thread = Some(root_thread.id.clone());
        }
        state.snapshot.captains.push(CaptainView {
            id: "monkey".into(),
            name: "monkey".into(),
            turn: TurnState::Idle,
            threads: vec![root_thread],
        });
        state.snapshot.captains.push(CaptainView {
            id: "bot-owner".into(),
            name: "bot".into(),
            turn: TurnState::Idle,
            threads: vec![two_tool_thread("bot-tools")],
        });
    });
    let root_counts = element(&runtime, "tool-group-root-tools-tool-1-tools-counts");
    assert_eq!(root_counts.text.as_deref(), Some("bash × 1 · read × 1"), "root conversation");
    assert_eq!(root_counts.text_color, Some(theme::muted()));
    assert_eq!(root_counts.text_style.as_ref().expect("type").size, 13.0);
    assert_eq!(element(&runtime, "tool-group-root-tools-tool-1-tools-header").role, "button");

    runtime.update(|state, tx| {
        state.page = Page::Thread;
        state.thread = "bot-tools".into();
        tx.instant();
    });
    runtime.frame(0.05);
    let bot_counts = element(&runtime, "tool-group-bot-tools-tool-1-tools-counts");
    assert_eq!(bot_counts.text.as_deref(), root_counts.text.as_deref(), "bot conversation");
    assert_eq!(bot_counts.text_color, root_counts.text_color);
    assert_eq!(bot_counts.text_style.as_ref().expect("type").size, 13.0);

    let mut dispatch = scene(|state| {
        state.page = Page::Thread;
        state.thread = "dispatch-tools".into();
        state.rail_open = false;
        let dispatch = ConversationDispatch {
            id: "dispatch-1".into(),
            bot: "quality-lead".into(),
            project: "brk1".into(),
            state: "running".into(),
            progress: Some(DispatchProgress {
                text: "Reading the queue.".into(),
                tools: vec!["bash".into(), "read".into(), "bash".into()],
            }),
            ..ConversationDispatch::default()
        };
        let thread = ThreadView {
            id: "dispatch-tools".into(),
            title: String::new(),
            entries: Vec::new(),
            live: monkey::state::LiveView {
                streaming: true,
                state: TurnState::Working,
                dispatches: [(dispatch.id.clone(), dispatch)].into_iter().collect(),
                works: vec![WorkLive {
                    work: None,
                    entry: "live-tools".into(),
                    tools: vec![
                        LiveToolView { call: "c1".into(), name: "bash".into(), summary: "one".into(), ..Default::default() },
                        LiveToolView { call: "c2".into(), name: "read".into(), summary: "two".into(), ..Default::default() },
                        LiveToolView { call: "c3".into(), name: "bash".into(), summary: "three".into(), ..Default::default() },
                    ],
                    streaming: true,
                    ..WorkLive::default()
                }],
                ..Default::default()
            },
        };
        state.snapshot.captains.push(CaptainView {
            id: "quality-lead".into(),
            name: "quality-lead".into(),
            turn: TurnState::Working,
            threads: vec![thread],
        });
    });
    let live_counts = element(&dispatch, "entry-live-tools-tools-counts");
    assert_eq!(live_counts.text.as_deref(), Some("bash × 2 · read × 1"), "live work row");
    assert_eq!(live_counts.text_color, Some(theme::muted()));
    assert_eq!(live_counts.text_style.as_ref().expect("type").size, 13.0);

    dispatch.update(|state, tx| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "dispatch-tools")
            .expect("the dispatch thread");
        thread.live.works.clear();
        tx.instant();
    });
    dispatch.frame(0.05);
    let record_counts = element(&dispatch, "dispatch-dispatch-1-progress-tools-counts");
    assert_eq!(record_counts.text.as_deref(), Some("bash × 2 · read × 1"), "dispatch record progress");
    assert_eq!(record_counts.text_color, Some(theme::muted()));
    assert_eq!(record_counts.text_style.as_ref().expect("type").size, 13.0);
}
