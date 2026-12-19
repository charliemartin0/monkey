//! Markdown fidelity and reading comfort, headless: entries, reports and issue bodies draw
//! parsed markdown blocks with chips, scales, language-labelled code and tables; a plain
//! paragraph keeps the one-element stream path; text is selectable; the reading column holds
//! its measure at 1280 and 1920; per-thread scroll memory survives switching.

use std::sync::Arc;

use monkey::{
    demo,
    state::{
        CaptainView, EntryView, IssueView, Link, LiveView, Page, PartView, State, Status,
        ThreadView, TurnState, WorkLive,
    },
    theme,
    view::view,
};
use rune::{ElementInfo, Env, Runtime};

const THREAD: &str = "md-thread";

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..40 {
        runtime.frame(0.1);
    }
}

fn element(runtime: &Runtime<State>, key: &str) -> ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn maybe(runtime: &Runtime<State>, key: &str) -> Option<ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

/// Rune isolates a pill's label with bidi controls in its element text; the page shows the
/// words themselves, so tests read them without the isolates.
fn clean(text: Option<String>) -> Option<String> {
    text.map(|words| words.replace(['\u{2068}', '\u{2069}'], ""))
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| clean(element.text))
        .collect::<Vec<_>>()
        .join("\n")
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

fn scene(entries: Vec<EntryView>, size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = THREAD.into();
    state.rail_open = false;
    state.issues_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "md-bot".into(),
        name: "Markdown bot".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: THREAD.into(),
            title: String::new(),
            entries,
            live: LiveView::default(),
        }],
    });
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

const REPLY: &str = "# Retry budget\n\n## Summary\n\n### Decision\n\nThe queue caps retries at `three` attempts with *jittered* **backoff**.\n\n- Ingest stays flat at `1.28 M` requests\n- Backoff decays after `three` attempts\n\n1. Measure the p99\n2. Cap retries at `three`\n\n```rust\nlet cap = 3;\nlet jitter = true;\n```\n\n| Surface | Cap | Owner |\n| --- | --- | --- |\n| Queue | `3` | Jo |\n| Ingest | `1.28 M` | Vera |";

#[test]
fn a_markdown_reply_draws_blocks_with_chips_scales_lists_code_and_a_table() {
    let runtime = scene(
        vec![
            entry("ask", "person", "Show the retry budget as markdown."),
            entry("reply", "captain", REPLY),
        ],
        (1280.0, 1000.0),
    );
    let text = shown(&runtime);
    for marker in ["## ", "### ", "**", "`", "```", "| ---", "| Surface"] {
        assert!(!text.contains(marker), "raw markdown marker {marker:?} stays out of the page: {text}");
    }
    for words in [
        "Retry budget",
        "Summary",
        "Decision",
        "The queue caps retries at three attempts with jittered backoff.",
        "Ingest stays flat at 1.28 M requests",
        "Measure the p99",
        "let cap = 3;",
        "Surface",
        "Queue",
        "Vera",
    ] {
        assert!(text.contains(words), "missing {words:?}: {text}");
    }

    assert!(maybe(&runtime, "part-reply-0").is_some(), "the multi-block reply is a keyed block column");
    let h1 = element(&runtime, "part-reply-0-0");
    let h2 = element(&runtime, "part-reply-0-1");
    let h3 = element(&runtime, "part-reply-0-2");
    let (s1, s2, s3) = (
        h1.text_style.expect("h1 style"),
        h2.text_style.expect("h2 style"),
        h3.text_style.expect("h3 style"),
    );
    assert_eq!((s1.size, s1.weight), (theme::TITLE.size, theme::TITLE.weight), "h1 on the title step");
    assert_eq!((s2.size, s2.weight), (theme::HEADING.size, theme::HEADING.weight), "h2 on the heading step");
    assert_eq!((s3.size, s3.weight), (theme::LABEL.size, theme::LABEL.weight), "h3 on the label step");
    assert!(s1.size > s2.size && s2.size > s3.size, "three distinct heading scales");
    assert_eq!(h1.text_color, Some(theme::text()));
    assert_eq!(h2.text_color, Some(theme::text()));
    assert_eq!(h3.text_color, Some(theme::text()));

    let paragraph = element(&runtime, "part-reply-0-3");
    assert_eq!(clean(paragraph.text), Some("The queue caps retries at three attempts with jittered backoff.".to_string()));
    assert_eq!(paragraph.text_color, Some(theme::text()), "a reply paragraph is text ink");

    assert_eq!(element(&runtime, "part-reply-0-4-mark").text.as_deref(), Some("•"));
    assert_eq!(clean(element(&runtime, "part-reply-0-4-text").text).as_deref(), Some("Ingest stays flat at 1.28 M requests"));
    assert_eq!(element(&runtime, "part-reply-0-6-mark").text.as_deref(), Some("1."));
    assert_eq!(clean(element(&runtime, "part-reply-0-6-text").text).as_deref(), Some("Measure the p99"));
    assert_eq!(clean(element(&runtime, "part-reply-0-7-text").text).as_deref(), Some("Cap retries at three"));

    let code = element(&runtime, "part-reply-0-8");
    assert_eq!(code.fill, theme::raised(), "fenced code sits on the raised step");
    assert_eq!(code.radius, theme::RADIUS_CONTROL);
    let language = element(&runtime, "part-reply-0-8-lang");
    assert_eq!(language.text.as_deref(), Some("rust"));
    assert_eq!(language.text_color, Some(theme::muted()));
    let line = element(&runtime, "part-reply-0-8-line-0");
    assert_eq!(line.text.as_deref(), Some("let cap = 3;"));
    assert_eq!(line.text_color, Some(theme::text()), "code lines read in text ink");
    let code_style = line.text_style.expect("code style");
    assert_eq!(code_style.size, 12.0);
    assert_eq!(code_style.line_height, 18.0);

    let table = element(&runtime, "part-reply-0-9");
    let header = element(&runtime, "part-reply-0-9-head-0");
    assert_eq!(header.text.as_deref(), Some("Surface"));
    assert_eq!(header.text_color, Some(theme::muted()));
    assert_eq!(header.text_style.expect("header style").size, 12.0);
    let cell = element(&runtime, "part-reply-0-9-cell-0-0");
    assert_eq!(cell.text.as_deref(), Some("Queue"));
    assert_eq!(cell.text_color, Some(theme::text()));
    assert_eq!(cell.text_style.expect("cell style").size, 14.0);
    let inline = element(&runtime, "part-reply-0-9-cell-0-1");
    assert_eq!(clean(inline.text).as_deref(), Some("3"), "a table cell's inline code drops its backticks");
    assert!(cell.rect[0] + cell.rect[2] <= table.rect[0] + table.rect[2] + 0.5);
}

#[test]
fn a_plain_paragraph_reply_stays_one_text_element() {
    let runtime = scene(
        vec![
            entry("ask", "person", "What gives way first?"),
            entry("reply", "captain", "The eviction pool saturates first."),
        ],
        (1280.0, 800.0),
    );
    let reply = element(&runtime, "part-reply-0");
    assert_eq!(reply.text.as_deref(), Some("The eviction pool saturates first."));
    assert!(reply.wrap);
    assert_eq!(reply.text_style.expect("body style").size, 14.0);
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || !element.key.as_deref().is_some_and(|key| key.starts_with("part-reply-0-"))),
        "a single paragraph keeps the one-element key the streamed row settles into"
    );
}

const REPORT: &str = "## Summary\n\nThe queue held p50 under 15 ms all week; p99 belongs to the `nightly sweep`.\n\n### Measurements\n\n| Surface | Cap | Owner |\n| --- | --- | --- |\n| Queue | `3` | Jo |\n\n- Retry backoff decays with jitter\n- The dead-letter sweep needs an owner\n\n```sh\ncargo test --workspace\n```\n\nA [reference link](https://example.com/doc), an ![inline image](diagram.png), and a > quoted line.";

#[test]
fn a_report_draws_its_own_markdown_and_keeps_unparsed_forms_literal() {
    let runtime = scene(
        vec![
            entry("ask", "person", "Give me the review."),
            EntryView {
                id: "report".into(),
                role: "captain".into(),
                parts: vec![PartView::Report {
                    title: "Weekly throughput review".into(),
                    body: REPORT.into(),
                }],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ],
        (1280.0, 1000.0),
    );
    let text = shown(&runtime);
    for marker in ["## ", "### ", "`", "| ---", "| Surface"] {
        assert!(!text.contains(marker), "raw markdown marker {marker:?} stays out of the report: {text}");
    }
    let title = element(&runtime, "part-report-0-title");
    let title_style = title.text_style.expect("report title style");
    assert_eq!(title_style.size, theme::TITLE.size);
    assert_eq!(title_style.weight, theme::TITLE.weight);

    let h2 = element(&runtime, "part-report-0-prose-0");
    assert_eq!(h2.text.as_deref(), Some("Summary"));
    assert_eq!(h2.text_style.expect("h2 style").size, theme::HEADING.size);
    let paragraph = element(&runtime, "part-report-0-prose-1");
    assert_eq!(
        clean(paragraph.text).as_deref(),
        Some("The queue held p50 under 15 ms all week; p99 belongs to the nightly sweep.")
    );
    let h3 = element(&runtime, "part-report-0-prose-2");
    assert_eq!(h3.text.as_deref(), Some("Measurements"));
    assert_eq!(h3.text_style.expect("h3 style").size, theme::LABEL.size);

    let table = element(&runtime, "part-report-0-prose-3");
    assert!(table.rect[2] <= theme::MEASURE + 0.5);
    assert_eq!(element(&runtime, "part-report-0-prose-3-head-0").text.as_deref(), Some("Surface"));
    assert_eq!(clean(element(&runtime, "part-report-0-prose-3-cell-0-1").text).as_deref(), Some("3"));
    assert_eq!(element(&runtime, "part-report-0-prose-4-mark").text.as_deref(), Some("•"));
    assert_eq!(
        element(&runtime, "part-report-0-prose-4-text").text.as_deref(),
        Some("Retry backoff decays with jitter")
    );

    let language = element(&runtime, "part-report-0-prose-6-lang");
    assert_eq!(language.text.as_deref(), Some("sh"), "a fenced block names its language");
    assert_eq!(element(&runtime, "part-report-0-prose-6").fill, theme::raised());
    assert_eq!(element(&runtime, "part-report-0-prose-6-line-0").text.as_deref(), Some("cargo test --workspace"));

    let literal = element(&runtime, "part-report-0-prose-7");
    let literal = literal.text.expect("the unparsed paragraph");
    assert!(literal.contains("[reference link](https://example.com/doc)"), "links are not parsed: {literal}");
    assert!(literal.contains("![inline image](diagram.png)"), "images are not parsed: {literal}");
    assert!(literal.contains("> quoted line."), "block quotes are not parsed: {literal}");
}

#[test]
fn an_issue_body_uses_the_markdown_renderer() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = THREAD.into();
    state.rail_open = false;
    state.issues_open = true;
    state.snapshot.captains.push(CaptainView {
        id: "md-bot".into(),
        name: "Markdown bot".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: THREAD.into(),
            title: String::new(),
            entries: vec![entry("ask", "person", "What changed?")],
            live: LiveView::default(),
        }],
    });
    let body = "## Context\n\nThe queue uses `three` retries with **bounded jitter**.\n\n| Surface | Cap |\n| --- | --- |\n| Queue | `3` |\n\n```sh\nmonkeyd status\n```\n";
    state.snapshot.issues.push(IssueView {
        id: "01m9brk9001".into(),
        captain: "md-bot".into(),
        title: "Retry budget on the dead-letter path".into(),
        status: Status::InProgress,
        body: body.into(),
        pull_request: None,
        ..Default::default()
    });
    state.selected_issue = Some("01m9brk9001".into());
    state.last_issue = Some("01m9brk9001".into());
    let mut runtime = Runtime::new(state, view, (1280.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);

    let text = shown(&runtime);
    for marker in ["## ", "**", "`", "| ---", "| Surface"] {
        assert!(!text.contains(marker), "raw markdown marker {marker:?} stays out of the issue body: {text}");
    }
    assert!(maybe(&runtime, "issues-detail-body").is_some());
    let heading = element(&runtime, "issues-detail-body-0");
    assert_eq!(heading.text.as_deref(), Some("Context"));
    assert_eq!(heading.text_style.expect("heading style").size, 15.0);
    assert_eq!(clean(element(&runtime, "issues-detail-body-1").text).as_deref(),
        Some("The queue uses three retries with bounded jitter."));
    assert_eq!(element(&runtime, "issues-detail-body-2-head-0").text.as_deref(), Some("Surface"));
    assert_eq!(clean(element(&runtime, "issues-detail-body-2-cell-0-1").text).as_deref(), Some("3"));
    assert_eq!(element(&runtime, "issues-detail-body-3-lang").text.as_deref(), Some("sh"));
    assert_eq!(element(&runtime, "issues-detail-body-3-line-0").text.as_deref(), Some("monkeyd status"));
}

fn stream_scene() -> Runtime<State> {
    let text = "# Heading\n\nThe queue caps retries at `three`.";
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = "stream-md".into();
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "timeline-bot".into(),
        name: "Timeline bot".into(),
        turn: TurnState::Working,
        threads: vec![ThreadView {
            id: "stream-md".into(),
            title: String::new(),
            entries: vec![entry("p0", "person", "What gives way first?")],
            live: LiveView {
                entry: "reply-md".into(),
                state: TurnState::Working,
                streaming: true,
                works: vec![WorkLive {
                    work: None,
                    entry: "reply-md".into(),
                    text: text.into(),
                    streaming: true,
                    settled: false,
                    ..WorkLive::default()
                }],
                ..LiveView::default()
            },
        }],
    });
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| {
        state.advance(0.0);
    });
    runtime.frame(0.0);
    runtime
}

#[test]
fn a_streamed_markdown_reply_shows_blocks_and_settles_to_the_same_layout() {
    let text = "# Heading\n\nThe queue caps retries at `three`.";
    let mut runtime = stream_scene();
    let text_now = shown(&runtime);
    assert!(!text_now.contains("# Heading"), "streamed markdown is rendered, not raw: {text_now}");
    let live_heading = element(&runtime, "part-reply-md-0-0");
    assert_eq!(live_heading.text.as_deref(), Some("Heading"));
    assert_eq!(live_heading.text_style.expect("live heading style").size, theme::TITLE.size);
    assert_eq!(clean(element(&runtime, "part-reply-md-0-1").text).as_deref(),
        Some("The queue caps retries at three."));

    runtime.update(|state, _| {
        let thread = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "stream-md")
            .expect("the streamed thread");
        thread.entries.push(entry("reply-md", "captain", text));
        thread.live.works.clear();
        thread.live.streaming = false;
        thread.live.state = TurnState::Idle;
    });
    let mut clock = 0.0f64;
    for _ in 0..60 {
        clock += 1.0 / 60.0;
        let t = clock;
        runtime.update(|state, _| {
            state.advance(t);
        });
        runtime.frame(1.0 / 60.0);
    }
    let settled_heading = element(&runtime, "part-reply-md-0-0");
    let settled_body = element(&runtime, "part-reply-md-0-1");
    assert_eq!(settled_heading.text.as_deref(), Some("Heading"));
    assert_eq!(clean(settled_body.text).as_deref(), Some("The queue caps retries at three."));

    let snapshot = runtime.state.snapshot.clone();
    let mut reference = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    reference.snapshot = snapshot;
    reference.fixture = true;
    reference.page = Page::Thread;
    reference.thread = "stream-md".into();
    reference.rail_open = false;
    let mut fresh = Runtime::new(reference, view, (1080.0, 720.0), Env::new(true, 1.0));
    fresh.frame(0.0);
    settle(&mut fresh);
    assert_eq!(settled_heading.rect, element(&fresh, "part-reply-md-0-0").rect,
        "a streamed heading settles in the same place");
    assert_eq!(settled_body.rect, element(&fresh, "part-reply-md-0-1").rect,
        "a streamed paragraph settles in the same place");
}

#[test]
fn reply_text_can_be_selected_for_copying() {
    let mut runtime = scene(
        vec![
            entry("ask", "person", "Can I copy this?"),
            entry("reply", "captain", "Selectable words for copying."),
        ],
        (1080.0, 720.0),
    );
    let rect = element(&runtime, "part-reply-0").rect;
    let y = rect[1] + rect[3] * 0.5;
    runtime.pointer_move(rect[0] + 2.0, y);
    runtime.pointer_down(rect[0] + 2.0, y);
    runtime.pointer_move(rect[0] + 120.0, y);
    runtime.pointer_up(rect[0] + 120.0, y);
    runtime.frame(0.0);
    let selected = element(&runtime, "part-reply-0").selected;
    assert!(
        selected.as_deref().is_some_and(|words| !words.is_empty()),
        "dragging over a reply selects its text for copy: {selected:?}"
    );
}

#[test]
fn the_reading_column_holds_its_measure_at_1280_and_1920() {
    for (width, height) in [(1280.0, 1000.0), (1920.0, 1200.0)] {
        let runtime = scene(
            vec![
                entry("ask", "person", "Hello."),
                entry("reply", "captain", "A measured reply."),
            ],
            (width, height),
        );
        let entries = element(&runtime, "entries").rect;
        let field = element(&runtime, "composer-field").rect;
        assert_eq!(entries[2], theme::MEASURE, "the reading measure holds at {width}: {entries:?}");
        assert_eq!(field[2], theme::MEASURE, "the composer stays on the measure at {width}: {field:?}");
        assert_eq!(field[0], entries[0], "composer and column share a left edge at {width}");
        let expected = (width - theme::MEASURE) * 0.5;
        assert!((entries[0] - expected).abs() < 0.5, "centred at {width}: {:?} vs {expected}", entries);
        for key in ["transcript-column", "entry-reply"] {
            let rect = element(&runtime, key).rect;
            assert!(rect[0] >= 0.0 && rect[0] + rect[2] <= width + 0.5, "{key} stays in the window at {width}: {rect:?}");
        }
    }
}

#[test]
fn an_open_issues_pane_at_1280_keeps_the_column_inside_the_conversation() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.page = Page::Thread;
    state.thread = THREAD.into();
    state.rail_open = false;
    state.issues_open = true;
    state.snapshot.captains.push(CaptainView {
        id: "md-bot".into(),
        name: "Markdown bot".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: THREAD.into(),
            title: String::new(),
            entries: vec![entry("reply", "captain", "A measured reply beside the pane.")],
            live: LiveView::default(),
        }],
    });
    state.selected_issue = Some("01m9brk0001".into());
    state.last_issue = Some("01m9brk0001".into());
    let mut runtime = Runtime::new(state, view, (1280.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    let pane = element(&runtime, "issues-pane").rect;
    let column = element(&runtime, "transcript-column").rect;
    let field = element(&runtime, "composer-field").rect;
    assert!(pane[0] + pane[2] <= 1280.5, "the pane ends at the window edge: {pane:?}");
    assert!(column[0] >= 0.0 && column[0] + column[2] <= pane[0] + 0.5,
        "the reading column stays left of the pane: {column:?} beside {pane:?}");
    assert!(field[0] + field[2] <= pane[0] + 0.5, "the composer stays out of the pane: {field:?}");
}

fn long_thread(id: &str) -> ThreadView {
    let entries = (0..80)
        .map(|index| entry(&format!("{id}-e{index}"), "captain", &format!("Entry {index}: {}", "detail ".repeat(18))))
        .collect();
    ThreadView {
        id: id.into(),
        title: String::new(),
        entries,
        live: LiveView::default(),
    }
}

#[test]
fn per_thread_scroll_memory_survives_switching_conversations() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.rail_open = false;
    state.snapshot.captains.push(CaptainView {
        id: "scroll-bot".into(),
        name: "Scroll bot".into(),
        turn: TurnState::Idle,
        threads: vec![long_thread("md-a"), long_thread("md-b")],
    });
    state.open_thread("md-a");
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime.update(|_, tx| {
        tx.scroll_to_instant("conversation-scroll-md-a".to_string(), 0.0, 240.0);
    });
    settle(&mut runtime);
    let saved_a = runtime.state.conversation_scrolls.get("md-a").expect("a's scroll").get();
    assert!(saved_a > 0.0, "scrolling up records a's position: {saved_a}");
    let top_before = element(&runtime, "entry-md-a-e0").rect[1];

    runtime.update(|state, tx| {
        state.open_thread("md-b");
        tx.instant();
    });
    settle(&mut runtime);
    assert!(maybe(&runtime, "entry-md-a-e0").is_none(), "a is out of the tree while b shows");

    runtime.update(|state, tx| {
        state.open_thread("md-a");
        tx.instant();
    });
    settle(&mut runtime);
    let saved_after = runtime.state.conversation_scrolls.get("md-a").expect("a's scroll").get();
    assert!((saved_after - saved_a).abs() < 1.0, "a keeps its offset: {saved_a} then {saved_after}");
    let top_after = element(&runtime, "entry-md-a-e0").rect[1];
    assert!((top_after - top_before).abs() < 1.5, "a reopens at the same reading position: {top_before} then {top_after}");
}
