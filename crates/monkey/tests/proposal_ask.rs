//! The proposal ask, headless: a bot Monkey suggests reads as a decision in the conversation
//! it was filed from — the name it would take as the headline, its charter under it, the
//! citations that make the case, and two verbs in the place an ask's answers go. Five scenes,
//! because a decision has five moments: open, folded, decided yes, decided no, and refused.

use std::sync::Arc;

use monkey::demo;
use monkey::state::{AskResolution, Link, Page, ProposalState, State};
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
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

/// An open proposal: the draft's name is the headline in cream, the charter reads under it,
/// the citations carry their own source, and the two verbs use the ask's own language.
#[test]
fn an_open_proposal_names_the_bot_and_shows_its_citations() {
    let runtime = scene(demo::proposal_scene);
    let text = shown(&runtime);

    let name = element(&runtime, "proposal-prop-1-name");
    assert_eq!(name.text.as_deref(), Some("Release helper"));
    assert_eq!(name.text_color, Some(theme::text()), "the headline is cream");
    let style = name.text_style.clone().expect("type");
    assert_eq!(style.size, 15.0, "a step above the ask's body");
    assert!(
        !text.contains("Create a bot:"),
        "the ask's title is never the headline: {text}"
    );

    assert!(
        text.contains("Writes the release note from what landed"),
        "the charter under it: {text}"
    );
    assert!(
        text.contains("Wrote Friday's release note by hand from the merge log."),
        "the cited line, in the open: {text}"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-evidence-0-source")
            .text
            .as_deref(),
        Some("14:02"),
        "the entry's clock, in the conversation the person is already reading"
    );
    assert!(
        !text.contains("Evidence:"),
        "the wire's own detail is not the view: {text}"
    );
    assert!(
        !text.contains("monkey-thread") && !text.contains("worst-thread"),
        "no raw ids at the person: {text}"
    );

    let accept = element(&runtime, "proposal-prop-1-accept");
    assert_eq!(accept.fill, theme::raised(), "Accept is the raised control");
    assert_eq!(
        element(&runtime, "proposal-prop-1-accept-label").text_color,
        Some(theme::text()),
        "with a cream label"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-decline").fill.a,
        0.0,
        "Decline is quiet text with no surface of its own"
    );
    assert!(
        text.contains("Accept") && text.contains("Decline") && !text.contains("Dismiss"),
        "the ask's own language, two verbs and no third: {text}"
    );
}

/// The same ask in Activity's needs band: a proposal is an ask, so the band draws it in the
/// same rhythm rather than as a second list beside the questions — and draws it once.
#[test]
fn the_needs_band_draws_the_proposal_as_an_ask() {
    let mut runtime = scene(demo::proposal_scene);
    runtime.update(|state, tx| {
        state.page = Page::Activity;
        tx.instant();
    });
    runtime.frame(0.05);
    let text = shown(&runtime);
    assert!(text.contains("NEEDS YOU"), "{text}");
    assert!(text.contains("Release helper"), "{text}");
    assert!(text.contains("Wrote Friday's release note by hand from the merge log."));
    assert!(text.contains("Accept") && text.contains("Decline"));
    assert_eq!(
        runtime
            .elements()
            .into_iter()
            .filter(|element| !element.exiting
                && element.key.as_deref() == Some("proposal-prop-1"))
            .count(),
        1,
        "one proposal, one row"
    );
    assert!(
        !text.contains("Evidence:") && !text.contains("monkey-thread:"),
        "the band never prints the wire's detail: {text}"
    );
}

/// Five citations: three read in the open, the other two behind one quiet count that expands.
#[test]
fn five_citations_fold_to_three_and_open_from_one_count() {
    let mut runtime = scene(demo::proposal_more_scene);
    let folded = shown(&runtime);
    assert!(folded.contains("Wrote Friday's release note by hand"));
    assert!(folded.contains("Copied last week's note and changed the version numbers."));
    assert!(folded.contains("+2 more"), "the rest, said once: {folded}");
    assert!(
        !folded.contains("The release gate was still open when the note went out.")
            && !folded.contains("Missed the breaking change in the queue retries."),
        "the last two citations wait behind the count: {folded}"
    );

    let opened = scene(demo::proposal_more_open_scene);
    let every = shown(&opened);
    assert!(every.contains("Missed the breaking change in the queue retries."));
    assert!(every.contains("Show less"));
    assert!(!every.contains("+2 more"));
    assert_eq!(
        element(&opened, "proposal-prop-1-evidence-3-source")
            .text
            .as_deref(),
        Some("Analyse the queue… · 10:58"),
        "a citation from another conversation names it in a few words, and its entry's clock"
    );

    // The count opens the rest, and the same control puts it back.
    runtime.click("proposal-prop-1-more");
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Missed the breaking change in the queue retries."));
    runtime.update(|state, tx| {
        state.toggle_tool("proposal-prop-1-more");
        tx.instant();
    });
    runtime.frame(0.0);
    assert!(
        !shown(&runtime).contains("Missed the breaking change in the queue retries."),
        "the same control folds it back"
    );
}

/// Accepted: the ask keeps its place and says so in one muted line, and the rail carries the
/// bot the existing bots read lists — no second list, no invented row.
#[test]
fn an_accepted_proposal_keeps_its_place_and_the_rail_carries_the_bot() {
    let runtime = scene(demo::proposal_accepted_scene);
    let text = shown(&runtime);
    assert!(text.contains("Accepted · 10:14"), "{text}");
    assert!(!text.contains("Decline"), "the verbs are gone: {text}");

    let record = element(&runtime, "proposal-prop-1-record");
    assert_eq!(record.text_color, Some(theme::muted()), "one muted line");
    assert_eq!(
        element(&runtime, "proposal-prop-1-name").text_color,
        Some(theme::muted()),
        "the headline steps back with the decision"
    );

    let rail = element(&runtime, "bot-prop-1");
    assert!(
        rail.path.contains("/rail/"),
        "the new bot is a row of the rail: {}",
        rail.path
    );
    let in_rail: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.rect[0] < 200.0)
        .filter_map(|element| element.text)
        .collect();
    assert!(
        in_rail.iter().any(|line| line == "Release helper"),
        "the rail carries the name the proposal made: {in_rail:?}"
    );
}

/// Declined: the same muted record and never the error ink. Declining is a decision, not a
/// fault, and it creates nothing.
#[test]
fn a_declined_proposal_reads_muted_and_never_in_danger() {
    let runtime = scene(demo::proposal_declined_scene);
    let text = shown(&runtime);
    assert!(text.contains("Declined · 10:14"), "{text}");
    assert!(!text.contains("Accept"));
    let record = element(&runtime, "proposal-prop-1-record");
    assert_eq!(record.text_color, Some(theme::muted()));
    assert_ne!(record.text_color, Some(theme::danger()));
    assert!(
        !runtime
            .state
            .snapshot
            .bots
            .iter()
            .any(|bot| bot.id == "prop-1"),
        "a decline creates nothing"
    );
    assert_eq!(
        runtime.state.snapshot.asks[1].proposal.as_ref().map(|p| p.state),
        Some(ProposalState::Dismissed)
    );
}

/// A refused answer: the ask is still open because nothing was recorded, and the route's own
/// words are the only thing on the page in the error ink.
#[test]
fn a_failed_answer_is_the_only_error() {
    let runtime = scene(demo::proposal_failed_scene);
    let text = shown(&runtime);
    assert!(
        text.contains("did not record that answer"),
        "the route's words: {text}"
    );
    let strip = element(&runtime, "header-error");
    assert_eq!(strip.text_color, Some(theme::danger()), "in the error ink");
    assert!(
        text.contains("Accept") && text.contains("Decline"),
        "nothing was recorded, so both verbs are still there: {text}"
    );
    assert!(
        !text.contains("Accepted") && !text.contains("Declined"),
        "no record was written: {text}"
    );
    let state = &runtime.state.snapshot.asks[1];
    assert_eq!(state.resolution, AskResolution::Open);
    assert_eq!(
        state.proposal.as_ref().map(|proposal| proposal.state),
        Some(ProposalState::Open)
    );
}
