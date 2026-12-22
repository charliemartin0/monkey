use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::state::{AskResolution, AskView, Backend, BotInboxRow, BotInboxView, BotInboxWait, BotInboxWaitError, BotInboxWaitReason, Link, LiveReply, Page, Snapshot, State, ToolOutput};
use monkey::{demo, view::view};
use rune::{Env, Runtime};

struct Fake {
    answers: Mutex<Vec<String>>,
}

impl Backend for Fake {
    fn snapshot(&self) -> Result<Snapshot, String> { Ok(demo::snapshot()) }
    fn poll_live(&self, _: bool) -> Result<LiveReply, String> { Ok(LiveReply::default()) }
    fn send(&self, _: &str) -> Result<(), String> { Ok(()) }
    fn set_issue_status(&self, _: &str, _: &str, _: &str) -> Result<(), String> { Ok(()) }
    fn answer_ask(&self, ask: &str, _: Option<&str>, _: bool) -> Result<(), String> {
        self.answers.lock().unwrap().push(ask.to_string());
        Ok(())
    }
    fn tool_output(&self, _: &str) -> Result<ToolOutput, String> { Ok(ToolOutput::Settled) }
    fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
        let root = bot == "monkey";
        let ask = AskView {
            id: format!("{bot}-ask"), captain: bot.into(), thread: "owned-thread".into(),
            question: "Which option?".into(), detail: None, options: vec!["Yes".into()],
            approval: false, opened_at: "12:00".into(), resolution: AskResolution::Open, proposal: None,
        };
        Ok(BotInboxView {
            bot: bot.into(), kind: if root { "root" } else { "specialist" }.into(), completions: Vec::new(),
            asks: vec![BotInboxRow {
                bot: bot.into(), thread: "owned-thread".into(), project: None,
                audience: if root { "person" } else { "parent" }.into(), actionable: root, ask,
            }],
        })
    }
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
    runtime.elements().iter().any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        runtime.update(|state, tx| { state.apply(); tx.instant(); });
        runtime.frame(0.05);
        if ready(&runtime.state) { return; }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("inbox response did not arrive");
}

#[test]
fn inboxes_show_owned_asks_without_enabling_parent_addressed_answers() {
    let fake = Arc::new(Fake { answers: Mutex::new(Vec::new()) });
    let mut state = State::new(Link::new(fake.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((id, Some(Ok(_)))) if id == "quality-lead"));
    assert_eq!(runtime.state.page, Page::BotInbox("quality-lead".into()));
    assert!(has(&runtime, "bot-inbox-with-bots"));
    assert!(!has(&runtime, "bot-inbox-needs-you"));
    assert!(has(&runtime, "bot-inbox-ask-quality-lead-ask"));
    assert!(!has(&runtime, "ask-quality-lead-ask-opt-0"));
    assert!(fake.answers.lock().unwrap().is_empty());

    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((id, Some(Ok(_)))) if id == "monkey"));
    assert!(has(&runtime, "ask-monkey-ask-opt-0"));
    runtime.click("ask-monkey-ask-opt-0");
    runtime.frame(0.0);
    pump(&mut runtime, |state| state.cleared_home_asks.contains("monkey-ask"));
    assert_eq!(fake.answers.lock().unwrap().as_slice(), ["monkey-ask"]);
    assert!(!has(&runtime, "ask-monkey-ask"));
}

#[test]
fn inbox_decision_selection_survives_new_rows_and_refresh() {
    let fake = Arc::new(Fake { answers: Mutex::new(Vec::new()) });
    let mut state = State::new(Link::new(fake.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(_))))));
    runtime.update(|state, _| {
        let (_, Some(Ok(inbox))) = state.bot_inbox.as_mut().unwrap() else { panic!("missing inbox") };
        let mut second = inbox.asks[0].clone();
        second.ask.id = "second".into();
        second.ask.question = "Another question?".into();
        inbox.asks.insert(0, second);
    });
    runtime.frame(0.0);
    assert!(has(&runtime, "ask-monkey-ask-opt-0"));
    assert!(has(&runtime, "bot-inbox-expand-second"));
    assert!(!has(&runtime, "ask-second-opt-0"));
    runtime.click("bot-inbox-expand-second");
    runtime.frame(0.0);
    assert!(has(&runtime, "ask-second-opt-0"));
    assert!(has(&runtime, "bot-inbox-expand-monkey-ask"));
    runtime.update(|state, _| {
        state.home_ask_draft_mut("second").text = "Draft answer".into();
        state.open_bot_inbox("monkey");
        assert!(matches!(&state.bot_inbox, Some((_, Some(Ok(_))))));
    });
    assert_eq!(runtime.state.home_ask_drafts["second"].text, "Draft answer");
    assert_eq!(runtime.state.bot_inbox_expanded["monkey"].as_deref(), Some("second"));
}

#[test]
fn failed_refresh_keeps_the_focused_inbox_and_reports_the_error() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct RefreshBackend {
        fake: Fake,
        fail: AtomicBool,
    }
    impl Backend for RefreshBackend {
        fn snapshot(&self) -> Result<Snapshot, String> { self.fake.snapshot() }
        fn poll_live(&self, live: bool) -> Result<LiveReply, String> { self.fake.poll_live(live) }
        fn send(&self, text: &str) -> Result<(), String> { self.fake.send(text) }
        fn set_issue_status(&self, p: &str, i: &str, status: &str) -> Result<(), String> {
            self.fake.set_issue_status(p, i, status)
        }
        fn answer_ask(&self, ask: &str, text: Option<&str>, decline: bool) -> Result<(), String> {
            self.fake.answer_ask(ask, text, decline)
        }
        fn tool_output(&self, id: &str) -> Result<ToolOutput, String> { self.fake.tool_output(id) }
        fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
            if self.fail.load(Ordering::SeqCst) {
                Err("temporary inbox error".into())
            } else {
                self.fake.bot_inbox(bot)
            }
        }
    }
    let backend = Arc::new(RefreshBackend {
        fake: Fake { answers: Mutex::new(Vec::new()) },
        fail: AtomicBool::new(false),
    });
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(_))))));
    runtime.update(|_, tx| tx.focus("ask-monkey-ask-opt-0", true));
    runtime.frame(0.0);
    backend.fail.store(true, Ordering::SeqCst);
    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    pump(&mut runtime, |state| state.bot_inbox_refresh_errors.contains_key("monkey"));
    assert!(has(&runtime, "bot-inbox-refresh-error"));
    assert!(runtime.elements().iter().any(|element|
        element.key.as_deref() == Some("ask-monkey-ask-opt-0") && element.focused));
    assert!(matches!(&runtime.state.bot_inbox, Some((_, Some(Ok(_))))));
    backend.fail.store(false, Ordering::SeqCst);
    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    pump(&mut runtime, |state| !state.bot_inbox_refresh_errors.contains_key("monkey"));
    assert!(!has(&runtime, "bot-inbox-refresh-error"));
}

#[test]
fn inbox_composer_drafts_stay_with_their_bot() {
    let fake = Arc::new(Fake { answers: Mutex::new(Vec::new()) });
    let mut state = State::new(Link::new(fake));
    state.snapshot = demo::snapshot();
    state.draft = rune::TextEdit::new("Home draft");
    state.open_bot_inbox("quality-lead");
    assert!(state.draft.text.is_empty());
    state.draft = rune::TextEdit::new("Project draft");
    state.open_bot_inbox("monkey");
    assert_eq!(state.bot_inbox_tabs, ["quality-lead", "monkey"]);
    assert!(state.draft.text.is_empty());
    state.open_bot_inbox("quality-lead");
    assert_eq!(state.draft.text, "Project draft");
    state.go_home();
    assert_eq!(state.draft.text, "Home draft");
}

#[test]
fn late_refresh_does_not_replace_the_newer_inbox() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Racing {
        fake: Fake,
        calls: AtomicUsize,
        release: Mutex<std::sync::mpsc::Sender<()>>,
        wait: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl Backend for Racing {
        fn snapshot(&self) -> Result<Snapshot, String> { self.fake.snapshot() }
        fn poll_live(&self, live: bool) -> Result<LiveReply, String> { self.fake.poll_live(live) }
        fn send(&self, text: &str) -> Result<(), String> { self.fake.send(text) }
        fn set_issue_status(&self, p: &str, i: &str, s: &str) -> Result<(), String> { self.fake.set_issue_status(p, i, s) }
        fn answer_ask(&self, a: &str, t: Option<&str>, d: bool) -> Result<(), String> { self.fake.answer_ask(a, t, d) }
        fn tool_output(&self, id: &str) -> Result<ToolOutput, String> { self.fake.tool_output(id) }
        fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                self.wait.lock().unwrap().recv_timeout(Duration::from_secs(2)).unwrap();
                std::thread::sleep(Duration::from_millis(50));
            } else {
                self.release.lock().unwrap().send(()).unwrap();
            }
            let mut inbox = self.fake.bot_inbox(bot)?;
            inbox.asks[0].ask.question = format!("response {call}");
            Ok(inbox)
        }
    }
    let (release, wait) = std::sync::mpsc::channel();
    let backend = Arc::new(Racing {
        fake: Fake { answers: Mutex::new(Vec::new()) },
        calls: AtomicUsize::new(0), release: Mutex::new(release), wait: Mutex::new(wait),
    });
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    let deadline = Instant::now() + Duration::from_secs(2);
    while backend.calls.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    runtime.update(|state, _| state.open_bot_inbox("monkey"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.asks[0].ask.question == "response 1"));
    std::thread::sleep(Duration::from_millis(100));
    runtime.update(|state, _| { state.apply(); });
    assert!(matches!(&runtime.state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.asks[0].ask.question == "response 1"));
}

#[test]
fn completion_acknowledgement_waits_for_success_and_keeps_refusals() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use monkey::state::{BotInboxCompletion, ConversationDispatch, ConversationResult};
    struct AckBackend {
        fake: Fake,
        refuse: AtomicBool,
        acknowledged: AtomicBool,
    }
    impl Backend for AckBackend {
        fn snapshot(&self) -> Result<Snapshot, String> { self.fake.snapshot() }
        fn poll_live(&self, live: bool) -> Result<LiveReply, String> { self.fake.poll_live(live) }
        fn send(&self, text: &str) -> Result<(), String> { self.fake.send(text) }
        fn set_issue_status(&self, p: &str, i: &str, s: &str) -> Result<(), String> { self.fake.set_issue_status(p, i, s) }
        fn answer_ask(&self, a: &str, t: Option<&str>, d: bool) -> Result<(), String> { self.fake.answer_ask(a, t, d) }
        fn tool_output(&self, id: &str) -> Result<ToolOutput, String> { self.fake.tool_output(id) }
        fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
            let mut inbox = self.fake.bot_inbox(bot)?;
            if !self.acknowledged.load(Ordering::SeqCst) {
                inbox.completions.push(BotInboxCompletion {
                    revision: 7,
                    dispatch: ConversationDispatch {
                        id: "work".into(), bot: bot.into(), state: "settled".into(), assignment: "Repair".into(),
                        result: Some(ConversationResult { summary: "Fixed.".into(), ..Default::default() }),
                        ..Default::default()
                    },
                    evidence: Vec::new(),
                });
            }
            Ok(inbox)
        }
        fn acknowledge_completion(&self, _: &str, _: &str, revision: u64) -> Result<(), String> {
            assert_eq!(revision, 7);
            if self.refuse.load(Ordering::SeqCst) {
                Err("The completion changed; refresh.".into())
            } else {
                self.acknowledged.store(true, Ordering::SeqCst);
                Ok(())
            }
        }
    }
    let backend = Arc::new(AckBackend {
        fake: Fake { answers: Mutex::new(Vec::new()) },
        refuse: AtomicBool::new(true), acknowledged: AtomicBool::new(false),
    });
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(inbox)))) if !inbox.completions.is_empty()));
    runtime.click("bot-inbox-completion-work-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "bot-inbox-ack-work"));
    runtime.click("bot-inbox-ack-work");
    pump(&mut runtime, |state| !state.completion_errors.is_empty());
    assert!(has(&runtime, "bot-inbox-completion-work"));
    assert!(has(&runtime, "bot-inbox-ack-error-work"));
    backend.refuse.store(false, Ordering::SeqCst);
    runtime.click("bot-inbox-ack-work");
    pump(&mut runtime, |state| backend.acknowledged.load(Ordering::SeqCst) && state.pending_completions.is_empty());
    assert!(!has(&runtime, "bot-inbox-completion-work"));
}

#[test]
fn old_acknowledgement_does_not_hide_a_refreshed_completion_revision() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use monkey::state::{BotInboxCompletion, ConversationDispatch, ConversationResult};
    struct RacingAck {
        fake: Fake,
        revision: AtomicU64,
        started: AtomicBool,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl Backend for RacingAck {
        fn snapshot(&self) -> Result<Snapshot, String> { self.fake.snapshot() }
        fn poll_live(&self, live: bool) -> Result<LiveReply, String> { self.fake.poll_live(live) }
        fn send(&self, text: &str) -> Result<(), String> { self.fake.send(text) }
        fn set_issue_status(&self, p: &str, i: &str, s: &str) -> Result<(), String> { self.fake.set_issue_status(p, i, s) }
        fn answer_ask(&self, a: &str, t: Option<&str>, d: bool) -> Result<(), String> { self.fake.answer_ask(a, t, d) }
        fn tool_output(&self, id: &str) -> Result<ToolOutput, String> { self.fake.tool_output(id) }
        fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
            let mut inbox = self.fake.bot_inbox(bot)?;
            inbox.completions.push(BotInboxCompletion {
                revision: self.revision.load(Ordering::SeqCst),
                dispatch: ConversationDispatch {
                    id: "work".into(), bot: bot.into(), state: "settled".into(), assignment: "Repair".into(),
                    result: Some(ConversationResult { summary: "Fixed.".into(), ..Default::default() }),
                    ..Default::default()
                },
                evidence: Vec::new(),
            });
            Ok(inbox)
        }
        fn acknowledge_completion(&self, _: &str, _: &str, revision: u64) -> Result<(), String> {
            assert_eq!(revision, 7);
            self.started.store(true, Ordering::SeqCst);
            self.release.lock().unwrap().recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        }
    }
    let (release, wait) = std::sync::mpsc::channel();
    let backend = Arc::new(RacingAck {
        fake: Fake { answers: Mutex::new(Vec::new()) },
        revision: AtomicU64::new(7), started: AtomicBool::new(false), release: Mutex::new(wait),
    });
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.completions[0].revision == 7));
    runtime.click("bot-inbox-completion-work-toggle");
    runtime.frame(0.0);
    runtime.click("bot-inbox-ack-work");
    pump(&mut runtime, |_| backend.started.load(Ordering::SeqCst));
    backend.revision.store(8, Ordering::SeqCst);
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.completions[0].revision == 8));
    release.send(()).unwrap();
    pump(&mut runtime, |state| state.pending_completions.is_empty());
    assert!(matches!(&runtime.state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.completions[0].revision == 8));
    assert!(has(&runtime, "bot-inbox-completion-work"));
    assert!(has(&runtime, "bot-inbox-ack-work"));
}

#[test]
fn inbox_wait_handshakes_then_refreshes_the_authoritative_inbox_on_changed() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct WatchBackend {
        fake: Fake,
        calls: Mutex<Vec<String>>,
        waits: AtomicUsize,
        inboxes: AtomicUsize,
    }
    impl Backend for WatchBackend {
        fn snapshot(&self) -> Result<Snapshot, String> { self.fake.snapshot() }
        fn poll_live(&self, live: bool) -> Result<LiveReply, String> { self.fake.poll_live(live) }
        fn send(&self, text: &str) -> Result<(), String> { self.fake.send(text) }
        fn set_issue_status(&self, p: &str, i: &str, s: &str) -> Result<(), String> { self.fake.set_issue_status(p, i, s) }
        fn answer_ask(&self, a: &str, t: Option<&str>, d: bool) -> Result<(), String> { self.fake.answer_ask(a, t, d) }
        fn tool_output(&self, id: &str) -> Result<ToolOutput, String> { self.fake.tool_output(id) }
        fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
            self.calls.lock().unwrap().push(format!("inbox:{bot}"));
            let mut inbox = self.fake.bot_inbox(bot)?;
            let n = self.inboxes.fetch_add(1, Ordering::SeqCst);
            inbox.asks[0].ask.question = format!("view {n}");
            Ok(inbox)
        }
        fn wait_bot_inbox(&self, bot: &str, since: Option<&str>, timeout_ms: u64) -> Result<BotInboxWait, BotInboxWaitError> {
            self.calls.lock().unwrap().push(format!("wait:{bot}:{}", since.unwrap_or("-")));
            assert_eq!(timeout_ms, 8_000);
            let n = self.waits.fetch_add(1, Ordering::SeqCst);
            match n {
                0 => Ok(BotInboxWait { bot: bot.into(), cursor: "cur-1".into(), reason: BotInboxWaitReason::Handshake, timeout_ms }),
                1 => Ok(BotInboxWait { bot: bot.into(), cursor: "cur-2".into(), reason: BotInboxWaitReason::Changed, timeout_ms }),
                _ => Err(BotInboxWaitError::Unsupported),
            }
        }
    }
    let backend = Arc::new(WatchBackend {
        fake: Fake { answers: Mutex::new(Vec::new()) },
        calls: Mutex::new(Vec::new()),
        waits: AtomicUsize::new(0),
        inboxes: AtomicUsize::new(0),
    });
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.asks[0].ask.question == "view 1"));
    let calls = backend.calls.lock().unwrap().clone();
    assert_eq!(&calls[..4], [
        "wait:quality-lead:-",
        "inbox:quality-lead",
        "wait:quality-lead:cur-1",
        "inbox:quality-lead",
    ]);
}

#[test]
fn inbox_wait_backs_off_and_recovers_after_a_refusal() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct RetryBackend {
        fake: Fake,
        calls: Mutex<Vec<Instant>>,
        labels: Mutex<Vec<String>>,
        inboxes: AtomicUsize,
    }
    impl Backend for RetryBackend {
        fn snapshot(&self) -> Result<Snapshot, String> { self.fake.snapshot() }
        fn poll_live(&self, live: bool) -> Result<LiveReply, String> { self.fake.poll_live(live) }
        fn send(&self, text: &str) -> Result<(), String> { self.fake.send(text) }
        fn set_issue_status(&self, p: &str, i: &str, s: &str) -> Result<(), String> { self.fake.set_issue_status(p, i, s) }
        fn answer_ask(&self, a: &str, t: Option<&str>, d: bool) -> Result<(), String> { self.fake.answer_ask(a, t, d) }
        fn tool_output(&self, id: &str) -> Result<ToolOutput, String> { self.fake.tool_output(id) }
        fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
            let n = self.inboxes.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                return Err("inbox wait capacity reached; retry shortly".into());
            }
            let mut inbox = self.fake.bot_inbox(bot)?;
            inbox.asks[0].ask.question = "recovered".into();
            Ok(inbox)
        }
        fn wait_bot_inbox(&self, bot: &str, since: Option<&str>, timeout_ms: u64) -> Result<BotInboxWait, BotInboxWaitError> {
            let n = self.labels.lock().unwrap().len();
            self.labels.lock().unwrap().push(format!("wait:{}", since.unwrap_or("-")));
            self.calls.lock().unwrap().push(Instant::now());
            match n {
                0 => Err(BotInboxWaitError::Refused { status: 503, message: "busy".into() }),
                1 => Ok(BotInboxWait { bot: bot.into(), cursor: "cur-retry".into(), reason: BotInboxWaitReason::Handshake, timeout_ms }),
                _ => Err(BotInboxWaitError::Unsupported),
            }
        }
    }
    let backend = Arc::new(RetryBackend {
        fake: Fake { answers: Mutex::new(Vec::new()) },
        calls: Mutex::new(Vec::new()),
        labels: Mutex::new(Vec::new()),
        inboxes: AtomicUsize::new(0),
    });
    let mut state = State::new(Link::new(backend.clone()));
    state.snapshot = demo::snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Err(error)))) if error.contains("capacity")));
    assert!(has(&runtime, "bot-inbox-error"));
    pump(&mut runtime, |state| matches!(&state.bot_inbox, Some((_, Some(Ok(inbox)))) if inbox.asks[0].ask.question == "recovered"));
    let times = backend.calls.lock().unwrap().clone();
    assert!(times.len() >= 2);
    assert!(times[1].duration_since(times[0]) >= Duration::from_millis(200), "wait retry must back off");
    assert_eq!(&backend.labels.lock().unwrap()[..2], ["wait:-", "wait:-"]);
    assert_eq!(backend.inboxes.load(Ordering::SeqCst), 2);
}
