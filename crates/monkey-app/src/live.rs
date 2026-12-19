//! The turn in flight, as the window reads it.
//!
//! An ephemeral projection of what the engine is doing right now: the answer as
//! it streams, the tools still running, and the engine's own state. It lives in
//! memory beside the store and is never written down. When a turn settles its
//! entry is dropped, and the store is the only truth again.
//!
//! The projection has no rule of its own: [`LiveTurn::observe`] folds the events
//! the turn already reads, and the use case asks the store for everything
//! durable (which threads exist, which asks are open).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};

use monkey_domain::{Id, Timestamp, ToolStatus};

use crate::ports::{EngineEvent, EngineState};
use crate::tail::Tail;

/// The id the store gives the entry a streamed message becomes.
///
/// omp names every message it sends (`msg-4`) and keeps that name from the first
/// delta through the finished message, so the live block and the stored entry can
/// be one row. The name is unique only within one engine process — RPC mode
/// counts per session — so the id also carries the turn's start: a thread that
/// wakes twice never writes the same entry id twice.
pub fn message_id(engine_id: &str, turn: Timestamp) -> Option<Id> {
    let mut base = String::new();
    for character in engine_id.chars() {
        if base.len() >= 40 {
            break;
        }
        if character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '-'
            || character == '_'
        {
            base.push(character);
        } else if character.is_ascii_uppercase() {
            base.push(character.to_ascii_lowercase());
        } else {
            base.push('-');
        }
    }
    let base = base.trim_matches('-');
    if base.is_empty() {
        return None;
    }
    Id::parse(format!("{base}-{}", base36(turn.millis()))).ok()
}

/// Base 36, the shortest path-safe form of a millisecond count.
fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = [0u8; 13];
    let mut at = out.len();
    loop {
        at -= 1;
        out[at] = DIGITS[(value % 36) as usize];
        value /= 36;
        if value == 0 {
            break;
        }
    }
    String::from_utf8(out[at..].to_vec()).expect("base 36 is ascii")
}

/// A tool the engine ran, from its start to the end of the turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTool {
    pub call: String,
    pub name: String,
    /// What the engine said the call is about, not what it returned.
    pub summary: String,
    pub started_at: Timestamp,
    /// The end of what it printed: bounded, whole lines.
    pub tail: Tail,
    /// Whether the call has finished. A finished call keeps its row until the
    /// turn settles, so its output can be read while the rest of the turn runs.
    pub done: bool,
    /// How long the call took, when the engine reported one.
    pub duration_ms: Option<u64>,
    /// The call's process exit code, when the engine reported one.
    pub exit_code: Option<i32>,
    /// Whether the call succeeded, once it finished.
    pub status: Option<ToolStatus>,
}

/// One thinking block the engine streamed: its text, when its first delta
/// arrived, and how long the engine says it took when it reported one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveThinking {
    pub id: String,
    pub text: String,
    pub started_at: Option<Timestamp>,
    pub duration_ms: Option<u64>,
}

/// One turn in flight: the message being streamed, the tools still running, and
/// what the engine last said about the session.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveTurn {
    bot: Id,
    thread: Id,
    work: Option<Id>,
    sequence: u64,
    started_at: Timestamp,
    message_id: Option<Id>,
    text: String,
    thinking: String,
    thinking_blocks: Vec<LiveThinking>,
    steps: usize,
    last_tool: Option<String>,
    last_activity: Option<Timestamp>,
    reported_steps: usize,
    reported_tool: Option<String>,
    tools: Vec<LiveTool>,
    /// Every call's output in full, for the one route that asks for it. A poll
    /// never reads this: it carries the tail.
    outputs: BTreeMap<String, String>,
    streaming: bool,
    pending_async: bool,
    context_percent: Option<f64>,
    queued: usize,
}

impl LiveTurn {
    fn new(bot: Id, thread: Id, work: Option<Id>, at: Timestamp) -> LiveTurn {
        LiveTurn {
            bot,
            thread,
            work,
            sequence: 0,
            started_at: at,
            message_id: None,
            text: String::new(),
            thinking: String::new(),
            thinking_blocks: Vec::new(),
            steps: 0,
            last_tool: None,
            last_activity: None,
            reported_steps: 0,
            reported_tool: None,
            tools: Vec::new(),
            outputs: BTreeMap::new(),
            streaming: false,
            pending_async: false,
            context_percent: None,
            queued: 0,
        }
    }

    pub fn bot(&self) -> &Id {
        &self.bot
    }

    pub fn thread(&self) -> &Id {
        &self.thread
    }

    pub fn started_at(&self) -> Timestamp {
        self.started_at
    }

    /// The message being streamed, as the entry it is becoming will be named.
    pub fn message_id(&self) -> Option<&Id> {
        self.message_id.as_ref()
    }

    /// The assistant text of the message being streamed. A finished message is
    /// cleared: it is in the store by then, and the window draws it from there.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn thinking(&self) -> &str {
        &self.thinking
    }

    pub fn thinking_blocks(&self) -> &[LiveThinking] {
        &self.thinking_blocks
    }

    pub fn tools(&self) -> &[LiveTool] {
        &self.tools
    }

    pub fn streaming(&self) -> bool {
        self.streaming
    }

    pub fn pending_async(&self) -> bool {
        self.pending_async
    }

    pub fn context_percent(&self) -> Option<f64> {
        self.context_percent
    }

    pub fn queued(&self) -> usize {
        self.queued
    }

    /// Folds one event of the turn it belongs to.
    pub fn observe(&mut self, event: &EngineEvent, at: Timestamp) {
        match event {
            EngineEvent::Started => self.streaming = true,
            EngineEvent::TextDelta { id, text } => {
                self.streaming = true;
                self.name_message(id);
                self.text.push_str(text);
            }
            EngineEvent::ThinkingDelta { id, text } => {
                self.streaming = true;
                self.name_message(id);
                let continuing = self
                    .thinking_blocks
                    .last_mut()
                    .filter(|block| block.id == *id && block.duration_ms.is_none());
                match continuing {
                    Some(block) => {
                        block.text.push_str(text);
                        crate::tail::bound_stream(&mut block.text);
                    }
                    None => self.thinking_blocks.push(LiveThinking {
                        id: id.clone(),
                        text: text.clone(),
                        started_at: Some(at),
                        duration_ms: None,
                    }),
                }
                self.sync_thinking();
            }
            EngineEvent::Thinking {
                id,
                text,
                duration_ms,
            } => {
                self.streaming = true;
                let continuing = self
                    .thinking_blocks
                    .last_mut()
                    .filter(|block| block.id == *id && block.duration_ms.is_none());
                match continuing {
                    Some(block) => {
                        if !text.is_empty() {
                            block.text = text.clone();
                            crate::tail::bound_stream(&mut block.text);
                        }
                        if duration_ms.is_some() {
                            block.duration_ms = *duration_ms;
                        }
                    }
                    None => self.thinking_blocks.push(LiveThinking {
                        id: id.clone(),
                        text: text.clone(),
                        started_at: None,
                        duration_ms: *duration_ms,
                    }),
                }
                self.sync_thinking();
            }
            EngineEvent::Text { id, .. } => {
                // The message is finished and stored; the next delta starts a new one.
                self.name_message(id);
                self.text.clear();
                self.thinking.clear();
                self.thinking_blocks.clear();
                self.streaming = false;
            }
            EngineEvent::ToolStarted {
                call,
                name,
                summary,
            } => {
                self.steps += 1;
                self.last_tool = Some(name.clone());
                self.tools.push(LiveTool {
                    call: call.clone(),
                    name: name.clone(),
                    summary: summary.clone(),
                    started_at: at,
                    tail: Tail::default(),
                    done: false,
                    duration_ms: None,
                    exit_code: None,
                    status: None,
                });
            }
            EngineEvent::ToolUpdate { call, output } => {
                if let Some(tool) = self.tools.iter_mut().find(|tool| tool.call == *call) {
                    tool.tail = Tail::of(output);
                }
                self.outputs.insert(call.clone(), output.clone());
            }
            EngineEvent::Tool {
                call,
                output,
                is_error,
                duration_ms,
                exit_code,
                ..
            } => {
                // A finished call keeps its row until the turn settles: the
                // count freezes, and its output stays readable.
                if let Some(tool) = self.tools.iter_mut().find(|tool| tool.call == *call) {
                    tool.tail = Tail::of(output);
                    tool.done = true;
                    tool.duration_ms = *duration_ms;
                    tool.exit_code = *exit_code;
                    tool.status = Some(if *is_error {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Ok
                    });
                }
                self.outputs.insert(call.clone(), output.clone());
            }
            EngineEvent::Ask(_) => {
                // The engine is blocked on the person, not answering.
                self.streaming = false;
            }
            EngineEvent::Settled | EngineEvent::Failed { .. } | EngineEvent::Interrupted { .. } => {
                self.streaming = false;
                self.text.clear();
                self.thinking.clear();
                self.thinking_blocks.clear();
            }
            EngineEvent::Subagents(_) => {}
        }
    }

    fn sync_thinking(&mut self) {
        self.thinking = self
            .thinking_blocks
            .iter()
            .map(|block| block.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        crate::tail::bound_stream(&mut self.thinking);
    }

    /// Names the message a piece belongs to, when the engine named it.
    fn name_message(&mut self, engine_id: &str) {
        if let Some(id) = message_id(engine_id, self.started_at) {
            self.message_id = Some(id);
        }
    }

    /// Takes what the engine says about the session. The mode's own flags are not
    /// copied: whether text is arriving is something the turn's events know.
    pub fn refresh(&mut self, state: EngineState) {
        self.pending_async = state.pending_async;
        self.queued = state.queued;
        if state.context_percent.is_some() {
            self.context_percent = state.context_percent;
        }
    }
}

/// What a thread's live view says. Never absent: a thread with no turn in flight
/// reads as settled and empty, so a poller always binds the same fields.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveView {
    pub work: Option<Id>,
    /// The entry the streaming message will be stored as, so the window keys one
    /// row across the settle.
    pub message_id: Option<Id>,
    pub streaming: bool,
    pub settled: bool,
    pub pending_async: bool,
    pub context_percent: Option<f64>,
    pub queued: usize,
    pub text: String,
    pub thinking: String,
    pub thinking_blocks: Vec<LiveThinking>,
    pub steps: usize,
    pub last_tool: Option<String>,
    pub last_activity: Option<Timestamp>,
    pub tools: Vec<LiveTool>,
    pub started_at: Option<Timestamp>,
}

impl LiveView {
    /// Nothing in flight: the store is the only truth.
    pub fn empty() -> LiveView {
        LiveView {
            work: None,
            message_id: None,
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
            text: String::new(),
            thinking: String::new(),
            thinking_blocks: Vec::new(),
            steps: 0,
            last_tool: None,
            last_activity: None,
            tools: Vec::new(),
            started_at: None,
        }
    }

    pub fn of(turn: &LiveTurn) -> LiveView {
        LiveView {
            work: turn.work.clone(),
            message_id: turn.message_id.clone(),
            streaming: turn.streaming,
            settled: false,
            pending_async: turn.pending_async,
            context_percent: turn.context_percent,
            queued: turn.queued,
            text: turn.text.clone(),
            thinking: turn.thinking.clone(),
            thinking_blocks: turn.thinking_blocks.clone(),
            steps: if turn.work.is_some() { turn.reported_steps } else { turn.steps },
            last_tool: if turn.work.is_some() { turn.reported_tool.clone() } else { turn.last_tool.clone() },
            last_activity: turn.last_activity,
            tools: turn.tools.clone(),
            started_at: Some(turn.started_at),
        }
    }

    /// Whether the view has anything to draw beyond "nothing is running".
    pub fn is_live(&self) -> bool {
        !self.settled
    }
}

/// What a thread is doing, as the rail draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// A turn is in flight.
    Working,
    /// The captain is blocked on the person.
    Waiting,
    /// Nothing is running, nothing is asked.
    Idle,
}

impl Activity {
    pub fn as_str(self) -> &'static str {
        match self {
            Activity::Working => "working",
            Activity::Waiting => "waiting",
            Activity::Idle => "idle",
        }
    }

    /// The more urgent of two: an ask the person must answer outranks work that is
    /// running on its own, and both outrank idle.
    pub fn worst(self, other: Activity) -> Activity {
        fn rank(activity: Activity) -> u8 {
            match activity {
                Activity::Waiting => 2,
                Activity::Working => 1,
                Activity::Idle => 0,
            }
        }
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// What a thread is doing right now, from what is in flight and what is asked.
pub fn activity(view: &LiveView, open_asks: usize) -> Activity {
    if open_asks > 0 {
        Activity::Waiting
    } else if view.is_live() {
        Activity::Working
    } else {
        Activity::Idle
    }
}

/// The turns in flight, keyed by the bot and thread they belong to.
///
/// Cloning is cheap and shares the same map: the daemon holds one, every turn
/// writes its own thread's entry, and every poll reads them.
type TurnMap = BTreeMap<(Id, Id, Option<Id>), LiveTurn>;

#[derive(Debug, Clone, Default)]
pub struct Live {
    turns: Arc<Mutex<TurnMap>>,
    sequence: Arc<AtomicU64>,
}

impl Live {
    pub fn new() -> Live {
        Live::default()
    }

    /// Starts a turn and returns the stamp that names it. A previous entry for the
    /// same thread is replaced: one turn per thread is what the session allows.
    pub fn begin(&self, bot: &Id, thread: &Id, at: Timestamp) -> Timestamp {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        let mut turn = LiveTurn::new(bot.clone(), thread.clone(), None, at);
        turn.sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        turns.insert((bot.clone(), thread.clone(), None), turn);
        at
    }

    pub fn begin_work(&self, bot: &Id, thread: &Id, work: &Id, at: Timestamp) {
        let mut turn = LiveTurn::new(bot.clone(), thread.clone(), Some(work.clone()), at);
        turn.sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        self.turns.lock().expect("live lock poisoned").insert((bot.clone(), thread.clone(), Some(work.clone())), turn);
    }

    pub fn observe_work(&self, bot: &Id, thread: &Id, work: &Id, event: &EngineEvent, at: Timestamp) {
        if let Some(turn) = self.turns.lock().expect("live lock poisoned").get_mut(&(bot.clone(), thread.clone(), Some(work.clone()))) {
            turn.observe(event, at);
            if turn.last_activity.is_none_or(|last| at.millis().saturating_sub(last.millis()) >= 1000)
                || (turn.reported_tool.is_none() && turn.last_tool.is_some())
            {
                turn.last_activity = Some(at);
                turn.reported_steps = turn.steps;
                turn.reported_tool = turn.last_tool.clone();
            }
            crate::tail::bound_stream(&mut turn.text);
            if turn.tools.len() > 32 {
                turn.tools.drain(..turn.tools.len() - 32);
            }
        }
    }

    pub fn end_work(&self, bot: &Id, thread: &Id, work: &Id) {
        self.turns.lock().expect("live lock poisoned").remove(&(bot.clone(), thread.clone(), Some(work.clone())));
    }

    pub fn views(&self, bot: &Id, thread: &Id) -> Vec<LiveView> {
        let turns = self.turns.lock().expect("live lock poisoned");
        let mut turns: Vec<_> = turns.values().filter(|turn| &turn.bot == bot && &turn.thread == thread).collect();
        turns.sort_by_key(|turn| turn.sequence);
        turns.into_iter().map(LiveView::of).collect()
    }

    /// Folds one event of the turn in flight. An event for a thread with no turn
    /// in flight (a turn that settled between the read and the fold) is dropped.
    pub fn observe(&self, bot: &Id, thread: &Id, event: &EngineEvent, at: Timestamp) {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        if let Some(turn) = turns.get_mut(&(bot.clone(), thread.clone(), None)) {
            turn.observe(event, at);
        }
    }

    pub fn refresh(&self, bot: &Id, thread: &Id, state: EngineState) {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        if let Some(turn) = turns.get_mut(&(bot.clone(), thread.clone(), None)) {
            turn.refresh(state);
        }
    }

    /// Drops the turn `started` names, once it settles: from here the store is
    /// the whole answer. A turn that has already been replaced by a newer one on
    /// the same thread leaves the newer entry alone.
    pub fn end(&self, bot: &Id, thread: &Id, started: Timestamp) {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        let key = (bot.clone(), thread.clone(), None);
        if turns.get(&key).map(LiveTurn::started_at) == Some(started) {
            turns.remove(&key);
        }
    }

    /// Everything one call printed, in full, while its turn is live. None once
    /// the turn settles: from then on the transcript is the truth.
    pub fn tool_output(&self, bot: &Id, thread: &Id, call: &str) -> Option<String> {
        let turns = self.turns.lock().expect("live lock poisoned");
        turns
            .get(&(bot.clone(), thread.clone(), None))
            .and_then(|turn| turn.outputs.get(call).cloned())
    }

    pub fn turn(&self, bot: &Id, thread: &Id) -> Option<LiveTurn> {
        self.turns
            .lock()
            .expect("live lock poisoned")
            .values()
            .filter(|turn| &turn.bot == bot && &turn.thread == thread)
            .max_by_key(|turn| turn.sequence)
            .cloned()
    }

    /// The view a poll gets: the turn, or the empty view a thread with no child has.
    pub fn view(&self, bot: &Id, thread: &Id) -> LiveView {
        match self.turn(bot, thread) {
            Some(turn) => LiveView::of(&turn),
            None => LiveView::empty(),
        }
    }

    /// How many turns were in flight when this was asked: the daemon's own health.
    pub fn running(&self) -> usize {
        self.turns.lock().expect("live lock poisoned").len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> (Id, Id) {
        (Id::parse("p1").unwrap(), Id::parse("t1").unwrap())
    }

    fn at(millis: u64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn delta(text: &str) -> EngineEvent {
        EngineEvent::TextDelta {
            id: "msg-2".to_string(),
            text: text.to_string(),
        }
    }

    #[test]
    fn thinking_is_separate_bounded_and_cleared_on_settle() {
        let (bot, thread) = ids();
        let live = Live::new();
        live.begin(&bot, &thread, at(1));
        live.observe(
            &bot,
            &thread,
            &EngineEvent::ThinkingDelta {
                id: "msg-2".into(),
                text: "é".repeat(3000),
            },
            at(2),
        );
        let view = live.view(&bot, &thread);
        assert!(view.thinking.len() <= crate::tail::BYTES);
        assert!(view.text.is_empty());
        live.observe(&bot, &thread, &EngineEvent::Settled, at(3));
        assert!(live.view(&bot, &thread).thinking.is_empty());
        live.end(&bot, &thread, at(1));
        assert!(live.view(&bot, &thread).thinking.is_empty());
    }

    #[test]
    fn a_second_messages_thoughts_keep_a_break_from_the_first() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(
            &EngineEvent::ThinkingDelta { id: "msg-2".into(), text: "First thought.".into() },
            at(2),
        );
        turn.observe(
            &EngineEvent::ThinkingDelta { id: "msg-2".into(), text: " More.".into() },
            at(3),
        );
        assert_eq!(turn.thinking(), "First thought. More.");
        turn.observe(
            &EngineEvent::ToolStarted { call: "c1".into(), name: "bash".into(), summary: "ls".into() },
            at(4),
        );
        turn.observe(
            &EngineEvent::ThinkingDelta { id: "msg-4".into(), text: "Second thought.".into() },
            at(5),
        );
        assert_eq!(turn.thinking(), "First thought. More.\n\nSecond thought.");
    }

    #[test]
    fn dispatch_work_and_conversation_never_replace_each_other() {
        let (bot, thread) = ids();
        let a = Id::parse("dispatch-a").unwrap();
        let b = Id::parse("dispatch-b").unwrap();
        let live = Live::new();
        live.begin(&bot, &thread, at(1));
        live.begin_work(&bot, &thread, &a, at(2));
        live.begin_work(&bot, &thread, &b, at(3));
        live.observe(&bot, &thread, &delta("conversation"), at(4));
        live.observe_work(&bot, &thread, &a, &delta("first"), at(4));
        live.observe_work(&bot, &thread, &b, &delta("second"), at(4));
        assert_eq!(live.views(&bot, &thread).len(), 3);
        assert_eq!(live.view(&bot, &thread).work, Some(b.clone()));
        live.end_work(&bot, &thread, &a);
        live.end(&bot, &thread, at(1));
        assert_eq!(live.views(&bot, &thread).len(), 1);
        assert_eq!(live.view(&bot, &thread).text, "second");
    }

    #[test]
    fn the_answer_arrives_in_pieces_and_a_finished_message_clears_it() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(&EngineEvent::Started, at(2));
        turn.observe(&delta("The cap"), at(3));
        turn.observe(&delta("tain is"), at(4));
        assert_eq!(turn.text(), "The captain is");
        assert!(turn.streaming());

        turn.observe(
            &EngineEvent::Text {
                id: "msg-2".to_string(),
                text: "The captain is here".to_string(),
            },
            at(5),
        );
        assert_eq!(turn.text(), "", "a stored message is not streamed twice");
        assert!(!turn.streaming());
    }

    #[test]
    fn the_block_and_the_stored_entry_are_named_by_one_id() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1_000));
        turn.observe(&delta("half"), at(2));
        let id = turn.message_id().cloned().expect("a named message");
        assert_eq!(
            id,
            message_id("msg-2", at(1_000)).unwrap(),
            "the block carries the id the store will use"
        );

        // The same message keeps its id to its last delta and its end.
        turn.observe(&delta(" answer"), at(3));
        assert_eq!(turn.message_id().cloned(), Some(id.clone()));
        turn.observe(
            &EngineEvent::Text {
                id: "msg-2".to_string(),
                text: "half answer".to_string(),
            },
            at(4),
        );
        assert_eq!(turn.message_id().cloned(), Some(id));
    }

    #[test]
    fn an_engine_name_is_made_path_safe_and_kept_unique_per_turn() {
        let id = message_id("msg-4", at(1_000)).expect("a message id");
        assert_eq!(id.as_str(), format!("msg-4-{}", base36(1_000)));
        assert!(Id::parse(id.as_str()).is_ok());

        let upper = message_id("MSG.4/7", at(1_000)).expect("a message id");
        assert_eq!(upper.as_str(), format!("msg-4-7-{}", base36(1_000)));

        // omp counts message ids per session, so two wakes of one thread both
        // say msg-2; the turn's start keeps them apart.
        assert_ne!(
            message_id("msg-2", at(1_000)).unwrap(),
            message_id("msg-2", at(2_000)).unwrap()
        );

        assert!(message_id("", at(1_000)).is_none(), "no name, no id");
        let long = message_id(&"m".repeat(200), at(1_000)).unwrap();
        assert!(long.as_str().len() <= 64, "{}", long.as_str().len());
    }

    #[test]
    fn a_tool_is_in_flight_from_its_start_to_its_own_end() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        let start = |call: &str, name: &str| EngineEvent::ToolStarted {
            call: call.to_string(),
            name: name.to_string(),
            summary: format!("{name} about to run"),
        };
        turn.observe(&start("c1", "bash"), at(2));
        turn.observe(&start("c2", "read"), at(3));
        assert_eq!(turn.tools().len(), 2);

        turn.observe(
            &EngineEvent::ToolUpdate {
                call: "c1".to_string(),
                output: "one\ntwo\n".to_string(),
            },
            at(4),
        );
        assert_eq!(turn.tools()[0].tail.text(), "one\ntwo");
        assert!(!turn.tools()[0].done, "the call is still running");

        turn.observe(
            &EngineEvent::Tool {
                call: "c1".to_string(),
                name: "bash".to_string(),
                command: "seq 1 40".to_string(),
                output: numbered(40),
                is_error: false,
                duration_ms: None,
                exit_code: None,
            },
            at(5),
        );
        // A finished call keeps its row, its count and its output until the turn
        // settles; the other call is untouched.
        assert_eq!(turn.tools().len(), 2);
        assert!(turn.tools()[0].done);
        assert_eq!(turn.tools()[0].tail.lines(), 40);
        assert_eq!(
            turn.tools()[0].tail.text().lines().count(),
            crate::tail::LINES
        );
        assert_eq!(turn.text(), "", "a tool prints nothing into the answer");
    }

    #[test]
    fn the_run_of_a_tool_is_kept_for_the_one_route_that_asks_for_it() {
        let live = Live::new();
        let (bot, thread) = ids();
        let started = live.begin(&bot, &thread, at(1));
        live.observe(
            &bot,
            &thread,
            &EngineEvent::ToolStarted {
                call: "c1".to_string(),
                name: "bash".to_string(),
                summary: "seq 1 40".to_string(),
            },
            at(2),
        );
        live.observe(
            &bot,
            &thread,
            &EngineEvent::Tool {
                call: "c1".to_string(),
                name: "bash".to_string(),
                command: "seq 1 40".to_string(),
                output: numbered(40),
                is_error: false,
                duration_ms: None,
                exit_code: None,
            },
            at(3),
        );

        assert_eq!(
            live.tool_output(&bot, &thread, "c1").as_deref(),
            Some(numbered(40).as_str()),
            "the route gets every line, not the tail"
        );
        assert_eq!(live.tool_output(&bot, &thread, "nobody"), None);

        live.end(&bot, &thread, started);
        assert_eq!(
            live.tool_output(&bot, &thread, "c1"),
            None,
            "after the settle the store is the truth"
        );
    }

    fn numbered(count: usize) -> String {
        (1..=count).map(|line| format!("{line}\n")).collect()
    }

    #[test]
    fn an_ask_stops_the_stream_but_not_the_turn() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(&EngineEvent::Started, at(2));
        turn.observe(&delta("let me look"), at(3));
        turn.observe(
            &EngineEvent::Ask(crate::AskDraft {
                id: Id::parse("a1").unwrap(),
                kind: crate::AskKind::Select,
                title: "Which branch?".to_string(),
                detail: None,
                options: vec!["main".to_string()],
            }),
            at(4),
        );
        assert!(!turn.streaming());
        assert_eq!(
            turn.text(),
            "let me look",
            "what streamed is still readable"
        );
    }

    #[test]
    fn the_engine_state_is_taken_but_the_mode_may_not_claim_text_is_arriving() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.refresh(EngineState {
            streaming: false,
            settled: true,
            pending_async: true,
            context_percent: Some(8.5),
            queued: 2,
        });
        assert!(turn.pending_async());
        assert_eq!(turn.context_percent(), Some(8.5));
        assert_eq!(turn.queued(), 2);
        assert!(
            !turn.streaming(),
            "only the turn's own events say what is streaming"
        );
    }

    #[test]
    fn a_settled_turn_leaves_no_entry_behind() {
        let live = Live::new();
        let (bot, thread) = ids();
        let started = live.begin(&bot, &thread, at(1));
        live.observe(&bot, &thread, &delta("hello"), at(2));
        assert!(live.view(&bot, &thread).is_live());

        live.end(&bot, &thread, started);
        let view = live.view(&bot, &thread);
        assert_eq!(view, LiveView::empty());
        assert!(view.settled && !view.streaming && view.text.is_empty());
        assert_eq!(live.running(), 0);
    }

    #[test]
    fn a_late_turn_ending_does_not_clear_a_newer_one() {
        let live = Live::new();
        let (bot, thread) = ids();
        let first = live.begin(&bot, &thread, at(1));
        let second = live.begin(&bot, &thread, at(2));
        assert_ne!(first, second);

        live.end(&bot, &thread, first);
        assert!(
            live.view(&bot, &thread).is_live(),
            "the older turn must not take the newer one's entry"
        );
        live.end(&bot, &thread, second);
        assert!(!live.view(&bot, &thread).is_live());
    }

    #[test]
    fn a_thread_with_no_turn_reads_as_settled_and_empty() {
        let live = Live::new();
        let view = live.view(&Id::parse("p9").unwrap(), &Id::parse("t9").unwrap());
        assert!(view.settled);
        assert!(view.tools.is_empty());
        assert_eq!(view.started_at, None);
        assert_eq!(live.running(), 0);
    }

    #[test]
    fn an_event_for_a_thread_with_no_turn_is_ignored() {
        let live = Live::new();
        let (bot, thread) = ids();
        live.observe(&bot, &thread, &delta("nobody"), at(1));
        assert_eq!(live.running(), 0);
        assert_eq!(live.view(&bot, &thread), LiveView::empty());
    }

    #[test]
    fn waiting_outranks_working_which_outranks_idle() {
        assert_eq!(Activity::Idle.worst(Activity::Working), Activity::Working);
        assert_eq!(
            Activity::Working.worst(Activity::Waiting),
            Activity::Waiting
        );
        assert_eq!(Activity::Waiting.worst(Activity::Idle), Activity::Waiting);
        assert_eq!(Activity::Idle.worst(Activity::Idle), Activity::Idle);
    }

    #[test]
    fn a_finished_tool_keeps_duration_exit_and_status_on_the_live_row() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(
            &EngineEvent::ToolStarted {
                call: "c1".into(),
                name: "bash".into(),
                summary: "false".into(),
            },
            at(2),
        );
        assert_eq!(turn.tools()[0].status, None, "a running call has no status yet");
        turn.observe(
            &EngineEvent::Tool {
                call: "c1".into(),
                name: "bash".into(),
                command: "false".into(),
                output: "boom".into(),
                is_error: true,
                duration_ms: Some(700),
                exit_code: Some(3),
            },
            at(3),
        );
        let tool = &turn.tools()[0];
        assert!(tool.done);
        assert_eq!(tool.duration_ms, Some(700));
        assert_eq!(tool.exit_code, Some(3));
        assert_eq!(tool.status, Some(ToolStatus::Failed));
    }

    #[test]
    fn a_tool_without_engine_metrics_reads_as_absent_on_the_live_row() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(
            &EngineEvent::ToolStarted {
                call: "c1".into(),
                name: "read".into(),
                summary: "src/main.rs".into(),
            },
            at(2),
        );
        turn.observe(
            &EngineEvent::Tool {
                call: "c1".into(),
                name: "read".into(),
                command: "src/main.rs".into(),
                output: "fn main() {}".into(),
                is_error: false,
                duration_ms: None,
                exit_code: None,
            },
            at(3),
        );
        let tool = &turn.tools()[0];
        assert_eq!(tool.duration_ms, None);
        assert_eq!(tool.exit_code, None);
        assert_eq!(tool.status, Some(ToolStatus::Ok));
    }

    #[test]
    fn thinking_blocks_keep_per_block_timing_and_engine_duration() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(
            &EngineEvent::ThinkingDelta {
                id: "msg-2".into(),
                text: "Weighing ".into(),
            },
            at(2),
        );
        turn.observe(
            &EngineEvent::ThinkingDelta {
                id: "msg-2".into(),
                text: "it.".into(),
            },
            at(3),
        );
        turn.observe(
            &EngineEvent::Thinking {
                id: "msg-2".into(),
                text: "Weighing it.".into(),
                duration_ms: Some(860),
            },
            at(4),
        );
        let blocks = turn.thinking_blocks();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].id, "msg-2");
        assert_eq!(blocks[0].text, "Weighing it.");
        assert_eq!(blocks[0].started_at, Some(at(2)));
        assert_eq!(blocks[0].duration_ms, Some(860));
        assert_eq!(turn.thinking(), "Weighing it.");
        assert_eq!(turn.thinking_blocks()[0].duration_ms, Some(860));

        turn.observe(
            &EngineEvent::ThinkingDelta {
                id: "msg-4".into(),
                text: "And again.".into(),
            },
            at(5),
        );
        assert_eq!(turn.thinking_blocks().len(), 2);
        assert_eq!(turn.thinking_blocks()[1].duration_ms, None);
        assert_eq!(turn.thinking(), "Weighing it.\n\nAnd again.");
    }

    #[test]
    fn thinking_blocks_clear_on_settle_and_with_the_text() {
        let mut turn = LiveTurn::new(ids().0, ids().1, None, at(1));
        turn.observe(
            &EngineEvent::ThinkingDelta {
                id: "msg-2".into(),
                text: "A thought.".into(),
            },
            at(2),
        );
        turn.observe(
            &EngineEvent::Text {
                id: "msg-2".into(),
                text: "An answer.".into(),
            },
            at(3),
        );
        assert!(turn.thinking_blocks().is_empty());
        turn.observe(
            &EngineEvent::ThinkingDelta {
                id: "msg-4".into(),
                text: "Another.".into(),
            },
            at(4),
        );
        turn.observe(&EngineEvent::Settled, at(5));
        assert!(turn.thinking_blocks().is_empty());
    }

    #[test]
    fn a_thread_is_waiting_on_an_ask_before_it_is_working() {
        let live = LiveView::empty();
        assert_eq!(activity(&live, 0), Activity::Idle);
        assert_eq!(activity(&live, 1), Activity::Waiting);

        let running = LiveView {
            settled: false,
            streaming: true,
            ..LiveView::empty()
        };
        assert_eq!(activity(&running, 0), Activity::Working);
        assert_eq!(activity(&running, 1), Activity::Waiting);
    }
}
