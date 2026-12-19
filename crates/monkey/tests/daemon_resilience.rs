//! The window against a missing or restarting daemon: the persistent disconnected banner,
//! honest live-row staleness, and a draft that survives a failing send.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::state::{
    Backend, BotKind, BotView, CaptainView, ConversationDispatch, EntryView, HomeView,
    Link, LiveReply, LiveView, Page, PartView, ProjectView, Snapshot, State, ThreadBrief,
    ThreadLive, ThreadView, ToolOutput, TurnState, WorkLive,
};
use monkey::theme;
use monkey::view::view;
use rune::{Env, Runtime, TextEdit};

const OFFLINE: &str =
    "monkeyd is not running at /tmp/monkey.sock: start it with `monkeyd serve`";

struct Fake {
    snapshot: Mutex<Result<Snapshot, String>>,
    empty_live: Mutex<bool>,
    sent: Mutex<Vec<String>>,
    send_failure: Mutex<Option<String>>,
    send_hold: Mutex<Option<Duration>>,
}

impl Fake {
    fn new(snapshot: Snapshot) -> Fake {
        Fake {
            snapshot: Mutex::new(Ok(snapshot)),
            empty_live: Mutex::new(false),
            sent: Mutex::new(Vec::new()),
            send_failure: Mutex::new(None),
            send_hold: Mutex::new(None),
        }
    }

    fn disconnect(&self) {
        *self.snapshot.lock().unwrap() = Err(OFFLINE.to_string());
    }

    fn reconnect(&self, snapshot: Snapshot) {
        *self.snapshot.lock().unwrap() = Ok(snapshot);
    }
}

impl Backend for Fake {
    fn snapshot(&self) -> Result<Snapshot, String> {
        self.snapshot.lock().unwrap().clone()
    }

    fn poll_live(&self, _fetch_asks: bool) -> Result<LiveReply, String> {
        if *self.empty_live.lock().unwrap() {
            return Ok(LiveReply::default());
        }
        let snapshot = self.snapshot.lock().unwrap().clone()?;
        let mut threads = Vec::new();
        let mut captains = Vec::new();
        for captain in &snapshot.captains {
            captains.push((captain.id.clone(), captain.turn));
            for thread in &captain.threads {
                threads.push(ThreadLive {
                    thread: thread.id.clone(),
                    status: thread.live.state,
                    entry: thread.live.entry.clone(),
                    open_asks: 0,
                    streaming: thread.live.streaming,
                    settled: thread.live.settled,
                    text: thread.live.text.clone(),
                    thinking: thread.live.thinking.clone(),
                    tools: thread.live.tools.clone(),
                    works: thread.live.works.clone(),
                    context_percent: thread.live.context_percent,
                    queued: thread.live.queued,
                    dispatches: Some(thread.live.dispatches.values().cloned().collect()),
                    unread: None,
                    started_at: None,
                    thinking_blocks: Vec::new(),
                });
            }
        }
        Ok(LiveReply {
            threads,
            captains,
            asks: None,
        })
    }

    fn send(&self, text: &str) -> Result<(), String> {
        self.sent.lock().unwrap().push(text.to_string());
        if let Some(hold) = *self.send_hold.lock().unwrap() {
            std::thread::sleep(hold);
        }
        if let Some(failure) = self.send_failure.lock().unwrap().clone() {
            return Err(failure);
        }
        if let Ok(snapshot) = self.snapshot.lock().unwrap().as_mut()
            && let Some(thread) = snapshot
                .captains
                .first_mut()
                .and_then(|captain| captain.threads.first_mut())
        {
            let next = thread.entries.len();
            thread.entries.push(EntryView {
                id: format!("stored-{next}"),
                role: "person".into(),
                parts: vec![PartView::Text(text.to_string())],

                route: None,
                reply_to: None,
                duration_ms: None,
            });
        }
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
}

fn healthy() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "p1".into(),
            name: "demo".into(),
            roots: Vec::new(),
        }),
        bots: vec![BotView {
            id: "c1".into(),
            name: "Monkey".into(),
            kind: BotKind::Root,
            charter: "The root bot.".into(),
            project: None,
            thread: Some("t1".into()),
            catch_up: "the answer landed".into(),
            updated_at: "14:31".into(),
            avatar: None,
        }],
        home: HomeView {
            root_bot: "c1".into(),
            root_catch_up: "the answer landed".into(),
            root_updated: "14:31".into(),
            threads: vec![ThreadBrief {
                id: "t1".into(),
                bot: "c1".into(),
                bot_kind: BotKind::Root,
                project: None,
                status: TurnState::Idle,
                open_asks: 0,
                last_at: "14:31".into(),
                last_text: "the answer".into(),
            }],
            ..Default::default()
        },
        home_works: Vec::new(),
        project_names: vec![("p1".into(), "demo".into())],
        captains: vec![CaptainView {
            id: "c1".into(),
            name: "Monkey".into(),
            turn: TurnState::Idle,
            threads: vec![ThreadView {
                id: "t1".into(),
                title: "hello captain".into(),
                entries: vec![
                    EntryView {
                        id: "e1".into(),
                        role: "person".into(),
                        parts: vec![PartView::Text("hello captain".into())],

                        route: None,
                        reply_to: None,
                        duration_ms: None,
                    },
                    EntryView {
                        id: "e2".into(),
                        role: "captain".into(),
                        parts: vec![PartView::Text("the answer".into())],

                        route: None,
                        reply_to: None,
                        duration_ms: None,
                    },
                ],
                live: LiveView::default(),
            }],
        }],
        plan: None,
        issues: Vec::new(),
        asks: Vec::new(),
        unread: Default::default(),
    }
}

fn working() -> Snapshot {
    let dispatch = ConversationDispatch {
        id: "d1".into(),
        bot: "c1".into(),
        project: "p1".into(),
        state: "running".into(),
        ..Default::default()
    };
    let mut snapshot = healthy();
    snapshot.captains[0].turn = TurnState::Working;
    snapshot.captains[0].threads[0].live = LiveView {
        entry: "live-1".into(),
        state: TurnState::Working,
        streaming: true,
        settled: false,
        text: "Reading the retry path".into(),
        works: vec![
            WorkLive {
                work: None,
                entry: "live-1".into(),
                text: "Reading the retry path".into(),
                streaming: true,
                settled: false,
                ..Default::default()
            },
            WorkLive {
                work: Some("d1".into()),
                entry: "dispatch-entry".into(),
                text: "Child reading the worker".into(),
                streaming: true,
                settled: false,
                ..Default::default()
            },
        ],
        dispatches: vec![("d1".to_string(), dispatch)].into_iter().collect(),
        ..Default::default()
    };
    snapshot
}

fn wait_state(state: &mut State, timeout: Duration, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + timeout;
    loop {
        state.apply();
        if ready(state) {
            return;
        }
        assert!(Instant::now() < deadline, "the window never reached the state waited for");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn runtime_with(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    wait_state(&mut state, Duration::from_secs(2), |state| {
        state.snapshot.project.is_some() || state.error.is_some()
    });
    let mut runtime = Runtime::new(state, view, (1080.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

/// Applies arriving readings and draws frames until `ready` holds. The worker polls on its
/// own clock; this only drives the UI side.
fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(0.0);
        if ready(&runtime.state) {
            return;
        }
        assert!(Instant::now() < deadline, "the window never reached the state waited for");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn drain(runtime: &mut Runtime<State>) {
    for _ in 0..5 {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(0.0);
        std::thread::sleep(Duration::from_millis(5));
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

fn count_key(runtime: &Runtime<State>, key: &str) -> usize {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.key.as_deref() == Some(key))
        .count()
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

fn open(runtime: &mut Runtime<State>, thread: &str) {
    runtime.update(|state, tx| {
        state.open_thread(thread);
        tx.instant();
    });
    runtime.frame(0.0);
}

fn set_draft(runtime: &mut Runtime<State>, text: &str) {
    runtime.update(|state, tx| {
        state.draft = TextEdit::new(text);
        tx.instant();
    });
    runtime.frame(0.0);
}

fn go_home(runtime: &mut Runtime<State>) {
    runtime.update(|state, tx| {
        state.go_home();
        tx.instant();
    });
    runtime.frame(0.0);
}

/// A failed poll raises one slim muted banner at the window level, it stays across failed
/// refreshes and conversation switches, and the next successful read clears it and its error.
#[test]
fn daemon_banner_appears_on_a_failed_poll_and_clears_on_the_next_success() {
    let fake = Arc::new(Fake::new(healthy()));
    let mut runtime = runtime_with(Arc::clone(&fake));
    assert!(!runtime.state.daemon_offline);
    assert!(!drawn(&runtime, "daemon-banner"));

    // The daemon disappears between polls; the worker's own poll is what notices.
    fake.disconnect();
    pump(&mut runtime, |state| state.daemon_offline);

    assert_eq!(runtime.state.page, Page::Home);
    assert_eq!(count_key(&runtime, "daemon-banner"), 1, "one banner, not one per failure");
    let state_word = element(&runtime, "daemon-banner-state");
    assert_eq!(state_word.text.as_deref(), Some("Daemon disconnected"));
    assert_eq!(state_word.text_color, Some(theme::muted()), "muted, not danger, on the panel");
    assert_eq!(
        element(&runtime, "daemon-banner-detail").text_color,
        Some(theme::muted())
    );
    let banner = element(&runtime, "daemon-banner").rect;
    assert!(banner[3] <= 34.0, "the banner is a slim hairline row: {banner:?}");

    // Failed refreshes while the socket stays down do not stack a second banner.
    for _ in 0..3 {
        runtime.state.link.refresh();
        std::thread::sleep(Duration::from_millis(20));
        drain(&mut runtime);
    }
    assert_eq!(count_key(&runtime, "daemon-banner"), 1, "repeated failures stack nothing");
    assert!(shown(&runtime).contains("Daemon disconnected"));

    // Every conversation carries the same window-level banner.
    open(&mut runtime, "t1");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(count_key(&runtime, "daemon-banner"), 1);
    assert!(shown(&runtime).contains("Daemon disconnected"));

    // The first read that works clears the banner and the read's own error.
    fake.reconnect(healthy());
    runtime.state.link.refresh();
    pump(&mut runtime, |state| !state.daemon_offline);
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "daemon-banner"), "a successful read clears the banner");
    assert!(runtime.state.error.is_none(), "the read failure does not outlive the read");
    go_home(&mut runtime);
    assert!(!drawn(&runtime, "daemon-banner"));
}

/// A read failure raises the banner but keeps a real per-action refusal readable, and
/// dismissing the refusal leaves the persistent banner in place.
#[test]
fn a_read_failure_never_overwrites_a_command_error() {
    let fake = Arc::new(Fake::new(healthy()));
    let refusal = "the daemon refused the message: conversation is busy";
    *fake.send_failure.lock().unwrap() = Some(refusal.to_string());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open(&mut runtime, "t1");

    set_draft(&mut runtime, "keep my words");
    click(&mut runtime, "send");
    pump(&mut runtime, |state| {
        state.error.as_deref() == Some(refusal) && state.draft.text == "keep my words"
    });
    let entries = &runtime.state.shown_thread().expect("the thread").entries;
    assert!(
        entries.iter().all(|entry| !entry.id.starts_with("pending-")),
        "the failed send's optimistic row is taken back: {entries:?}"
    );

    fake.disconnect();
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.daemon_offline);
    runtime.frame(0.0);
    assert_eq!(
        runtime.state.error.as_deref(),
        Some(refusal),
        "the read failure does not overwrite the real per-action error"
    );
    assert!(
        shown(&runtime).contains(refusal),
        "the per-action error stays readable beside the banner"
    );
    assert!(drawn(&runtime, "daemon-banner"));

    click(&mut runtime, "error-dismiss");
    assert!(runtime.state.error.is_none(), "the per-action error can be dismissed");
    assert!(drawn(&runtime, "daemon-banner"), "the banner persists until a read succeeds");
}

/// Held live work reads unconfirmed while the daemon is unreachable — never a breathing
/// "working" row — and clears when the next successful settled reading arrives.
#[test]
fn live_rows_read_unconfirmed_when_disconnected_and_clear_on_settled() {
    let fake = Arc::new(Fake::new(working()));
    let mut runtime = runtime_with(Arc::clone(&fake));
    open(&mut runtime, "t1");
    assert!(drawn(&runtime, "entry-live-1-attribution"));
    assert!(!drawn(&runtime, "entry-live-1-unconfirmed"));
    assert_eq!(
        element(&runtime, "live-dispatch-d1-state").text.as_deref(),
        Some("working")
    );

    fake.disconnect();
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.daemon_offline);
    runtime.frame(0.0);

    let turn_word = element(&runtime, "entry-live-1-unconfirmed");
    assert_eq!(turn_word.text.as_deref(), Some("Unconfirmed"));
    assert_eq!(turn_word.text_color, Some(theme::muted()));
    let dispatch_word = element(&runtime, "live-dispatch-d1-state");
    assert_eq!(dispatch_word.text.as_deref(), Some("unconfirmed"));
    assert_eq!(dispatch_word.text_color, Some(theme::muted()));
    assert!(!shown(&runtime).contains("working"), "nothing still claims to be working");
    assert!(drawn(&runtime, "daemon-banner"));

    fake.reconnect(healthy());
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        !state.daemon_offline
            && state.shown_thread().is_some_and(|thread| {
                thread.live.works.is_empty() && thread.live.state == TurnState::Idle
            })
            && state.live_works().is_empty()
    });
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "daemon-banner"));
    assert!(!drawn(&runtime, "entry-live-1-attribution"), "the stale live row is gone");
    assert!(!drawn(&runtime, "live-dispatch-d1"), "the stale dispatch row is gone");
    assert!(!shown(&runtime).contains("Unconfirmed"));
}

/// A settled, empty live reading names no work for the thread, so applying it clears the
/// held rows rather than leaving them drawn.
#[test]
fn a_settled_empty_live_reading_clears_held_work() {
    let mut snapshot = working();
    let reply = LiveReply {
        threads: vec![ThreadLive {
            thread: "t1".into(),
            status: TurnState::Idle,
            settled: true,
            works: Vec::new(),
            ..Default::default()
        }],
        captains: vec![("c1".into(), TurnState::Idle)],
        asks: None,
    };
    assert!(snapshot.apply_live(&reply));
    let thread = &snapshot.captains[0].threads[0];
    assert!(thread.live.works.is_empty());
    assert_eq!(thread.live.state, TurnState::Idle);
    assert!(!thread.live.streaming);
    assert!(thread.live.text.is_empty());
    assert_eq!(snapshot.captains[0].turn, TurnState::Idle);
}

/// An empty live route after a restart (no threads named) forces the authoritative store
/// read so held live work cannot hang on screen.
#[test]
fn an_empty_live_route_after_restart_clears_held_rows() {
    let fake = Arc::new(Fake::new(working()));
    let mut runtime = runtime_with(Arc::clone(&fake));
    open(&mut runtime, "t1");
    assert!(drawn(&runtime, "entry-live-1-attribution"));

    *fake.empty_live.lock().unwrap() = true;
    fake.reconnect(healthy());
    pump(&mut runtime, |state| {
        state.shown_thread().is_some_and(|thread| {
            thread.live.works.is_empty() && thread.live.state == TurnState::Idle
        }) && state.live_works().is_empty()
    });
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "entry-live-1-attribution"));
    assert!(!drawn(&runtime, "live-dispatch-d1"));
    assert!(!drawn(&runtime, "daemon-banner"), "the daemon answered; it is not offline");
}

/// The draft survives a failed send through the disconnect and the reconnect, and the
/// restored words are not lost when the per-action error arrives.
#[test]
fn draft_survives_a_failed_send_and_reconnect() {
    let fake = Arc::new(Fake::new(healthy()));
    let refusal = "could not talk to monkeyd: Connection refused (os error 111)";
    let mut runtime = runtime_with(Arc::clone(&fake));
    open(&mut runtime, "t1");

    // The daemon goes away while the conversation is open, then the send fails on the
    // dead socket.
    fake.disconnect();
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.daemon_offline);
    *fake.send_failure.lock().unwrap() = Some(refusal.to_string());
    set_draft(&mut runtime, "Keep these words");
    click(&mut runtime, "send");
    pump(&mut runtime, |state| {
        state.error.as_deref() == Some(refusal)
            && state.draft.text == "Keep these words"
            && state.daemon_offline
    });
    runtime.frame(0.0);
    assert!(drawn(&runtime, "daemon-banner"));
    assert!(shown(&runtime).contains("Daemon disconnected"));
    assert_eq!(runtime.state.draft.text, "Keep these words", "the draft survives the failure");
    let entries = &runtime.state.shown_thread().expect("the thread").entries;
    assert!(
        entries.iter().all(|entry| !entry.id.starts_with("pending-")),
        "the failed send leaves no phantom person row: {entries:?}"
    );

    fake.reconnect(healthy());
    runtime.state.link.refresh();
    pump(&mut runtime, |state| !state.daemon_offline);
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "daemon-banner"));
    assert_eq!(
        runtime.state.draft.text, "Keep these words",
        "the draft is still there after reconnect"
    );
    assert_eq!(
        runtime.state.error.as_deref(),
        Some(refusal),
        "the refused send's error waits for the person"
    );
}

/// While a send is still in flight (and will fail), pressing send again with the same words
/// does not post a second copy; once the answer lands the retry is free again.
#[test]
fn send_does_not_double_send_while_a_send_is_failing() {
    let fake = Arc::new(Fake::new(healthy()));
    *fake.send_failure.lock().unwrap() = Some("POST /messages: connection reset".into());
    *fake.send_hold.lock().unwrap() = Some(Duration::from_millis(180));
    let mut runtime = runtime_with(Arc::clone(&fake));
    open(&mut runtime, "t1");
    set_draft(&mut runtime, "retry me");

    click(&mut runtime, "send");
    assert_eq!(runtime.state.draft.text, "", "the first press clears the box");
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(fake.sent.lock().unwrap().len(), 1);

    // The same words with the first send still unanswered: the send control is not ready
    // and pressing it again is the same send, not a second one.
    runtime.update(|state, _| state.draft = TextEdit::new("retry me"));
    runtime.frame(0.0);
    assert!(runtime.state.send_busy());
    assert_ne!(
        element(&runtime, "send").fill.hex(),
        theme::accent().hex(),
        "the send control is not dressed to send while the same send is in flight"
    );
    click(&mut runtime, "send");
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["retry me"], "no double send");

    pump(&mut runtime, |state| {
        state.error.as_deref() == Some("POST /messages: connection reset")
            && state.draft.text == "retry me"
    });
    assert_eq!(fake.sent.lock().unwrap().len(), 1);
    assert!(!runtime.state.send_busy(), "the failure frees the retry");

    *fake.send_failure.lock().unwrap() = None;
    *fake.send_hold.lock().unwrap() = None;
    click(&mut runtime, "send");
    pump(&mut runtime, |_| fake.sent.lock().unwrap().len() == 2);
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["retry me", "retry me"]);
}
