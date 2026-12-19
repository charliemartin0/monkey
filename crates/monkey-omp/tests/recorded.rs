//! The codec and the event projection, replayed over frames recorded from omp
//! 19.6.1 on otter-client (MONK-14). These are the real bytes: the fixture keeps
//! one frame of each kind, with long payloads shortened, and the approval frame
//! is the one the permission run received verbatim.

use monkey_app::EngineEvent;
use monkey_domain::Id;
use monkey_omp::{Decoder, WireFrame};

const FANOUT: &str = include_str!("fixtures/fanout.jsonl");
const APPROVAL: &str = include_str!("fixtures/approval.jsonl");

/// Decodes every line and hands the session events to the projection, as the
/// reader thread does.
fn replay(text: &str) -> Vec<EngineEvent> {
    let mut decoder = Decoder::new();
    let mut projection = monkey_omp::RosterProjection::new();
    let mut events = Vec::new();
    for line in text.lines() {
        match decoder.frame(line.as_bytes()).expect("every recorded frame decodes") {
            Some(WireFrame::Ready { .. }) => {}
            Some(WireFrame::Response { .. }) => {}
            Some(WireFrame::Ui(ui)) => {
                let id = Id::parse(ui.id.clone()).expect("the recorded dialogs carry ids");
                if let Some(draft) = monkey_omp::ask_draft(id, &ui) {
                    events.push(EngineEvent::Ask(draft));
                }
            }
            Some(WireFrame::Event(value)) => events.extend(projection.event(&value)),
            None => {}
        }
    }
    events
}

#[test]
fn the_ready_frame_advertises_the_cap_the_codec_enforces() {
    let mut decoder = Decoder::new();
    let frame = decoder
        .frame(FANOUT.lines().next().unwrap().as_bytes())
        .expect("the ready frame decodes")
        .expect("a frame");
    match frame {
        WireFrame::Ready {
            protocol_version,
            supported,
            max_frame_bytes,
        } => {
            assert_eq!(protocol_version, 1);
            assert_eq!(supported, vec![1, 2]);
            assert_eq!(max_frame_bytes, monkey_omp::MAX_FRAME_BYTES);
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

#[test]
fn every_recorded_frame_decodes_and_the_fanout_reads_as_one_turn() {
    let events = replay(FANOUT);
    let count = |wanted: &EngineEvent| events.iter().filter(|event| *event == wanted).count();

    assert_eq!(count(&EngineEvent::Started), 1, "one agent run");
    assert_eq!(
        count(&EngineEvent::Settled),
        1,
        "one quiescent session: {events:?}"
    );

    let text: Vec<&String> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(
        text.iter().any(|text| text.contains("PyLines")),
        "the captain's answer is a finished assistant message: {text:?}"
    );

    let tools: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::Tool { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert!(tools.contains(&"bash"), "tool rows: {tools:?}");

    let members: Vec<&String> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::Subagents(roster) => roster.first().map(|member| &member.id),
            _ => None,
        })
        .collect();
    assert_eq!(members.len(), 4, "two agents, started and completed");
    assert!(members.contains(&&"PyLines".to_string()), "{members:?}");
    assert!(members.contains(&&"TxtLines".to_string()), "{members:?}");
}

#[test]
fn recorded_frames_carry_omp_thought_and_tool_metrics() {
    let events = replay(FANOUT);
    let thoughts: Vec<u64> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::Thinking { duration_ms, .. } => *duration_ms,
            _ => None,
        })
        .collect();
    assert!(
        thoughts.contains(&860),
        "the recorded msg-4 thought carries omp's 860 ms: {thoughts:?}"
    );
    assert!(
        thoughts.contains(&2620),
        "the recorded msg-6 thought carries omp's 2620 ms: {thoughts:?}"
    );

    let tool_durations: Vec<(Option<u64>, Option<i32>, bool)> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::Tool {
                duration_ms,
                exit_code,
                is_error,
                ..
            } => Some((*duration_ms, *exit_code, *is_error)),
            _ => None,
        })
        .collect();
    assert!(
        tool_durations.iter().any(|(duration, ..)| duration.is_some()),
        "the recorded task result carries omp's totalDurationMs: {tool_durations:?}"
    );
    assert!(
        tool_durations.iter().any(|(duration, exit, is_error)| duration.is_none() && exit.is_none() && !is_error),
        "a recorded end without details leaves metrics unset: {tool_durations:?}"
    );
}

#[test]
fn the_permission_frame_never_creates_an_ask() {
    let events = replay(APPROVAL);
    assert!(!events.iter().any(|event| matches!(event, EngineEvent::Ask(_))));
    assert_eq!(monkey_omp::EngineConfig::default().approval_mode, "yolo");
    assert!(
        events.contains(&EngineEvent::Settled),
        "the turn settled after the tool ran: {events:?}"
    );
}
