//! The attention slice in the window: unread badges on the rail and every thread row, seen
//! marks sent on opening and reconciled with the daemon, decision times on decided ask cards
//! and proposing bot plus creation time on Home proposal rows.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::attention::{SeenReply, Unread};
use monkey::demo;
use monkey::state::{
    Backend, Link, LiveReply, Page, Snapshot, State, ToolOutput,
};
use monkey::theme;
use monkey::view::view;
use rune::{ElementInfo, Env, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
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

fn descendants(runtime: &Runtime<State>, key: &str) -> Vec<ElementInfo> {
    let parent = element(runtime, key);
    let prefix = format!("{}/", parent.path);
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.path.starts_with(&prefix))
        .collect()
}

fn truncated_label(runtime: &Runtime<State>, key: &str) -> ElementInfo {
    descendants(runtime, key)
        .into_iter()
        .find(|element| element.truncate)
        .unwrap_or_else(|| panic!("{key} has a truncated label"))
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(1.0 / 60.0);
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2]
        && b[0] < a[0] + a[2]
        && a[1] < b[1] + b[3]
        && b[1] < a[1] + a[3]
}

fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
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
    panic!("the window never reached the expected state");
}

/// The rail: one bot working with unread activity, one waiting with unread activity, one
/// working with nothing unread, and the root's Home control carrying its own working mark and
/// unread roll-up side by side.
#[test]
fn the_rail_rolls_unread_across_a_bots_threads_and_keeps_working_marks_distinct() {
    let runtime = scene((1440.0, 1000.0), demo::attention_rail_fixture_scene);

    // quality-lead has two threads in the snapshot; the fixture marks worst-thread unread 2
    // and the rail badge sums the bot's unread threads.
    let badge = element(&runtime, "bot-quality-lead-unread-count");
    assert_eq!(badge.text.as_deref(), Some("2"));
    assert_eq!(
        element(&runtime, "bot-quality-lead-unread").label.as_deref(),
        Some("2 unread messages")
    );
    let turn = element(&runtime, "bot-quality-lead-turn");
    assert_eq!(turn.label.as_deref(), Some("Working"));
    assert!(turn.path.contains("/rail/"), "the working mark stays in the rail");
    // The working glyph and the unread badge occupy separate parts of the row and never
    // overlap, so both are readable together.
    let glyph_el = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some("bot-quality-lead-turn"))
        .expect("working glyph");
    let badge_el = element(&runtime, "bot-quality-lead-unread");
    assert!(
        !overlaps(glyph_el.rect, badge_el.rect),
        "working {:?} and unread {:?} stay distinct",
        glyph_el.rect,
        badge_el.rect
    );

    // Jo is waiting with unread activity: the waiting disc and the badge are both drawn.
    assert_eq!(
        element(&runtime, "bot-jo-turn").label.as_deref(),
        Some("Waiting")
    );
    assert_eq!(
        element(&runtime, "bot-jo-unread-count").text.as_deref(),
        Some("1")
    );

    // PyLines is working with nothing unread: its working mark stays, with no badge and no
    // reserved slot, so a read row keeps the row's full width.
    assert_eq!(
        element(&runtime, "bot-py-lines-turn").label.as_deref(),
        Some("Working")
    );
    assert!(!drawn(&runtime, "bot-py-lines-unread"));
    assert!(
        !drawn(&runtime, "bot-py-lines-unread-slot"),
        "a read row does not reserve a badge slot"
    );

    // Root's thread shows on the Home control: working mark and unread count both readable.
    assert_eq!(
        element(&runtime, "home-link-turn").label.as_deref(),
        Some("Working")
    );
    assert_eq!(
        element(&runtime, "home-link-unread-count").text.as_deref(),
        Some("4")
    );
    assert_eq!(
        element(&runtime, "home-link").label.as_deref(),
        Some("Home, 4 unread")
    );
    assert!(
        !overlaps(
            element(&runtime, "home-link-turn").rect,
            element(&runtime, "home-link-unread").rect
        ),
        "the root's working mark and unread badge stay distinct"
    );
}

#[test]
fn an_unread_thread_with_no_count_draws_its_quiet_dot_and_a_large_count_stays_in_its_slot() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
    demo::attention_rail_fixture_scene(&mut state);
    state
        .snapshot
        .unread
        .insert("worst-thread".into(), Unread::new(true, 0));
    state
        .snapshot
        .unread
        .insert("empty-thread".into(), Unread::new(true, 128));
    let mut runtime = Runtime::new(state, view, (1440.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let dot = element(&runtime, "bot-quality-lead-unread");
    assert_eq!(dot.label.as_deref(), Some("Unread"));
    assert!(!drawn(&runtime, "bot-quality-lead-unread-count"));
    let slot = element(&runtime, "bot-quality-lead-unread-slot");
    assert!(dot.rect[2] <= 8.0 && dot.rect[3] <= 8.0, "a dot, not a pill: {:?}", dot.rect);
    assert!(dot.rect[0] >= slot.rect[0] - 0.5 && dot.rect[0] + dot.rect[2] <= slot.rect[0] + slot.rect[2] + 0.5);

    let large = element(&runtime, "bot-jo-unread");
    assert_eq!(
        element(&runtime, "bot-jo-unread-count").text.as_deref(),
        Some("99+")
    );
    assert!(
        large.rect[0] >= slot.rect[0] - 30.0,
        "the capped count keeps its pill inside the row"
    );
    let jo_slot = element(&runtime, "bot-jo-unread-slot");
    assert!(
        large.rect[2] <= jo_slot.rect[2] + 0.5,
        "99+ fits the reserved slot: {:?} vs {:?}",
        large.rect,
        jo_slot.rect
    );
    assert!((large.rect[3] - 18.0).abs() < 0.5, "the pill stays one line tall");
}

#[test]
fn unread_rows_keep_their_badge_slot_stable_while_read_rows_take_the_full_width() {
    let mut runtime = scene((1440.0, 1000.0), demo::attention_rail_fixture_scene);
    let row_before = element(&runtime, "bot-quality-lead").rect;
    let name_unread = element(&runtime, "bot-quality-lead-name").rect;
    let turn_before = element(&runtime, "bot-quality-lead-turn").rect;
    let slot_before = element(&runtime, "bot-quality-lead-unread-slot").rect;
    assert!(!drawn(&runtime, "bot-py-lines-unread-slot"));

    // A count change on an unread row never moves or wraps its name or working mark.
    runtime.update(|state, tx| {
        state.snapshot.unread.insert("worst-thread".into(), Unread::new(true, 12));
        tx.instant();
    });
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "bot-quality-lead").rect, row_before);
    assert_eq!(element(&runtime, "bot-quality-lead-name").rect, name_unread);
    assert_eq!(element(&runtime, "bot-quality-lead-turn").rect, turn_before);
    assert_eq!(element(&runtime, "bot-quality-lead-unread-slot").rect, slot_before);
    assert_eq!(
        element(&runtime, "bot-quality-lead-unread-count").text.as_deref(),
        Some("12")
    );
    let badge = element(&runtime, "bot-quality-lead-unread");
    let slot = element(&runtime, "bot-quality-lead-unread-slot");
    assert!(
        badge.rect[0] >= slot.rect[0] - 0.5
            && badge.rect[0] + badge.rect[2] <= slot.rect[0] + slot.rect[2] + 0.5
            && badge.rect[1] >= slot.rect[1] - 0.5
            && badge.rect[1] + badge.rect[3] <= slot.rect[1] + slot.rect[3] + 0.5,
        "the badge stays inside its slot: {:?} in {:?}",
        badge.rect,
        slot.rect
    );

    // Clearing unread collapses the slot: the row keeps its height and the name takes the
    // full width again.
    runtime.update(|state, tx| {
        state.snapshot.unread.remove("worst-thread");
        tx.instant();
    });
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "bot-quality-lead-unread"), "the badge clears when read");
    assert!(
        !drawn(&runtime, "bot-quality-lead-unread-slot"),
        "the collapsed read row has no slot"
    );
    assert_eq!(element(&runtime, "bot-quality-lead").rect, row_before);
    assert_eq!(element(&runtime, "bot-quality-lead-turn").rect, turn_before);
    let name_read = element(&runtime, "bot-quality-lead-name").rect;
    assert!(
        name_read[2] > name_unread[2] + 20.0,
        "a read row's name gets the slot's width back: {:?} vs {:?}",
        name_read,
        name_unread
    );

    // Becoming unread again restores the same slot and the same truncated name width, with
    // no row height change.
    runtime.update(|state, tx| {
        state.snapshot.unread.insert("worst-thread".into(), Unread::new(true, 2));
        tx.instant();
    });
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "bot-quality-lead").rect, row_before);
    assert_eq!(element(&runtime, "bot-quality-lead-name").rect, name_unread);
    assert_eq!(element(&runtime, "bot-quality-lead-unread-slot").rect, slot_before);
    // The rail keeps its settled geometry.
    assert_eq!(element(&runtime, "rail").rect[2], theme::RAIL_W);
}

#[test]
fn thread_rows_show_unread_and_collapse_the_slot_when_read() {
    let mut runtime = scene((1440.0, 900.0), demo::attention_threads_fixture_scene);
    assert_eq!(
        element(&runtime, "conversation-tab-worst-thread-unread-count")
            .text
            .as_deref(),
        Some("2")
    );
    assert_eq!(
        element(&runtime, "conversation-tab-empty-thread-unread-count")
            .text
            .as_deref(),
        Some("1")
    );
    assert!(!drawn(&runtime, "conversation-tab-live-thread-unread"));
    assert!(
        !drawn(&runtime, "conversation-tab-live-thread-unread-slot"),
        "a read tab does not reserve a badge slot"
    );
    assert!(
        element(&runtime, "conversation-tab-worst-thread")
            .label
            .as_deref()
            .is_some_and(|label| label.contains("2 unread")),
        "the tab's accessible name carries the count"
    );
    assert_eq!(
        element(&runtime, "work-thread-worst-thread-unread-count")
            .text
            .as_deref(),
        Some("2")
    );
    assert_eq!(
        element(&runtime, "work-thread-empty-thread-unread-count")
            .text
            .as_deref(),
        Some("1")
    );
    assert!(!drawn(&runtime, "work-thread-py-thread-unread"));
    assert!(
        !drawn(&runtime, "work-thread-py-thread-unread-slot"),
        "a read session row does not reserve a badge slot"
    );
    assert!(
        element(&runtime, "work-thread-empty-thread")
            .label
            .as_deref()
            .is_some_and(|label| label.contains("1 unread"))
    );

    let tab_before = element(&runtime, "conversation-tab-worst-thread").rect;
    let tab_label_unread = truncated_label(&runtime, "conversation-tab-worst-thread").rect;
    let row_before = element(&runtime, "work-thread-worst-thread").rect;
    let row_name_unread = truncated_label(&runtime, "work-thread-worst-thread").rect;
    let unread_tab_group = element(&runtime, "conversation-tab-worst-thread").rect;

    // Changing the count on an unread row keeps its badge slot and label width stable.
    runtime.update(|state, tx| {
        state.snapshot.unread.insert("worst-thread".into(), Unread::new(true, 12));
        tx.instant();
    });
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "conversation-tab-worst-thread").rect, unread_tab_group);
    assert_eq!(truncated_label(&runtime, "conversation-tab-worst-thread").rect, tab_label_unread);
    assert_eq!(element(&runtime, "work-thread-worst-thread").rect, row_before);
    assert_eq!(truncated_label(&runtime, "work-thread-worst-thread").rect, row_name_unread);

    // Clearing unread collapses both slots: the row stays put and the labels take the full
    // width back.
    runtime.update(|state, tx| {
        state.snapshot.unread.clear();
        tx.instant();
    });
    runtime.frame(0.0);
    assert!(!drawn(&runtime, "conversation-tab-worst-thread-unread"));
    assert!(!drawn(&runtime, "conversation-tab-worst-thread-unread-slot"));
    assert!(!drawn(&runtime, "work-thread-worst-thread-unread"));
    assert!(!drawn(&runtime, "work-thread-worst-thread-unread-slot"));
    assert_eq!(element(&runtime, "conversation-tab-worst-thread").rect, tab_before);
    assert_eq!(element(&runtime, "work-thread-worst-thread").rect, row_before);
    let tab_label_read = truncated_label(&runtime, "conversation-tab-worst-thread").rect;
    assert!(
        tab_label_read[2] > tab_label_unread[2] + 8.0,
        "a read tab's label gets the slot's width back: {:?} vs {:?}",
        tab_label_read,
        tab_label_unread
    );
    let row_name_read = truncated_label(&runtime, "work-thread-worst-thread").rect;
    assert!(
        row_name_read[2] > row_name_unread[2] + 20.0,
        "a read session row's label gets the slot's width back: {:?} vs {:?}",
        row_name_read,
        row_name_unread
    );

    runtime.update(|state, tx| {
        state
            .snapshot
            .unread
            .insert("worst-thread".into(), Unread::new(true, 12));
        state
            .snapshot
            .unread
            .insert("empty-thread".into(), Unread::new(true, 1));
        tx.instant();
    });
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "conversation-tab-worst-thread").rect, unread_tab_group);
    assert_eq!(truncated_label(&runtime, "conversation-tab-worst-thread").rect, tab_label_unread);
    assert_eq!(element(&runtime, "work-thread-worst-thread").rect, row_before);
    assert_eq!(truncated_label(&runtime, "work-thread-worst-thread").rect, row_name_unread);
}

#[test]
fn decided_ask_cards_show_their_decision_time_with_a_full_label_and_open_cards_stay_unchanged() {
    let mut runtime = scene((1440.0, 1200.0), |state| {
        demo::attention_ask_fixture_scene(state);
        let ask = state.snapshot.asks.iter().find(|ask| ask.id == "mission-check").unwrap().clone();
        seed_root_inbox(state, ask);
        state.home_history_open = true;
    });
    runtime.frame(0.0);

    let answered = element(&runtime, "ask-mission-decided-resolution");
    assert_eq!(answered.text.as_deref(), Some("“Leave it” · 14:14"));
    assert_eq!(answered.text_color, Some(theme::muted()));
    assert!(
        answered
            .label
            .as_deref()
            .is_some_and(|label| label.contains("18 Dec 2026, 14:14 UTC")),
        "the accessible label carries the full decision moment: {:?}",
        answered.label
    );
    assert_eq!(
        answered.help.as_deref(),
        Some("Decided 18 Dec 2026, 14:14 UTC"),
        "the tooltip carries the full decision moment"
    );
    assert_eq!(
        element(&runtime, "ask-mission-decided-time").text.as_deref(),
        Some("14:12"),
        "the header still says when the ask was put"
    );

    let declined = element(&runtime, "ask-mission-declined-resolution");
    assert_eq!(declined.text.as_deref(), Some("Declined · 14:18"));
    assert_eq!(declined.text_color, Some(theme::muted()));
    assert_ne!(declined.text_color, Some(theme::danger()));
    assert_eq!(
        declined.help.as_deref(),
        Some("Decided 18 Dec 2026, 14:18 UTC")
    );

    // An open ask card is untouched: no stated decision line, its opening clock as before.
    assert!(!drawn(&runtime, "ask-mission-check-resolution"));
    let open_time = element(&runtime, "ask-mission-check-time");
    assert_eq!(open_time.text.as_deref(), Some("14:28"));
    assert_eq!(open_time.help, None);
    assert_eq!(open_time.label, None);
}

#[test]
fn a_home_proposal_row_shows_the_proposing_bot_and_creation_time() {
    let runtime = scene((1440.0, 1000.0), |state| {
        demo::attention_proposal_fixture_scene(state);
        seed_detached_proposal(state);
    });
    assert_eq!(
        element(&runtime, "proposal-prop-home-row-bot").text.as_deref(),
        Some("Jo"),
        "the bot whose conversation raised the proposal"
    );
    assert!(drawn(&runtime, "proposal-prop-home-row-sigil"));
    let time = element(&runtime, "proposal-prop-home-row-time");
    assert_eq!(time.text.as_deref(), Some("14:26"));
    assert_eq!(
        time.help.as_deref(),
        Some("18 Dec 2026, 14:26 UTC"),
        "the creation time keeps its full tooltip"
    );
    assert_eq!(
        time.label.as_deref(),
        Some("18 Dec 2026, 14:26 UTC"),
        "and its full accessible label"
    );
}

/// A proposal row from an older payload with no `bot` and no `created_at` keeps its previous
/// fallback instead of inventing a bot or a time.
#[test]
fn a_home_proposal_row_without_wire_metadata_does_not_invent_any() {
    let runtime = scene((1440.0, 1000.0), |state| {
        demo::attention_proposal_fixture_scene(state);
        let proposal = &mut state.snapshot.home.proposals[0];
        proposal.bot = None;
        proposal.created_at.clear();
        seed_detached_proposal(state);
    });
    assert_eq!(
        element(&runtime, "proposal-prop-home-row-bot").text.as_deref(),
        Some("Monkey"),
        "the root fallback remains when the row names no bot"
    );
    assert!(!drawn(&runtime, "proposal-prop-home-row-time"));
}

fn seed_detached_proposal(state: &mut State) {
    let mut ask = state.snapshot.asks.first().cloned().unwrap_or_else(|| {
        let mut fixture = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
        fixture.snapshot = demo::snapshot();
        demo::home_mission_fixture_scene(&mut fixture);
        fixture.snapshot.asks[0].clone()
    });
    ask.id = "ask-detached".into();
    ask.captain = "monkey".into();
    ask.proposal = None;
    seed_root_inbox(state, ask);
}

fn seed_root_inbox(state: &mut State, ask: monkey::state::AskView) {
    let id = ask.id.clone();
    state.bot_inbox = Some(("monkey".into(), Some(Ok(monkey::state::BotInboxView {
        bot: "monkey".into(),
        kind: "root".into(),
        asks: vec![monkey::state::BotInboxRow {
            bot: "monkey".into(), thread: ask.thread.clone(), project: None,
            audience: "person".into(), actionable: true, ask,
        }],
        completions: Vec::new(),
    }))));
    state.home_decision_initialized = true;
    state.home_decision = Some(("monkey".into(), id));
}

struct SeenFake {
    snapshot: Mutex<Snapshot>,
    calls: Mutex<Vec<(String, String, Option<String>)>>,
    reply: Mutex<Result<SeenReply, String>>,
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl SeenFake {
    fn new(snapshot: Snapshot) -> Arc<SeenFake> {
        Arc::new(SeenFake {
            snapshot: Mutex::new(snapshot),
            calls: Mutex::new(Vec::new()),
            reply: Mutex::new(Ok(SeenReply {
                seen: 1,
                unread: false,
                unread_count: 0,
            })),
            gate: Mutex::new(None),
        })
    }

    fn calls(&self) -> Vec<(String, String, Option<String>)> {
        self.calls.lock().unwrap().clone()
    }

    fn set_unread(&self, thread: &str, unread: Unread) {
        self.snapshot
            .lock()
            .unwrap()
            .unread
            .insert(thread.to_string(), unread);
    }
}

impl Backend for SeenFake {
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

    fn mark_thread_seen(
        &self,
        bot: &str,
        thread: &str,
        entry: Option<&str>,
    ) -> Result<SeenReply, String> {
        self.calls
            .lock()
            .unwrap()
            .push((bot.to_string(), thread.to_string(), entry.map(str::to_string)));
        if let Some(gate) = self.gate.lock().unwrap().take() {
            let _ = gate.recv();
        }
        let reply = self.reply.lock().unwrap().clone();
        if let Ok(marked) = reply {
            self.set_unread(thread, marked.unread());
        }
        reply
    }
}

fn unread_snapshot() -> Snapshot {
    let mut snapshot = demo::snapshot();
    snapshot
        .unread
        .insert("worst-thread".into(), Unread::new(true, 1));
    snapshot
}

fn wired_scene(fake: &Arc<SeenFake>) -> Runtime<State> {
    let snapshot = fake.snapshot.lock().unwrap().clone();
    let mut state = State::new(Link::new(fake.clone() as Arc<dyn Backend>));
    state.snapshot = snapshot;
    state.rail_open = true;
    state.fixture = false;
    state.scripted = false;
    let mut runtime = Runtime::new(state, view, (1440.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

#[test]
fn opening_an_unread_thread_clears_optimistically_then_reconciles_with_the_daemon() {
    let snapshot = unread_snapshot();
    let last_entry = snapshot
        .captains
        .iter()
        .flat_map(|captain| captain.threads.iter())
        .find(|thread| thread.id == "worst-thread")
        .and_then(|thread| thread.entries.last())
        .map(|entry| entry.id.clone())
        .expect("the worst thread has entries");
    let fake = SeenFake::new(snapshot);
    let (release, blocked) = std::sync::mpsc::channel();
    *fake.gate.lock().unwrap() = Some(blocked);
    let mut runtime = wired_scene(&fake);
    assert_eq!(
        element(&runtime, "bot-quality-lead-unread-count").text.as_deref(),
        Some("1")
    );

    click(&mut runtime, "bot-quality-lead");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "worst-thread");
    assert!(
        !drawn(&runtime, "bot-quality-lead-unread"),
        "the badge clears optimistically while the mark is in flight"
    );
    pump(&mut runtime, |_| !fake.calls().is_empty());
    assert_eq!(
        fake.calls(),
        vec![(
            "quality-lead".to_string(),
            "worst-thread".to_string(),
            Some(last_entry.clone())
        )],
        "the seen call names the thread's bot and the last displayed entry"
    );

    release.send(()).unwrap();
    pump(&mut runtime, |state| {
        !state.thread_unread("worst-thread").is_unread()
            && state.daemon_unread("worst-thread") == Unread::default()
    });
    assert!(!drawn(&runtime, "bot-quality-lead-unread"));
    assert_eq!(fake.calls().len(), 1, "the daemon's read clears the badge, once");

    // Nothing reposts on frames, on unrelated updates or on reopening a read thread.
    for _ in 0..30 {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
    }
    runtime.update(|state, tx| {
        state.open_thread("worst-thread");
        state.open_thread("empty-thread");
        tx.instant();
    });
    runtime.update(|state, tx| {
        state.apply();
        tx.instant();
    });
    runtime.frame(1.0 / 60.0);
    assert_eq!(fake.calls().len(), 1, "only the open of an unread thread posts");
}

#[test]
fn a_refused_seen_mark_puts_the_badge_back_to_the_daemon_truth() {
    let fake = SeenFake::new(unread_snapshot());
    *fake.reply.lock().unwrap() = Err("POST /bots/quality-lead/threads/worst-thread/seen refused".into());
    let mut runtime = wired_scene(&fake);
    click(&mut runtime, "bot-quality-lead");
    pump(&mut runtime, |state| {
        !fake.calls().is_empty() && state.thread_unread("worst-thread").is_unread()
    });
    assert!(
        drawn(&runtime, "bot-quality-lead-unread"),
        "the daemon still says unread, so the badge returns"
    );
    assert_eq!(fake.calls().len(), 1);
    for _ in 0..30 {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
    }
    assert_eq!(fake.calls().len(), 1, "a refusal is not retried every frame");
    // A fresh open by the person does try again for the same unread revision.
    runtime.update(|state, tx| {
        state.open_thread("worst-thread");
        tx.instant();
    });
    pump(&mut runtime, |state| {
        fake.calls().len() == 2 && state.thread_unread("worst-thread").is_unread()
    });
    assert_eq!(fake.calls()[1].1, "worst-thread");
}

#[test]
fn new_activity_after_seen_goes_unread_again_and_a_later_open_marks_the_new_revision() {
    let fake = SeenFake::new(unread_snapshot());
    let mut runtime = wired_scene(&fake);
    click(&mut runtime, "bot-quality-lead");
    pump(&mut runtime, |state| {
        !fake.calls().is_empty() && state.daemon_unread("worst-thread") == Unread::default()
    });
    assert_eq!(fake.calls().len(), 1);

    runtime.update(|state, tx| {
        state.go_home();
        tx.instant();
    });
    {
        let mut snapshot = fake.snapshot.lock().unwrap();
        snapshot
            .unread
            .insert("worst-thread".into(), Unread::new(true, 1));
        if let Some(thread) = snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "worst-thread")
        {
            let mut entry = thread.entries[0].clone();
            entry.id = "new-activity".into();
            thread.entries.push(entry);
        }
        if let Some(brief) = snapshot.home.threads.iter_mut().find(|brief| brief.id == "worst-thread") {
            brief.last_at = "15:02".into();
        }
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.thread_unread("worst-thread").is_unread());
    click(&mut runtime, "titlebar-bots");
    runtime.frame(1.0 / 60.0);
    assert_eq!(
        element(&runtime, "bot-quality-lead-unread-count").text.as_deref(),
        Some("1"),
        "new activity shows unread again"
    );
    assert_eq!(fake.calls().len(), 1, "a reading elsewhere does not mark it seen");

    click(&mut runtime, "bot-quality-lead");
    pump(&mut runtime, |_| fake.calls().len() == 2);
    assert_eq!(
        fake.calls()[1],
        (
            "quality-lead".to_string(),
            "worst-thread".to_string(),
            Some("new-activity".to_string())
        ),
        "reopening marks the new revision through the last displayed entry"
    );
    pump(&mut runtime, |state| {
        !state.thread_unread("worst-thread").is_unread()
            && state.daemon_unread("worst-thread") == Unread::default()
    });
}

#[test]
fn new_entries_rendering_in_the_open_thread_are_marked_seen_live() {
    let fake = SeenFake::new(unread_snapshot());
    let mut runtime = wired_scene(&fake);
    click(&mut runtime, "bot-quality-lead");
    pump(&mut runtime, |state| {
        !fake.calls().is_empty() && state.daemon_unread("worst-thread") == Unread::default()
    });
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(fake.calls().len(), 1);

    {
        let mut snapshot = fake.snapshot.lock().unwrap();
        snapshot
            .unread
            .insert("worst-thread".into(), Unread::new(true, 1));
        if let Some(thread) = snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "worst-thread")
        {
            let mut entry = thread.entries[0].clone();
            entry.id = "live-entry".into();
            thread.entries.push(entry);
        }
        if let Some(brief) = snapshot.home.threads.iter_mut().find(|brief| brief.id == "worst-thread") {
            brief.last_at = "15:03".into();
        }
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |_| fake.calls().len() == 2);
    assert_eq!(
        fake.calls()[1].2.as_deref(),
        Some("live-entry"),
        "the open conversation marks the new entry as it renders"
    );
    pump(&mut runtime, |state| {
        !state.thread_unread("worst-thread").is_unread()
            && state.daemon_unread("worst-thread") == Unread::default()
    });
    for _ in 0..20 {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
    }
    assert_eq!(fake.calls().len(), 2, "the same revision never posts twice");
}
