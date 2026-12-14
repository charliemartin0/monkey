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

use monkey_domain::{Id, Timestamp};

use crate::ports::{EngineEvent, EngineState};

/// A tool the engine is running right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTool {
    pub call: String,
    pub name: String,
    /// What the engine said the call is about, not what it returned.
    pub summary: String,
    pub started_at: Timestamp,
}

/// One turn in flight: the message being streamed, the tools still running, and
/// what the engine last said about the session.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveTurn {
    project: Id,
    thread: Id,
    started_at: Timestamp,
    text: String,
    tools: Vec<LiveTool>,
    streaming: bool,
    pending_async: bool,
    context_percent: Option<f64>,
    queued: usize,
}

impl LiveTurn {
    fn new(project: Id, thread: Id, at: Timestamp) -> LiveTurn {
        LiveTurn {
            project,
            thread,
            started_at: at,
            text: String::new(),
            tools: Vec::new(),
            streaming: false,
            pending_async: false,
            context_percent: None,
            queued: 0,
        }
    }

    pub fn project(&self) -> &Id {
        &self.project
    }

    pub fn thread(&self) -> &Id {
        &self.thread
    }

    pub fn started_at(&self) -> Timestamp {
        self.started_at
    }

    /// The assistant text of the message being streamed. A finished message is
    /// cleared: it is in the store by then, and the window draws it from there.
    pub fn text(&self) -> &str {
        &self.text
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
            EngineEvent::TextDelta { text } => {
                self.streaming = true;
                self.text.push_str(text);
            }
            EngineEvent::Text { .. } => {
                // The message is finished and stored; the next delta starts a new one.
                self.text.clear();
                self.streaming = false;
            }
            EngineEvent::ToolStarted {
                call,
                name,
                summary,
            } => self.tools.push(LiveTool {
                call: call.clone(),
                name: name.clone(),
                summary: summary.clone(),
                started_at: at,
            }),
            EngineEvent::Tool { call, .. } => {
                self.tools.retain(|tool| tool.call != *call);
            }
            EngineEvent::Ask(_) => {
                // The engine is blocked on the person, not answering.
                self.streaming = false;
            }
            EngineEvent::Settled | EngineEvent::Failed { .. } | EngineEvent::Interrupted { .. } => {
                self.streaming = false;
            }
            EngineEvent::Subagents(_) => {}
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
    pub streaming: bool,
    pub settled: bool,
    pub pending_async: bool,
    pub context_percent: Option<f64>,
    pub queued: usize,
    pub text: String,
    pub tools: Vec<LiveTool>,
    pub started_at: Option<Timestamp>,
}

impl LiveView {
    /// Nothing in flight: the store is the only truth.
    pub fn empty() -> LiveView {
        LiveView {
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
            text: String::new(),
            tools: Vec::new(),
            started_at: None,
        }
    }

    pub fn of(turn: &LiveTurn) -> LiveView {
        LiveView {
            streaming: turn.streaming,
            settled: false,
            pending_async: turn.pending_async,
            context_percent: turn.context_percent,
            queued: turn.queued,
            text: turn.text.clone(),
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
        if rank(other) > rank(self) { other } else { self }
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

/// The turns in flight, keyed by the thread they belong to.
///
/// Cloning is cheap and shares the same map: the daemon holds one, every turn
/// writes its own thread's entry, and every poll reads them.
#[derive(Debug, Clone, Default)]
pub struct Live {
    turns: Arc<Mutex<BTreeMap<(Id, Id), LiveTurn>>>,
}

impl Live {
    pub fn new() -> Live {
        Live::default()
    }

    /// Starts a turn and returns the stamp that names it. A previous entry for the
    /// same thread is replaced: one turn per thread is what the session allows.
    pub fn begin(&self, project: &Id, thread: &Id, at: Timestamp) -> Timestamp {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        turns.insert(
            (project.clone(), thread.clone()),
            LiveTurn::new(project.clone(), thread.clone(), at),
        );
        at
    }

    /// Folds one event of the turn in flight. An event for a thread with no turn
    /// in flight (a turn that settled between the read and the fold) is dropped.
    pub fn observe(&self, project: &Id, thread: &Id, event: &EngineEvent, at: Timestamp) {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        if let Some(turn) = turns.get_mut(&(project.clone(), thread.clone())) {
            turn.observe(event, at);
        }
    }

    pub fn refresh(&self, project: &Id, thread: &Id, state: EngineState) {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        if let Some(turn) = turns.get_mut(&(project.clone(), thread.clone())) {
            turn.refresh(state);
        }
    }

    /// Drops the turn `started` names, once it settles: from here the store is
    /// the whole answer. A turn that has already been replaced by a newer one on
    /// the same thread leaves the newer entry alone.
    pub fn end(&self, project: &Id, thread: &Id, started: Timestamp) {
        let mut turns = self.turns.lock().expect("live lock poisoned");
        let key = (project.clone(), thread.clone());
        if turns.get(&key).map(LiveTurn::started_at) == Some(started) {
            turns.remove(&key);
        }
    }

    pub fn turn(&self, project: &Id, thread: &Id) -> Option<LiveTurn> {
        self.turns
            .lock()
            .expect("live lock poisoned")
            .get(&(project.clone(), thread.clone()))
            .cloned()
    }

    /// The view a poll gets: the turn, or the empty view a thread with no child has.
    pub fn view(&self, project: &Id, thread: &Id) -> LiveView {
        match self.turn(project, thread) {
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
            text: text.to_string(),
        }
    }

    #[test]
    fn the_answer_arrives_in_pieces_and_a_finished_message_clears_it() {
        let mut turn = LiveTurn::new(ids().0, ids().1, at(1));
        turn.observe(&EngineEvent::Started, at(2));
        turn.observe(&delta("The cap"), at(3));
        turn.observe(&delta("tain is"), at(4));
        assert_eq!(turn.text(), "The captain is");
        assert!(turn.streaming());

        turn.observe(
            &EngineEvent::Text {
                text: "The captain is here".to_string(),
            },
            at(5),
        );
        assert_eq!(turn.text(), "", "a stored message is not streamed twice");
        assert!(!turn.streaming());
    }

    #[test]
    fn a_tool_is_in_flight_from_its_start_to_its_own_end() {
        let mut turn = LiveTurn::new(ids().0, ids().1, at(1));
        let start = |call: &str, name: &str| EngineEvent::ToolStarted {
            call: call.to_string(),
            name: name.to_string(),
            summary: format!("{name} about to run"),
        };
        turn.observe(&start("c1", "bash"), at(2));
        turn.observe(&start("c2", "read"), at(3));
        assert_eq!(turn.tools().len(), 2);

        turn.observe(
            &EngineEvent::Tool {
                call: "c1".to_string(),
                name: "bash".to_string(),
                summary: "its output".to_string(),
                is_error: false,
            },
            at(4),
        );
        assert_eq!(turn.tools().len(), 1);
        assert_eq!(turn.tools()[0].name, "read", "the other call is still running");
    }

    #[test]
    fn an_ask_stops_the_stream_but_not_the_turn() {
        let mut turn = LiveTurn::new(ids().0, ids().1, at(1));
        turn.observe(&EngineEvent::Started, at(2));
        turn.observe(&delta("let me look"), at(3));
        turn.observe(
            &EngineEvent::Ask(crate::AskDraft {
                id: Id::parse("a1").unwrap(),
                kind: crate::AskKind::Select,
                title: "Allow tool: bash".to_string(),
                detail: None,
                options: vec!["Approve".to_string()],
                approval: true,
            }),
            at(4),
        );
        assert!(!turn.streaming());
        assert_eq!(turn.text(), "let me look", "what streamed is still readable");
    }

    #[test]
    fn the_engine_state_is_taken_but_the_mode_may_not_claim_text_is_arriving() {
        let mut turn = LiveTurn::new(ids().0, ids().1, at(1));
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
        assert!(!turn.streaming(), "only the turn's own events say what is streaming");
    }

    #[test]
    fn a_settled_turn_leaves_no_entry_behind() {
        let live = Live::new();
        let (project, thread) = ids();
        let started = live.begin(&project, &thread, at(1));
        live.observe(&project, &thread, &delta("hello"), at(2));
        assert!(live.view(&project, &thread).is_live());

        live.end(&project, &thread, started);
        let view = live.view(&project, &thread);
        assert_eq!(view, LiveView::empty());
        assert!(view.settled && !view.streaming && view.text.is_empty());
        assert_eq!(live.running(), 0);
    }

    #[test]
    fn a_late_turn_ending_does_not_clear_a_newer_one() {
        let live = Live::new();
        let (project, thread) = ids();
        let first = live.begin(&project, &thread, at(1));
        let second = live.begin(&project, &thread, at(2));
        assert_ne!(first, second);

        live.end(&project, &thread, first);
        assert!(
            live.view(&project, &thread).is_live(),
            "the older turn must not take the newer one's entry"
        );
        live.end(&project, &thread, second);
        assert!(!live.view(&project, &thread).is_live());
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
        let (project, thread) = ids();
        live.observe(&project, &thread, &delta("nobody"), at(1));
        assert_eq!(live.running(), 0);
        assert_eq!(live.view(&project, &thread), LiveView::empty());
    }

    #[test]
    fn waiting_outranks_working_which_outranks_idle() {
        assert_eq!(Activity::Idle.worst(Activity::Working), Activity::Working);
        assert_eq!(Activity::Working.worst(Activity::Waiting), Activity::Waiting);
        assert_eq!(Activity::Waiting.worst(Activity::Idle), Activity::Waiting);
        assert_eq!(Activity::Idle.worst(Activity::Idle), Activity::Idle);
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
