use std::sync::Arc;

use monkey::demo;
use monkey::state::{Link, State};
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

fn rect(runtime: &Runtime<State>, key: &str) -> [f32; 4] {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .map(|element| element.rect)
        .unwrap_or_else(|| panic!("no element {key} in the tree"))
}

fn gap(runtime: &Runtime<State>, above: &str, below: &str) -> f32 {
    let above = rect(runtime, above);
    let below = rect(runtime, below);
    below[1] - (above[1] + above[3])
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

/// "Nothing said yet." is a claim about the whole conversation. A group drawn under it makes
/// the sentence a lie, and an empty one that still has no groups must keep it.
#[test]
fn the_empty_line_is_never_said_over_a_group() {
    let mut runtime = scene(demo::groups_scene);
    let text = shown(&runtime);
    assert!(!text.contains("Nothing said yet."), "{text}");
    assert!(text.contains("working"), "the dispatch group is drawn: {text}");
    assert!(text.contains("release notes"), "and the proposal ask: {text}");

    runtime.update(|state, _| {
        for captain in &mut state.snapshot.captains {
            for thread in &mut captain.threads {
                thread.live.dispatches.clear();
            }
        }
        state.snapshot.asks.retain(|ask| ask.proposal.is_none());
    });
    runtime.frame(0.0);
    let bare = shown(&runtime);
    assert!(bare.contains("Nothing said yet."), "with nothing in the column it is true: {bare}");
}

/// A bot and the project it works in are often the same word — the default case, since a
/// project's name is its folder's. The eyebrow says it once and keeps the state word.
#[test]
fn a_dispatch_whose_bot_and_project_are_one_word_says_it_once() {
    let runtime = scene(demo::groups_scene);
    let key = "dispatch-dispatch-groups";
    let bot = runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(&format!("{key}-bot")))
        .and_then(|element| element.text);
    assert_eq!(bot.as_deref(), Some("queue"));
    assert!(
        runtime.elements().into_iter()
            .all(|element| element.key.as_deref() != Some(&format!("{key}-project"))),
        "the same word is not said twice"
    );
    let line = shown(&runtime);
    assert_eq!(line.matches("queue").count(), 1, "one queue, then its state: {line}");

    // Two different words still both show: the project is where the work happens.
    let apart = scene(demo::dispatch_cli_running_scene);
    assert!(
        apart.elements().into_iter().any(|element| !element.exiting
            && element.key.as_deref() == Some("dispatch-01m9wd0000-project")),
        "a project with its own name keeps its place in the eyebrow"
    );
}

#[test]
fn turn_rhythm_separates_by_air_and_identity_not_a_container() {
    let runtime = scene(demo::turns_scene);
    let near = |actual: f32, want: f32, what: &str| {
        assert!((actual - want).abs() < 1.0, "{what}: {actual} against {want}");
    };
    near(gap(&runtime, "part-person-0", "entry-turn-attribution"), theme::TURN_GAP, "the scan gap");
    near(gap(&runtime, "entry-turn-attribution", "part-turn-0"), theme::ATTR_GAP, "the name on its body");
    near(gap(&runtime, "entry-person-author", "part-person-0"), theme::ATTR_GAP, "You on its body");
    near(gap(&runtime, "part-turn-0", "part-turn-1"), theme::TURN_GAP, "a dispatch under its turn");
    near(gap(&runtime, "entry-turn", "proposal-prop-turns"), theme::TURN_GAP, "a proposal ask");
    near(gap(&runtime, "proposal-prop-turns", "entry-live-1"), theme::TURN_GAP, "the live turn");
    assert_eq!(theme::TURN_GAP, theme::PART_GAP * 2.0, "between turns is double the breath inside");
    const _: () = assert!(theme::ATTR_GAP < theme::PART_GAP);

    let text_of = |key: &str| {
        runtime.elements().into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key))
            .and_then(|element| element.text)
    };
    let ink = |key: &str| {
        runtime.elements().into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key))
            .and_then(|element| element.text_color)
            .map(|color| color.hex())
            .unwrap_or_default()
    };
    assert_eq!(text_of("entry-person-author").as_deref(), Some("You"));
    assert!(ink("entry-person-author").to_lowercase().starts_with("#fff5dc"), "You is cream");
    assert!(ink("entry-turn-author").to_lowercase().starts_with("#a29d8f"), "the bot stays muted");
    assert!(ink("part-person-0").to_lowercase().starts_with("#fff5dc"));
    assert!(ink("part-turn-0").to_lowercase().starts_with("#fff5dc"), "both bodies are cream");
    assert_eq!(rect(&runtime, "part-person-0")[0], rect(&runtime, "part-turn-0")[0], "one left edge");
    assert_eq!(rect(&runtime, "entry-person-author")[0], rect(&runtime, "entry-turn-sigil")[0], "the sigil starts where You starts");
    assert!(runtime.elements().into_iter().all(|element| element.key.as_deref() != Some("entry-person-sigil")));
    assert!(runtime.elements().into_iter().any(|element| !element.exiting && element.key.as_deref() == Some("entry-live-1-sigil")), "the live turn keeps the sigil");
    for key in ["entry-person", "entry-turn", "entry-live-1", "proposal-prop-turns"] {
        let element = runtime.elements().into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is drawn"));
        assert_eq!(element.fill.a, 0.0, "{key} has no fill");
        assert!(element.border_color.is_none(), "{key} has no border");
    }
}

#[test]
fn short_result_scene_renders_summary() {
    let runtime = scene(demo::dispatch_settled_scene);
    assert!(shown(&runtime).contains("Reviewed the queue worker"));
    assert!(!shown(&runtime).contains("Show report"));
}
