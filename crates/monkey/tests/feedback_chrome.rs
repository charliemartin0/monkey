//! Wave 2e feedback chrome: the single quiet toast, the running/queued chip above the
//! conversation composer, the existing inline failure surfaces, and the remaining keycap
//! tooltip additions.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::demo::{self, FIXTURE_PULL_URL};
use monkey::state::{
    Backend, BotKind, BotView, CaptainView, ConversationDispatch, EntryView,
    IssueCommentView, IssueCreate, IssueView, Link, LiveReply, LiveView, Page, PartView,
    PropertyTarget, PullOverviewView, Snapshot, State, Status, ThreadView, TOAST_LIFETIME,
    ToastKind, ToolOutput, TurnState, WorkLive,
};
use monkey::view::view;
use monkey::{shortcuts, theme};
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime, TextEdit};

fn state_with(setup: fn(&mut State)) -> State {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    state
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..40 {
        runtime.frame(0.1);
    }
}

fn scene_size(setup: fn(&mut State), size: (f32, f32)) -> Runtime<State> {
    scene_with(setup, size, false)
}

fn scene(setup: fn(&mut State)) -> Runtime<State> {
    scene_size(setup, (1440.0, 900.0))
}

fn scene_with(setup: fn(&mut State), size: (f32, f32), reduced: bool) -> Runtime<State> {
    let state = state_with(setup);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    if reduced {
        runtime.set_system_reduced_motion(true);
    }
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn element(runtime: &Runtime<State>, key: &str) -> Option<ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
    element(runtime, key).is_some()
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

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn shown_text(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn plain(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

#[test]
fn a_toast_is_single_replaced_timed_paused_and_dismissable() {
    let mut state = state_with(|_| {});
    assert_eq!(TOAST_LIFETIME, Duration::from_millis(3500));
    assert_eq!(ToastKind::Success.label(), "Success");
    assert_eq!(ToastKind::Neutral.label(), "Notice");
    assert_eq!(ToastKind::Danger.label(), "Error");
    assert!(state.toast().is_none());
    assert!(state.toast_id().is_none());
    assert!(state.toast_remaining().is_none());
    assert!(!state.dismiss_toast());

    state.show_toast(ToastKind::Success, "Copied");
    let first = state.toast().expect("toast shows").clone();
    assert_eq!(first.id, 1);
    assert_eq!(first.kind, ToastKind::Success);
    assert_eq!(first.message, "Copied");
    assert_eq!(first.until, 3.5);
    assert!(!first.paused());
    assert_eq!(state.toast_id(), Some(1));
    assert!((state.toast_remaining().expect("armed").as_secs_f64() - 3.5).abs() < 1e-6);

    // A newer confirmation replaces the visible one, restarting the timer instead of stacking.
    state.show_toast(ToastKind::Danger, "Could not copy: denied");
    let second = state.toast().expect("toast shows").clone();
    assert_eq!(second.id, 2);
    assert_eq!(second.kind, ToastKind::Danger);
    assert_eq!(second.message, "Could not copy: denied");
    assert_eq!(second.until, 3.5);
    assert_eq!(state.toast_id(), Some(2));
    assert!(!state.advance(3.4), "not yet at the deadline");
    assert!(state.toast().is_some());
    state.advance(3.5);
    assert!(state.toast().is_none(), "the toast dismisses on its own at 3.5s");
    assert!(state.toast_id().is_none());
    assert!(state.toast_remaining().is_none());

    // Hover pauses the timer and holds the toast past its original deadline.
    state.show_toast(ToastKind::Success, "Copied");
    assert!(state.toast_hover(true));
    assert!(state.toast().expect("toast").paused());
    assert!(state.toast_remaining().is_none());
    state.advance(20.0);
    assert!(state.toast().is_some(), "a hovered toast does not dismiss");
    assert!(state.toast_hover(false));
    assert!(!state.toast().expect("toast").paused());
    assert!((state.toast_remaining().expect("armed").as_secs_f64() - 3.5).abs() < 1e-6);
    assert!(!state.toast_hover(false), "an unchanged pause state reports no change");

    // Focus pauses too, and keeps it paused when hover leaves before focus does.
    assert!(state.toast_focus(true));
    assert_eq!(state.toast_remaining(), None);
    state.toast_hover(true);
    assert!(!state.toast_hover(false));
    assert!(state.toast().expect("toast").paused(), "focus still holds the timer");
    state.advance(30.0);
    assert!(state.toast().is_some());
    assert!(state.toast_focus(false));
    assert!(!state.toast().expect("toast").paused());
    assert!((state.toast_remaining().expect("armed").as_secs_f64() - 3.5).abs() < 1e-6);
    state.advance(33.5);
    assert!(state.toast().is_none(), "resumed timer dismisses after its remaining lifetime");

    // The × and Escape dismiss through the same state transition.
    state.show_toast(ToastKind::Neutral, "Queued");
    assert!(state.dismiss_toast());
    assert!(state.toast().is_none());
    assert!(!state.dismiss_toast());

    state.show_toast(ToastKind::Success, "Copied");
    assert!(shortcuts::handle(&mut state, &plain(Key::Escape)));
    assert!(state.toast().is_none(), "Escape dismisses the toast");
    assert!(!shortcuts::handle(&mut state, &plain(Key::Escape)), "no toast leaves Escape unhandled");
}

#[test]
fn the_toast_is_a_polite_popover_above_the_composer_on_home_and_in_conversation() {
    let mut runtime = scene(demo::toast_thread_fixture);
    let toast = element(&runtime, "toast").expect("toast is drawn");
    assert_eq!(toast.role, "status");
    assert_eq!(toast.label.as_deref(), Some("Success: Copied"));
    assert_eq!(toast.fill, theme::popover(), "popover surface");
    assert_eq!(toast.radius, theme::RADIUS_CARD, "card radius");
    assert_eq!(toast.border_color, Some(theme::border()), "hairline .14 outline");
    assert!(toast.rect[3] >= 40.0);
    assert!(toast.opacity > 0.99, "settled visible");
    let glyph = element(&runtime, "toast-glyph").expect("kind glyph");
    assert_eq!(glyph.text.as_deref(), Some("✓"));
    assert_eq!(glyph.text_color, Some(theme::success()));
    assert_eq!(glyph.label.as_deref(), Some("Success"));
    let message = element(&runtime, "toast-message").expect("message");
    assert_eq!(message.text.as_deref(), Some("Copied"));
    assert_eq!(message.text_color, Some(theme::text()));
    assert_eq!(message.text_style.map(|style| style.size), Some(theme::LABEL.size));
    assert_eq!(shown(&runtime, "toast-dismiss-label"), "×");
    let dismiss = element(&runtime, "toast-dismiss").expect("dismiss control");
    assert_eq!(dismiss.role, "button");
    assert_eq!(dismiss.label.as_deref(), Some("Dismiss"));
    assert!(dismiss.focusable);
    let column = element(&runtime, "composer-column").expect("composer column");
    assert!(
        toast.rect[1] + toast.rect[3] <= column.rect[1] + 0.5,
        "toast sits above the composer: {:?} vs {:?}",
        toast.rect,
        column.rect
    );
    assert!(
        (toast.rect[0] + toast.rect[2] - (column.rect[0] + column.rect[2])).abs() < 0.6,
        "toast aligns to the composer column's right edge"
    );

    // The toast is anchored out of flow: the conversation column and composer do not move.
    let baseline = scene(demo::thread_scene);
    for key in ["composer-column", "composer-field", "thread-column"] {
        assert_eq!(rect(&runtime, key), rect(&baseline, key), "the toast moves no geometry: {key}");
    }

    // Danger and neutral kinds use their own glyph, ink and accessible kind word.
    runtime.update(|state, _| state.show_toast(ToastKind::Danger, "Could not copy: denied"));
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "toast").expect("toast").label.as_deref(), Some("Error: Could not copy: denied"));
    assert_eq!(shown(&runtime, "toast-message"), "Could not copy: denied");
    assert_eq!(shown(&runtime, "toast-glyph"), "!");
    let glyph = element(&runtime, "toast-glyph").expect("glyph");
    assert_eq!(glyph.text_color, Some(theme::danger()));
    assert_eq!(glyph.label.as_deref(), Some("Error"));
    runtime.update(|state, _| state.show_toast(ToastKind::Neutral, "3 queued"));
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "toast").expect("toast").label.as_deref(), Some("Notice: 3 queued"));
    assert_eq!(shown(&runtime, "toast-glyph"), "•");
    assert_eq!(element(&runtime, "toast-glyph").expect("glyph").text_color, Some(theme::muted()));

    // On Home the same toast sits above the dashboard's own composer at the right edge.
    let home = scene(demo::toast_home_fixture);
    let toast = element(&home, "toast").expect("Home toast");
    assert_eq!(toast.role, "status");
    assert_eq!(toast.label.as_deref(), Some("Success: Copied"));
    let column = element(&home, "composer-column").expect("Home composer column");
    assert!(toast.rect[1] + toast.rect[3] <= column.rect[1] + 0.5, "Home toast clears the composer");
    assert!((toast.rect[0] + toast.rect[2] - (column.rect[0] + column.rect[2])).abs() < 0.6);
    assert!(!has(&home, "live-chip"), "Home never draws the conversation chip");

    // The timer clears it on the frame clock and the exit completes.
    runtime.update(|state, _| { state.advance(3.6); });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(runtime.state.toast().is_none());
    assert!(!has(&runtime, "toast"));

    // A page with no composer keeps the toast at the main pane's bottom-right corner.
    let settings = scene(|state| {
        state.page = Page::Settings;
        state.show_toast(ToastKind::Success, "Comment posted");
    });
    assert!(!has(&settings, "composer-column"), "Settings has no conversation composer");
    let toast = element(&settings, "toast").expect("toast on a page without a composer");
    let main = element(&settings, "main").expect("main pane");
    assert!(
        (toast.rect[1] + toast.rect[3] + 16.0 - (main.rect[1] + main.rect[3])).abs() < 0.6,
        "toast sits 16pt above the main pane's bottom: {:?} vs {:?}",
        toast.rect,
        main.rect
    );
    assert!(
        (toast.rect[0] + toast.rect[2] + 16.0 - (main.rect[0] + main.rect[2])).abs() < 0.6,
        "toast aligns to the main pane's right edge"
    );
}

#[test]
fn hover_and_focus_pause_the_toast_and_the_controls_dismiss_it() {
    let mut runtime = scene(demo::toast_thread_fixture);
    let toast = rect(&runtime, "toast");
    runtime.pointer_move(toast[0] + toast[2] / 2.0, toast[1] + toast[3] / 2.0);
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(runtime.state.toast().expect("toast").paused(), "hover pauses");
    assert!(runtime.state.toast_remaining().is_none());
    runtime.update(|state, _| { state.advance(10.0); });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(has(&runtime, "toast"), "a hovered toast outlives its timer");
    runtime.pointer_move(10.0, 10.0);
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(!runtime.state.toast().expect("toast").paused(), "leaving resumes");
    let remaining = runtime.state.toast_remaining().expect("armed").as_secs_f64();
    assert!((remaining - 3.5).abs() < 0.01, "remaining lifetime resumes: {remaining}");

    runtime.update(|_, tx| tx.focus("toast-dismiss".to_string(), true));
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(runtime.state.toast().expect("toast").paused(), "focus within pauses");
    assert!(runtime.state.toast_remaining().is_none());
    runtime.update(|_, tx| tx.blur());
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(!runtime.state.toast().expect("toast").paused(), "blur resumes");

    let mut click_dismiss = scene(demo::toast_thread_fixture);
    click(&mut click_dismiss, "toast-dismiss");
    assert!(click_dismiss.state.toast().is_none());
    assert!(!has(&click_dismiss, "toast"));

    let mut key_dismiss = scene(demo::toast_thread_fixture);
    key_dismiss.update(|_, tx| tx.focus("toast-dismiss".to_string(), true));
    key_dismiss.frame(0.0);
    key_dismiss.frame(0.0);
    key_dismiss.key(plain(Key::Escape));
    key_dismiss.frame(0.0);
    settle(&mut key_dismiss);
    assert!(key_dismiss.state.toast().is_none());
    assert!(!has(&key_dismiss, "toast"), "Escape dismisses through the window shortcut handler");
}

#[test]
fn reduced_motion_shows_and_removes_the_toast_without_an_exit_animation() {
    let mut runtime = scene_with(demo::toast_thread_fixture, (1440.0, 900.0), true);
    assert!(runtime.state.view_reduced_motion());
    assert!(has(&runtime, "toast"));
    runtime.click("toast-dismiss");
    runtime.frame(0.0);
    assert!(runtime.state.toast().is_none());
    assert!(
        runtime
            .elements()
            .into_iter()
            .all(|element| element.key.as_deref() != Some("toast")),
        "reduced motion removes the toast at once"
    );
}

fn copy_scene() -> Runtime<State> {
    let state = state_with(|state| {
        state.page = Page::Thread;
        state.thread = "copy-thread".to_string();
        state.rail_open = false;
        state.snapshot.captains.push(CaptainView {
            id: "copy-bot".into(),
            name: "Copy bot".into(),
            turn: TurnState::Idle,
            threads: vec![ThreadView {
                id: "copy-thread".into(),
                title: String::new(),
                entries: vec![EntryView {
                    id: "p0".into(),
                    role: "person".into(),
                    parts: vec![PartView::Text("What gives way first?".into())],
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                }],
                live: LiveView::default(),
            }],
        });
    });
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

#[test]
fn copy_confirms_only_after_the_clipboard_accepts_and_reports_a_refusal_instead_of_success() {
    let mut runtime = copy_scene();
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.frame(0.0);
    assert!(runtime.state.toast().is_none(), "nothing to confirm before a copy");

    runtime.click("entry-p0-copy");
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert_eq!(board.text().as_deref().map(String::as_str), Some("What gives way first?"));
    assert_eq!(shown(&runtime, "entry-p0-copy-label"), "Copied");
    let toast = runtime.state.toast().expect("copy confirms").clone();
    assert_eq!(toast.kind, ToastKind::Success);
    assert_eq!(toast.message, "Copied");
    assert_eq!(element(&runtime, "toast").expect("toast").label.as_deref(), Some("Success: Copied"));
    assert_eq!(shown(&runtime, "toast-message"), "Copied");
    assert_eq!(shown(&runtime, "toast-glyph"), "✓");

    // The confirmation follows the person to Home while its timer is still alive.
    runtime.update(|state, _| state.go_home());
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(runtime.state.toast().is_some(), "the copy toast survives navigating Home");
    let home_toast = element(&runtime, "toast").expect("toast on Home");
    assert_eq!(home_toast.label.as_deref(), Some("Success: Copied"));
    let home_column = element(&runtime, "composer-column").expect("Home composer column");
    assert!(home_toast.rect[1] + home_toast.rect[3] <= home_column.rect[1] + 0.5);

    let mut refused = copy_scene();
    let board = rune::clipboard::memory();
    refused.use_clipboard(&board);
    refused.frame(0.0);
    board.fail_writes(Some("pasteboard denied"));
    refused.click("entry-p0-copy");
    refused.frame(0.0);
    refused.frame(0.0);
    assert_eq!(board.text(), None, "the clipboard refused the write");
    assert_eq!(shown(&refused, "entry-p0-copy-label"), "Copy", "no false Copied label");
    assert!(!refused.state.copied_entry("p0"));
    let toast = refused.state.toast().expect("the refusal is reported").clone();
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, "Could not copy: pasteboard denied");
    assert_eq!(
        element(&refused, "toast").expect("toast").label.as_deref(),
        Some("Error: Could not copy: pasteboard denied")
    );
    assert_eq!(shown(&refused, "toast-glyph"), "!");
    assert_eq!(element(&refused, "toast-glyph").expect("glyph").text_color, Some(theme::danger()));
}

struct RouteFake {
    snapshot: Mutex<Snapshot>,
    filed: Mutex<Vec<String>>,
    commented: Mutex<Vec<String>>,
    file_failure: Mutex<Option<String>>,
    comment_failure: Mutex<Option<String>>,
}

impl RouteFake {
    fn new() -> RouteFake {
        RouteFake {
            snapshot: Mutex::new(demo::snapshot()),
            filed: Mutex::new(Vec::new()),
            commented: Mutex::new(Vec::new()),
            file_failure: Mutex::new(None),
            comment_failure: Mutex::new(None),
        }
    }
}

impl Backend for RouteFake {
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().unwrap().clone())
    }

    fn poll_live(&self, _fetch_asks: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }

    fn send(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn set_issue_status(&self, _project: &str, _issue: &str, _status: &str) -> Result<(), String> {
        Ok(())
    }

    fn answer_ask(&self, _ask: &str, _answer: Option<&str>, _decline: bool) -> Result<(), String> {
        Ok(())
    }

    fn tool_output(&self, _call: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }

    fn file_issue(
        &self,
        project: &str,
        bot: Option<&str>,
        fields: &IssueCreate,
    ) -> Result<IssueView, String> {
        self.filed.lock().unwrap().push(fields.title.clone());
        if let Some(refusal) = self.file_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let issue = IssueView {
            id: "i-new".into(),
            project: project.to_string(),
            qualified_id: format!("{project}/i-new"),
            captain: bot.unwrap_or("monkey").to_string(),
            title: fields.title.clone(),
            status: fields.status.unwrap_or(Status::Todo),
            body: fields.description.clone(),
            priority: fields.priority,
            labels: fields.labels.clone(),
            assignee: fields.assignee.clone(),
            ..IssueView::default()
        };
        let mut guard = self.snapshot.lock().unwrap();
        guard.issues.push(issue.clone());
        Ok(issue)
    }

    fn comment_issue(
        &self,
        project: &str,
        issue: &str,
        bot: &str,
        body: &str,
    ) -> Result<IssueView, String> {
        self.commented.lock().unwrap().push(body.to_string());
        if let Some(refusal) = self.comment_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let mut guard = self.snapshot.lock().unwrap();
        let found = guard
            .issues
            .iter_mut()
            .find(|known| known.matches_key(issue) && (project.is_empty() || known.project == project))
            .ok_or_else(|| format!("no issue {project}/{issue}"))?;
        found.comments.push(IssueCommentView {
            id: format!("local-{}", found.comments.len() + 1),
            bot: bot.to_string(),
            at: String::new(),
            body: body.to_string(),
            dispatch: None,
        });
        Ok(found.clone())
    }
}

fn runtime_with_fake(fake: Arc<RouteFake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if state.snapshot.project.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(state.snapshot.project.is_some(), "the fixture snapshot loads");
    let mut runtime = Runtime::new(state, view, (1440.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(0.05);
        if ready(&runtime.state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the window never reached the state the test waits for");
}

fn open_compose(runtime: &mut Runtime<State>, project: &str, title: &str, body: &str) {
    runtime.update(|state, _| {
        state.file_issue_in(project);
        let compose = state.issue_compose.as_mut().expect("the compose opens");
        compose.title = TextEdit::new(title);
        compose.body = TextEdit::new(body);
    });
    runtime.frame(0.0);
    settle(runtime);
}

#[test]
fn issue_creation_and_comments_confirm_only_after_their_routes_accept() {
    let fake = Arc::new(RouteFake::new());
    let mut runtime = runtime_with_fake(fake.clone());
    let project = runtime.state.snapshot.project.as_ref().expect("project").id.clone();
    assert!(runtime.state.toast().is_none());

    open_compose(&mut runtime, &project, "Bound the backoff", "From the thread");
    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| state.issue_compose.is_none());
    settle(&mut runtime);
    assert_eq!(fake.filed.lock().unwrap().as_slice(), ["Bound the backoff"]);
    let toast = runtime.state.toast().expect("Issue created toast").clone();
    assert_eq!(toast.kind, ToastKind::Success);
    assert_eq!(toast.message, "Issue created");
    assert_eq!(element(&runtime, "toast").expect("toast").label.as_deref(), Some("Success: Issue created"));
    assert_eq!(shown(&runtime, "toast-message"), "Issue created");

    // A real comment route success clears the draft and confirms.
    runtime.update(|state, _| { state.dismiss_toast(); });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(!has(&runtime, "toast"));
    let issue_key = format!("{project}/i-new");
    runtime.update(|state, _| {
        state.issue_comment = TextEdit::new("Looks good to me.");
        state.submit_issue_comment(&issue_key);
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| {
        state.toast().is_some_and(|toast| toast.message == "Comment posted")
    });
    settle(&mut runtime);
    assert_eq!(fake.commented.lock().unwrap().as_slice(), ["Looks good to me."]);
    assert_eq!(runtime.state.toast().map(|toast| toast.kind), Some(ToastKind::Success));
    assert_eq!(element(&runtime, "toast").expect("toast").label.as_deref(), Some("Success: Comment posted"));
    assert_eq!(shown(&runtime, "toast-message"), "Comment posted");

    // A refused comment keeps its draft and shows the route's words, never a success toast.
    runtime.update(|state, _| { state.dismiss_toast(); });
    runtime.frame(0.0);
    settle(&mut runtime);
    *fake.comment_failure.lock().unwrap() = Some("comment route refused".into());
    runtime.update(|state, _| {
        state.issue_comment = TextEdit::new("One more thought.");
        state.submit_issue_comment(&issue_key);
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| state.issue_comment_error.is_some());
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(runtime.state.issue_comment_error.as_deref(), Some("comment route refused"));
    assert_eq!(runtime.state.issue_comment.text, "One more thought.", "the draft is kept");
    assert!(runtime.state.toast().is_none(), "a refused comment never confirms");
    assert!(!has(&runtime, "toast"));
    *fake.comment_failure.lock().unwrap() = None;

    // A refused filing keeps the compose open with its inline error and no success toast.
    *fake.file_failure.lock().unwrap() = Some("project refuses: the issue store is read-only".into());
    open_compose(&mut runtime, &project, "Refused issue", "Body");
    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| {
        state
            .issue_compose
            .as_ref()
            .and_then(|compose| compose.error.as_deref())
            .is_some()
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    let compose = runtime.state.issue_compose.as_ref().expect("the compose stays open");
    assert_eq!(compose.error.as_deref(), Some("project refuses: the issue store is read-only"));
    assert_eq!(compose.title.text, "Refused issue");
    assert!(runtime.state.toast().is_none(), "a refused filing never confirms");
    assert!(!has(&runtime, "toast"));
    assert!(shown_text(&runtime).contains("the issue store is read-only"));
}

#[test]
fn fixture_comments_confirm_pr_comments_confirm_and_edits_stay_quiet() {
    let mut state = state_with(|state| {
        state.page = Page::Thread;
    });
    let issue = state.snapshot.issues[0].clone();
    let key = issue.qualified();

    state.issue_comment = TextEdit::new("A fixture comment");
    state.submit_issue_comment(&key);
    let toast = state.toast().expect("the fixture comment confirms").clone();
    assert_eq!(toast.kind, ToastKind::Success);
    assert_eq!(toast.message, "Comment posted");
    assert_eq!(state.issue_comment.text, "");
    assert!(state.issue_comment_error.is_none());
    state.dismiss_toast();

    assert!(state.record_issue_edit(&PropertyTarget::Issue(key.clone()), Ok(issue.clone()), false));
    assert!(state.toast().is_none(), "an inline property update needs no toast");
    state.record_issue_edit(&PropertyTarget::Issue(key.clone()), Err("edit refused".into()), false);
    assert_eq!(state.issue_edit_error.as_deref(), Some("edit refused"));
    assert!(state.toast().is_none(), "a refused property edit stays inline and quiet");
    state.issue_edit_error = None;

    state.record_issue_comment(Err("comment refused".into()));
    assert_eq!(state.issue_comment_error.as_deref(), Some("comment refused"));
    assert!(state.toast().is_none());
    state.record_issue_comment(Ok(issue.clone()));
    assert_eq!(state.toast().map(|toast| toast.message.as_str()), Some("Comment posted"));
    state.dismiss_toast();

    state.open_pull(FIXTURE_PULL_URL);
    state.record_pull_comment(FIXTURE_PULL_URL, Ok(()), None);
    let toast = state.toast().expect("a posted pull comment confirms").clone();
    assert_eq!(toast.kind, ToastKind::Success);
    assert_eq!(toast.message, "Comment posted");
    state.dismiss_toast();
    state.record_pull_comment(FIXTURE_PULL_URL, Err("pull reply refused".into()), None);
    assert!(state.toast().is_none(), "a refused pull comment never confirms");
    let pane = state
        .pulls
        .iter()
        .find(|pane| pane.url == FIXTURE_PULL_URL)
        .expect("pull pane");
    assert_eq!(pane.reply_error.as_deref(), Some("pull reply refused"));

    let overview = PullOverviewView {
        title: "Edited title".into(),
        body: "Edited body".into(),
        ..PullOverviewView::default()
    };
    state.record_pull_edit(FIXTURE_PULL_URL, Ok(overview));
    assert!(state.toast().is_none(), "the PR pane itself confirms an edit; no toast");
    state.record_pull_edit(FIXTURE_PULL_URL, Err("pull edit refused".into()));
    assert!(state.toast().is_none());
}

fn chip_thread(state: &mut State, live: LiveView) {
    state.page = Page::Thread;
    state.thread = "chip-thread".into();
    state.rail_open = false;
    state.snapshot.bots.push(BotView {
        id: "chip-bot".into(),
        name: "Quality".into(),
        kind: BotKind::Project,
        ..BotView::default()
    });
    state.snapshot.captains.push(CaptainView {
        id: "chip-bot".into(),
        name: "Quality".into(),
        turn: live.state,
        threads: vec![ThreadView {
            id: "chip-thread".into(),
            title: String::new(),
            entries: Vec::new(),
            live,
        }],
    });
}

#[test]
fn the_live_chip_reads_only_real_work_and_queued_counts() {
    let idle = state_with(|state| {
        chip_thread(state, LiveView::default());
    });
    assert!(idle.live_chip().is_none(), "an idle conversation has no chip");

    let working = state_with(|state| {
        chip_thread(
            state,
            LiveView {
                state: TurnState::Working,
                queued: 3,
                ..LiveView::default()
            },
        );
    });
    let chip = working.live_chip().expect("working shows a chip");
    assert_eq!(chip.running, 0);
    assert!(chip.working);
    assert_eq!(chip.queued, 3);
    assert_eq!(chip.label, "Working · 3 queued");
    assert_eq!(chip.details.len(), 2, "one real working row plus the queued count");
    assert_eq!(chip.details[0].key, "turn");
    assert_eq!(chip.details[0].label, "Quality");
    assert_eq!(chip.details[0].meta, "working");
    assert_eq!(chip.details[1].key, "queued");
    assert_eq!(chip.details[1].label, "3 queued messages");
    assert!(chip.details[1].meta.is_empty());

    let queued_only = state_with(|state| {
        chip_thread(
            state,
            LiveView {
                queued: 2,
                ..LiveView::default()
            },
        );
    });
    let chip = queued_only.live_chip().expect("queued messages show the chip");
    assert_eq!(chip.running, 0);
    assert!(!chip.working);
    assert_eq!(chip.label, "2 queued");
    assert_eq!(chip.details.len(), 1, "only the honest queued count, no invented messages");
    assert_eq!(chip.details[0].key, "queued");
    assert_eq!(chip.details[0].label, "2 queued messages");

    let mut running = state_with(|state| {
        let dispatch = ConversationDispatch {
            id: "d1".into(),
            bot: "chip-bot".into(),
            project: "brk1".into(),
            assignment: "Read the retry path".into(),
            state: "running".into(),
            ..ConversationDispatch::default()
        };
        chip_thread(
            state,
            LiveView {
                state: TurnState::Working,
                streaming: true,
                queued: 2,
                dispatches: [(dispatch.id.clone(), dispatch)].into_iter().collect(),
                works: vec![
                    WorkLive {
                        work: None,
                        entry: "live-turn".into(),
                        text: "Asking quality to read.".into(),
                        streaming: true,
                        ..WorkLive::default()
                    },
                    WorkLive {
                        work: Some("d1".into()),
                        entry: "dispatch-d1-entry".into(),
                        text: "Reading the retry path.".into(),
                        streaming: true,
                        steps: Some(4),
                        last_tool: Some("read".into()),
                        ..WorkLive::default()
                    },
                ],
                ..LiveView::default()
            },
        );
    });
    let chip = running.live_chip().expect("running work shows a chip");
    assert_eq!(chip.running, 2);
    assert!(chip.working);
    assert_eq!(chip.queued, 2);
    assert_eq!(chip.label, "2 running · 2 queued");
    assert_eq!(chip.details.len(), 3, "two works rows plus the queued count");
    let dispatch = chip.details.iter().find(|detail| detail.key == "work-d1").expect("dispatch row");
    assert_eq!(dispatch.label, "Quality · Read the retry path");
    assert_eq!(dispatch.meta, "working · read · 4 steps");
    let turn = chip.details.iter().find(|detail| detail.key == "turn-0").expect("conversation row");
    assert_eq!(turn.meta, "working");
    let queued = chip.details.last().expect("queued row");
    assert_eq!(queued.key, "queued");
    assert_eq!(queued.label, "2 queued messages");

    // Home never shows the conversation chip; full-width issues hide the conversation too.
    running.page = Page::Home;
    assert!(running.live_chip().is_none());
    running.page = Page::Thread;
    running.issues_full = true;
    if running.has_issue_surface() {
        assert!(running.live_chip().is_none(), "no chip when the conversation is not drawn");
    }
    running.issues_full = false;
    running.toggle_live_chip();
    assert!(running.live_chip_open);
    running.open_thread("chip-thread");
    assert!(running.live_chip_open, "reopening the same thread keeps the detail");
    running.open_thread("other-thread");
    running.snapshot.captains[0].threads.push(ThreadView {
        id: "other-thread".into(),
        title: String::new(),
        entries: Vec::new(),
        live: LiveView::default(),
    });
    running.open_thread("other-thread");
    assert!(!running.live_chip_open, "a different thread starts folded");
}

#[test]
fn the_live_chip_sits_above_the_composer_without_shifting_it_and_expands_to_real_rows() {
    let idle = scene(demo::live_chip_idle_fixture);
    assert!(!has(&idle, "live-chip"), "an idle conversation draws no chip");
    let composer_idle = rect(&idle, "composer-field");
    let column_idle = rect(&idle, "composer-column");

    // Turning the same conversation live adds the chip without moving the composer or column.
    let mut live_toggle = scene(demo::live_chip_idle_fixture);
    live_toggle.update(|state, _| {
        for captain in &mut state.snapshot.captains {
            for thread in &mut captain.threads {
                if thread.id == "monkey-thread" {
                    thread.live.state = TurnState::Working;
                }
            }
        }
    });
    live_toggle.frame(0.0);
    settle(&mut live_toggle);
    assert!(has(&live_toggle, "live-chip"), "the chip appears for real live state");
    assert_eq!(rect(&live_toggle, "composer-field"), composer_idle, "the chip shifts no composer");
    assert_eq!(rect(&live_toggle, "composer-column"), column_idle, "the chip moves no column");

    let mut running = scene(demo::live_chip_running_fixture);
    let composer_collapsed = rect(&running, "composer-field");
    let chip = element(&running, "live-chip").expect("running chip");
    assert_eq!(chip.role, "button");
    assert_eq!(chip.label.as_deref(), Some("Show work detail — 2 running · 2 queued"));
    assert_eq!(chip.expanded, Some(false));
    assert_eq!(chip.fill, theme::raised());
    assert_eq!(chip.border_color, Some(theme::line()));
    assert_eq!(chip.radius, theme::RADIUS_CONTROL);
    assert_eq!(chip.rect[3], 28.0, "the chip is compact and out of flow");
    assert!(chip.focusable);
    assert_eq!(shown(&running, "live-chip-label"), "2 running · 2 queued");
    let column = element(&running, "composer-column").expect("composer column");
    assert!(
        chip.rect[1] + chip.rect[3] <= column.rect[1] + 0.5,
        "the chip sits above the composer: {:?} vs {:?}",
        chip.rect,
        column.rect
    );
    assert!(
        (chip.rect[0] - column.rect[0]).abs() < 0.6,
        "the chip aligns to the composer column's left edge"
    );
    for index in 0..9 {
        let cell = element(&running, &format!("live-chip-grid-cell-{index}"))
            .unwrap_or_else(|| panic!("grid cell {index}"));
        assert_eq!(cell.rect[2], 2.5);
        assert_eq!(cell.rect[3], 2.5);
        assert_eq!(cell.fill, theme::text(), "active cells carry the bright ink");
        assert!(cell.loop_phase.is_some(), "cell {index} pulses while work runs");
    }

    click(&mut running, "live-chip");
    assert!(running.state.live_chip_open);
    let expanded = element(&running, "live-chip").expect("expanded chip");
    assert_eq!(expanded.expanded, Some(true));
    assert_eq!(expanded.label.as_deref(), Some("Hide work detail — 2 running · 2 queued"));
    assert_eq!(rect(&running, "composer-field"), composer_collapsed, "expanding shifts no composer");
    let detail = element(&running, "live-chip-detail").expect("detail panel");
    assert_eq!(detail.fill, theme::popover());
    assert_eq!(detail.border_color, Some(theme::border()));
    assert_eq!(detail.radius, theme::RADIUS_CARD);
    assert_eq!(detail.rect[2], 380.0);
    assert!(
        detail.rect[1] + detail.rect[3] <= expanded.rect[1] + 0.5,
        "the detail sits above the chip: {:?} vs {:?}",
        detail.rect,
        expanded.rect
    );
    let details = running.state.live_chip().expect("chip").details;
    assert_eq!(details.len(), 3);
    for (index, item) in details.iter().enumerate() {
        assert_eq!(shown(&running, &format!("live-chip-detail-{index}-label")), item.label);
        if item.meta.is_empty() {
            assert!(!has(&running, &format!("live-chip-detail-{index}-meta")));
        } else {
            assert_eq!(shown(&running, &format!("live-chip-detail-{index}-meta")), item.meta);
        }
    }

    running.update(|_, tx| tx.focus("live-chip".to_string(), true));
    running.frame(0.0);
    running.frame(0.0);
    running.key(plain(Key::Enter));
    running.frame(0.0);
    settle(&mut running);
    assert!(!running.state.live_chip_open, "Enter folds the detail");
    assert!(!has(&running, "live-chip-detail"));
    running.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    running.frame(0.0);
    settle(&mut running);
    assert!(running.state.live_chip_open, "Space opens it again");
    assert!(has(&running, "live-chip-detail"));
}

#[test]
fn the_chip_detail_follows_the_live_state_and_reduced_motion_holds_the_grid_still() {
    let working = scene(demo::live_chip_working_fixture);
    let chip = working.state.live_chip().expect("working live fixture shows the chip");
    assert_eq!(shown(&working, "live-chip-label"), chip.label);
    assert!(chip.label.ends_with("3 queued"), "the queued count comes from live state: {}", chip.label);
    assert!(has(&working, "live-chip-grid-cell-0"));
    assert!(
        element(&working, "live-chip-grid-cell-0").expect("grid").loop_phase.is_some(),
        "motion keeps the active grid moving"
    );

    let mut expanded = scene(demo::live_chip_expanded_fixture);
    assert_eq!(element(&expanded, "live-chip").expect("chip").expanded, Some(true));
    assert!(has(&expanded, "live-chip-detail"));
    click(&mut expanded, "live-chip");
    assert!(!expanded.state.live_chip_open);
    assert!(!has(&expanded, "live-chip-detail"));

    let reduced = scene_with(demo::live_chip_running_fixture, (1440.0, 900.0), true);
    assert!(reduced.state.live_chip().is_some(), "the chip still names real work");
    for index in 0..9 {
        let cell = element(&reduced, &format!("live-chip-grid-cell-{index}"))
            .unwrap_or_else(|| panic!("reduced grid cell {index}"));
        assert!(cell.loop_phase.is_none(), "reduced motion holds cell {index} still");
        assert_eq!(
            cell.fill,
            if index == 0 { theme::text() } else { theme::muted_3() },
            "one still bright cell marks running work"
        );
    }
}

#[test]
fn existing_failure_surfaces_stay_inline_and_never_become_success_toasts() {
    let refusal = scene(demo::composer_refusal_fixture);
    let strip = element(&refusal, "error-strip").expect("the composer error strip");
    assert_eq!(strip.border_color, Some(theme::line()));
    let header = element(&refusal, "header-error").expect("the daemon's refusal");
    assert_eq!(
        header.text.as_deref(),
        Some("attachment \"/home/otter/Projects/queue-processor/missing-spec.md\" was not found")
    );
    assert_eq!(header.text_color, Some(theme::danger()));
    assert!(has(&refusal, "error-dismiss"));
    assert!(!has(&refusal, "toast"), "an error is not dressed as a success toast");

    let failed = scene(demo::dispatch_failed_scene);
    let state_word = element(&failed, "part-turn-1-state").expect("dispatch state");
    assert_eq!(state_word.text.as_deref(), Some("failed"));
    assert_eq!(state_word.text_color, Some(theme::danger()), "a failed dispatch keeps danger ink");
    let reason = element(&failed, "part-turn-1-reason").expect("dispatch reason");
    assert_eq!(reason.text.as_deref(), Some("The worker could not start in the project folder."));
    assert!(!has(&failed, "toast"));
}

#[test]
fn the_bound_close_control_carries_its_keycap_and_the_unbound_rail_toggle_stays_keyless() {
    let rows: Vec<_> = shortcuts::SHORTCUTS
        .iter()
        .filter(|row| row.action == "Close the new issue dialog")
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].keys, ["Esc"]);

    let mut runtime = scene(demo::issue_compose_enriched_fixture_scene);
    let close = element(&runtime, "issue-modal-close").expect("the issue modal close control");
    assert_eq!(close.label.as_deref(), Some("Close new issue"));
    assert_eq!(close.help.as_deref(), Some("Close new issue Esc"));
    let rect = close.rect;
    runtime.pointer_move(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    runtime.frame(0.01);
    runtime.frame(1.0);
    let (text, tip) = runtime.help_tooltip().expect("the close tooltip opens on hover");
    assert_eq!(text, "Close new issue Esc");
    assert!(tip[3] >= 28.0, "the shared tooltip look carries the 20-point keycap: {tip:?}");
    runtime.pointer_leave();

    let mut home = scene(demo::home_scene);
    let bots = element(&home, "titlebar-bots").expect("the rail toggle");
    let label = bots.label.clone().expect("rail toggle label");
    assert_eq!(bots.help.as_deref(), Some(label.as_str()));
    assert!(
        !bot_or_help_key(&label),
        "the unbound rail toggle carries no keycap: {label}"
    );
    let rect = bots.rect;
    home.pointer_move(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    home.frame(0.01);
    home.frame(1.0);
    let (text, tip) = home.help_tooltip().expect("the rail toggle tooltip opens");
    assert_eq!(text, label, "the tooltip names only the action, with no invented key");
    assert!(tip[3] < 28.0 || !text.contains("Esc"), "no keycap suffix on an unbound control");
}

fn bot_or_help_key(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    lower.ends_with(" esc") || lower.ends_with(" ctrl k") || lower.ends_with(" enter") || lower.ends_with(" s")
}
