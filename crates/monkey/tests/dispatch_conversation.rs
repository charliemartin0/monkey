use std::sync::Arc;

use monkey::demo;
use monkey::state::{Link, State};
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

fn shown(runtime: &Runtime<State>) -> String {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n")
}

#[test]
fn running_and_terminal_states_render_in_the_originating_turn() {
    for (fixture, word) in [
        (demo::dispatch_running_scene as fn(&mut State), "working"),
        (demo::dispatch_failed_scene, "failed"),
        (demo::dispatch_cancelled_scene, "cancelled"),
    ] {
        let runtime = scene(fixture);
        let text = shown(&runtime);
        assert!(text.contains(word), "{text}");
        assert!(text.contains("Performance Reviews Quarterly Insights"), "{text}");
        assert!(!text.contains(r#"{"id":"dispatch-1"#), "{text}");
        if word != "working" {
            assert!(text.contains("The work") || text.contains("The worker"), "{text}");
        }
    }
}

#[test]
fn settled_result_disclosures_open_inline_without_repeating_questions() {
    let mut runtime = scene(demo::dispatch_long_scene);
    let initial = shown(&runtime);
    assert!(initial.contains("Reviewed the queue worker"));
    assert!(initial.contains("+2 more"));
    assert!(initial.contains("Show report"));
    assert!(initial.contains("The staging limit still needs a follow-up."));
    assert!(initial.contains("Questions are in"));
    assert!(!initial.contains("Should staging use the same limit?"));
    assert!(!initial.contains("The retry path was examined"));
    assert!(!initial.contains("docs/retries.md"));
    runtime.click("part-turn-1-paths");
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("docs/retries.md"));
    runtime.click("part-turn-1-report");
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("The retry path was examined"));
}

fn top(runtime: &Runtime<State>, key: &str) -> f32 {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .map(|element| element.rect[1])
        .unwrap_or_else(|| panic!("no element {key} in the tree"))
}

#[test]
fn a_dispatch_filed_without_a_turn_reads_at_the_end_of_the_conversation() {
    let runtime = scene(demo::dispatch_cli_running_scene);
    let text = shown(&runtime);
    assert!(text.contains("working"), "{text}");
    assert!(text.contains("Performance Reviews Quarterly Insights"), "{text}");
    assert!(top(&runtime, "dispatch-01m9wd0000") > top(&runtime, "entry-turn"),
        "the fallback group sits under the conversation, not above it");
}

#[test]
fn a_failed_dispatch_with_no_result_says_its_state_and_its_reason() {
    let runtime = scene(demo::dispatch_cli_failed_scene);
    let text = shown(&runtime);
    assert!(text.contains("failed"), "{text}");
    assert!(text.contains("The engine exited before the work began."), "{text}");
    assert!(!text.contains("Show report"), "{text}");
    assert!(top(&runtime, "dispatch-01m9wd0000") > top(&runtime, "entry-turn"),
        "a failed dispatch still has a place in the conversation");
}

#[test]
fn an_attached_dispatch_keeps_its_turn_and_is_not_repeated() {
    let runtime = scene(demo::dispatch_long_scene);
    let text = shown(&runtime);
    assert_eq!(text.matches("Reviewed the queue worker").count(), 1, "{text}");
    assert!(top(&runtime, "part-turn-1") > top(&runtime, "entry-turn"),
        "the attached dispatch stays inside its turn");
}

#[test]
fn short_result_scene_renders_summary() {
    let runtime = scene(demo::dispatch_settled_scene);
    assert!(shown(&runtime).contains("Reviewed the queue worker"));
    assert!(!shown(&runtime).contains("Show report"));
}
