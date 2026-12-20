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
fn a_timeout_offers_only_honest_recovery_choices() {
    let mut runtime = scene(demo::dispatch_failed_scene);
    runtime.update(|state, _| {
        let dispatch = state.snapshot.captains.iter_mut()
            .flat_map(|captain| &mut captain.threads)
            .find_map(|thread| thread.live.dispatches.get_mut("dispatch-1"))
            .unwrap();
        dispatch.timeout_recovery = true;
        dispatch.recovery_choices = vec!["review".into(), "retry_fresh".into()];
        dispatch.reason = Some("dispatch timed out after 30m".into());
        dispatch.branch = Some("omp/task/partial".into());
    });
    runtime.frame(0.0);
    let text = shown(&runtime);
    assert!(text.contains("dispatch timed out after 30m"), "{text}");
    assert!(text.contains("Partial work was retained"), "{text}");
    assert!(text.contains("retry does not include those changes"), "{text}");
    assert!(text.contains("Retry fresh"), "{text}");
    assert!(text.contains("View changes"), "{text}");
    assert!(!text.contains("Open draft"), "{text}");
    assert!(!text.contains("Apply"), "{text}");

    runtime.update(|state, _| {
        let dispatch = state.snapshot.captains.iter_mut()
            .flat_map(|captain| &mut captain.threads)
            .find_map(|thread| thread.live.dispatches.get_mut("dispatch-1"))
            .unwrap();
        dispatch.branch = None;
        dispatch.recovery_choices = vec!["retry_fresh".into()];
    });
    runtime.frame(0.0);
    let text = shown(&runtime);
    assert!(text.contains("No verified partial branch is available"), "{text}");
    assert!(text.contains("Retry fresh"), "{text}");
    assert!(!text.contains("View changes"), "{text}");
    runtime.click("part-turn-1-retry-fresh");
    assert_eq!(runtime.state.dispatch_retries, ["dispatch-1"]);
    runtime.state.retry_dispatch_fresh(&monkey::state::ConversationDispatch {
        id: "dispatch-1".into(),
        timeout_recovery: true,
        recovery_choices: vec!["retry_fresh".into()],
        ..Default::default()
    });
    assert_eq!(runtime.state.dispatch_retries, ["dispatch-1"], "a second press cannot file twice");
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
    assert!(ink("entry-person-author").to_lowercase().starts_with(&theme::text().hex()[..7]), "You is text ink");
    assert!(ink("entry-turn-author").to_lowercase().starts_with(&theme::muted().hex()[..7]), "the bot stays muted");
    assert!(ink("part-person-0").to_lowercase().starts_with(&theme::text().hex()[..7]));
    assert!(ink("part-turn-0").to_lowercase().starts_with(&theme::text().hex()[..7]), "both bodies are text ink");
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

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn labels(runtime: &Runtime<State>) -> Vec<String> {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.label).collect()
}

fn ink(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key).text_color.map(|color| color.hex()).unwrap_or_default()
}

/// The two actions, same weight, no fill, no accent, under the settled groups.
#[test]
fn a_settled_result_offers_apply_and_open_draft() {
    let runtime = scene(demo::dispatch_actions_scene);
    let text = shown(&runtime);
    assert!(text.contains("Apply"), "{text}");
    assert!(text.contains("Open draft"), "{text}");
    assert!(!text.contains("Applied"), "{text}");
    let verbs = labels(&runtime);
    assert!(verbs.contains(&"Apply".to_string()), "{verbs:?}");
    assert!(verbs.contains(&"Open draft".to_string()), "{verbs:?}");
    assert!(!verbs.iter().any(|label| label == "Retry" || label.contains("both")), "{verbs:?}");
    for key in ["part-turn-1-apply", "part-turn-1-draft"] {
        let action = element(&runtime, key);
        assert_eq!(action.fill.a, 0.0, "{key} has no fill");
        assert_eq!(action.role, "button");
    }
    for key in ["part-turn-1-apply-label", "part-turn-1-draft-label"] {
        let color = ink(&runtime, key).to_lowercase();
        assert!(color.starts_with(&theme::muted().hex()[..7]), "{key} is muted, not accent: {color}");
        assert!(!color.starts_with(&theme::accent().hex()[..7]), "{key} is not accent");
    }
    let apply = rect(&runtime, "part-turn-1-apply");
    let draft = rect(&runtime, "part-turn-1-draft");
    assert!((apply[1] - draft[1]).abs() < 1.0, "the two actions share a line");
    assert!(top(&runtime, "part-turn-1-apply") > top(&runtime, "part-turn-1-questions"),
        "the actions sit under the settled groups");
}

#[test]
fn running_failed_and_cancelled_do_not_offer_landing() {
    for fixture in [
        demo::dispatch_running_scene as fn(&mut State),
        demo::dispatch_failed_scene,
        demo::dispatch_cancelled_scene,
        demo::dispatch_cli_running_scene,
    ] {
        let runtime = scene(fixture);
        let verbs = labels(&runtime);
        assert!(!verbs.iter().any(|label| label == "Apply" || label == "Open draft"), "{verbs:?}");
    }
}

#[test]
fn applied_only_replaces_the_apply_action_with_a_muted_line() {
    let runtime = scene(demo::dispatch_applied_scene);
    let verbs = labels(&runtime);
    assert!(!verbs.iter().any(|label| label == "Apply"), "{verbs:?}");
    assert!(verbs.contains(&"Open draft".to_string()));
    let line = element(&runtime, "part-turn-1-applied");
    assert_eq!(line.text.as_deref(), Some("Applied"));
    assert!(ink(&runtime, "part-turn-1-applied").to_lowercase().starts_with(&theme::muted().hex()[..7]));
    assert_eq!(line.fill.a, 0.0);
}

#[test]
fn a_draft_names_the_issue_and_the_number_not_the_url() {
    let runtime = scene(demo::dispatch_draft_scene);
    let text = shown(&runtime);
    assert!(text.contains("01m9issue · #7"), "{text}");
    assert!(!text.contains("github.com"), "{text}");
    assert!(!text.contains("https://"), "{text}");
    let verbs = labels(&runtime);
    assert!(verbs.contains(&"Apply".to_string()));
    assert!(!verbs.iter().any(|label| label == "Open draft"), "{verbs:?}");
    assert!(ink(&runtime, "part-turn-1-draft-line").to_lowercase().starts_with(&theme::muted().hex()[..7]));
}

#[test]
fn both_landings_are_two_muted_lines_and_no_actions() {
    let runtime = scene(demo::dispatch_landed_scene);
    let text = shown(&runtime);
    assert!(text.contains("Applied"), "{text}");
    assert!(text.contains("01m9issue · #7"), "{text}");
    assert!(!text.contains("github.com"), "{text}");
    let verbs = labels(&runtime);
    assert!(!verbs.iter().any(|label| label == "Apply" || label == "Open draft"), "{verbs:?}");
    assert!(top(&runtime, "part-turn-1-draft-line") > top(&runtime, "part-turn-1-applied"));
}

#[test]
fn a_refused_apply_names_two_paths_with_danger_on_the_list_only() {
    let runtime = scene(demo::dispatch_apply_refused_scene);
    let text = shown(&runtime);
    let sentence = "the project has uncommitted changes on paths this dispatch also changes: src/retry.rs, docs/retries.md";
    assert!(text.contains(sentence), "{text}");
    assert_eq!(text.matches(sentence).count(), 1, "one sentence, not two: {text}");
    let overlap = element(&runtime, "part-turn-1-overlap");
    assert_eq!(overlap.text.as_deref(), Some(sentence));
    assert!(ink(&runtime, "part-turn-1-overlap").to_lowercase().starts_with(&theme::muted().hex()[..7]),
        "the sentence itself stays muted");
    let split = monkey::state::overlap_sentence(sentence).expect("the daemon's sentence");
    assert_eq!(&split.text[split.paths_at..], "src/retry.rs, docs/retries.md");
    assert!(!split.text[..split.paths_at].contains("src/retry.rs"));
    let verbs = labels(&runtime);
    assert!(verbs.contains(&"Apply".to_string()), "applied stays false, so the action remains");
    assert!(verbs.contains(&"Open draft".to_string()));
    assert!(!verbs.iter().any(|label| label == "Retry"));
    assert!(top(&runtime, "part-turn-1-overlap") > top(&runtime, "part-turn-1-apply"),
        "the refusal sits under the actions");
}

#[test]
fn a_refused_pull_names_the_daemon_error_and_the_action_is_the_retry() {
    let runtime = scene(demo::dispatch_pull_refused_scene);
    let text = shown(&runtime);
    assert!(text.contains("cannot push feat/queue: permission denied"), "{text}");
    assert!(ink(&runtime, "part-turn-1-pull-refused").to_lowercase().starts_with(&theme::muted().hex()[..7]));
    let verbs = labels(&runtime);
    assert!(verbs.contains(&"Open draft".to_string()), "{verbs:?}");
    assert!(verbs.contains(&"Apply".to_string()));
    assert!(!verbs.iter().any(|label| label == "Retry"), "{verbs:?}");
    assert!(top(&runtime, "part-turn-1-pull-refused") > top(&runtime, "part-turn-1-draft"));
}

#[test]
fn already_applied_is_the_applied_line_not_an_error() {
    let mut runtime = scene(demo::dispatch_actions_scene);
    runtime.update(|state, _| {
        state.record_landing("dispatch-1", monkey::state::LandingKind::Apply, Err(monkey::state::LandingRefusal {
            status: 409,
            error: "dispatch dispatch-1 was already applied".into(),
        }));
    });
    runtime.frame(0.0);
    let text = shown(&runtime);
    assert!(text.contains("Applied"), "{text}");
    assert!(!text.contains("was already applied"), "{text}");
    let verbs = labels(&runtime);
    assert!(!verbs.iter().any(|label| label == "Apply"), "{verbs:?}");
    assert!(verbs.contains(&"Open draft".to_string()));
    let dispatch = runtime.state.snapshot.captains.iter().flat_map(|captain| &captain.threads)
        .find_map(|thread| thread.live.dispatches.get("dispatch-1")).expect("the dispatch");
    assert!(dispatch.applied);
    assert!(dispatch.pull.is_none(), "apply does not open a draft");
}

/// A missing branch is the daemon's refusal, not a reason to hide the actions.
#[test]
fn a_settled_result_with_no_branch_still_shows_the_actions_and_the_refusal() {
    let mut runtime = scene(demo::dispatch_actions_scene);
    assert!(labels(&runtime).contains(&"Apply".to_string()));
    assert!(labels(&runtime).contains(&"Open draft".to_string()));
    runtime.update(|state, _| {
        state.record_landing("dispatch-1", monkey::state::LandingKind::Apply, Err(monkey::state::LandingRefusal {
            status: 400,
            error: "dispatch dispatch-1 settled without a branch, so there is nothing to apply".into(),
        }));
    });
    runtime.frame(0.0);
    let text = shown(&runtime);
    assert!(text.contains("settled without a branch, so there is nothing to apply"), "{text}");
    assert!(labels(&runtime).contains(&"Apply".to_string()), "the action is the retry");
    assert!(ink(&runtime, "part-turn-1-apply-refused").to_lowercase().starts_with(&theme::muted().hex()[..7]));
    let dispatch = runtime.state.snapshot.captains.iter().flat_map(|captain| &captain.threads)
        .find_map(|thread| thread.live.dispatches.get("dispatch-1")).expect("the dispatch");
    assert!(!dispatch.applied);
}
