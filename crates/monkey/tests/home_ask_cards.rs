//! Home's Inbox cards, headless at 1x: each ask kind is a structured card — who/when header,
//! active question, context and choices directly beneath — with peer choices on equal neutral
//! buttons, one accent primary only where a clear primary exists, keyboard reachable controls, a
//! quiet settled card on decision, and a collapse that folds rather than jumps.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::state::{
    AskResolution, Backend, CitationView, Link, LiveReply, ProposalState, Snapshot, State,
    ToolOutput,
};
use monkey::{demo, theme};
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state.scripted = true;
    setup(&mut state);
    seed_inbox(&mut state);
    let mut runtime = Runtime::new(state, monkey::view::view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn cards_scene() -> Runtime<State> {
    scene((1440.0, 1400.0), demo::home_inbox_cards_fixture)
}

fn seed_inbox(state: &mut State) {
    let asks = state.snapshot.asks.iter()
        .filter(|ask| matches!(ask.resolution, AskResolution::Open))
        .map(|ask| monkey::state::BotInboxRow {
            bot: ask.captain.clone(),
            thread: ask.thread.clone(),
            project: None,
            audience: "person".into(),
            actionable: true,
            ask: ask.clone(),
        })
        .collect();
    state.bot_inbox = Some(("monkey".into(), Some(Ok(monkey::state::BotInboxView {
        bot: "monkey".into(),
        kind: "root".into(),
        asks,
        completions: Vec::new(),
    }))));
    state.home_decision_initialized = true;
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
    runtime.frame(1.0 / 60.0);
}

fn select(runtime: &mut Runtime<State>, bot: &str, ask: &str) {
    click(runtime, &format!("home-decision-{bot}-{ask}"));
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..50 {
        runtime.frame(1.0 / 60.0);
    }
}

fn card_text(runtime: &Runtime<State>, card_key: &str) -> String {
    descendants(runtime, card_key)
        .into_iter()
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn descendants(runtime: &Runtime<State>, card_key: &str) -> Vec<ElementInfo> {
    let card = element(runtime, card_key);
    let prefix = format!("{}/", card.path);
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.path.starts_with(&prefix))
        .collect()
}

fn tab(runtime: &mut Runtime<State>, mods: Mods) {
    runtime.key(KeyEvent { key: Key::Tab, mods });
    runtime.frame(0.0);
}

fn tab_to(runtime: &mut Runtime<State>, key: &str) -> bool {
    for _ in 0..140 {
        tab(runtime, Mods::default());
        let focused = runtime
            .elements()
            .into_iter()
            .find(|element| !element.exiting && element.focused);
        if focused.as_ref().and_then(|element| element.key.as_deref()) == Some(key) {
            return true;
        }
    }
    false
}

fn press(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
}

fn type_text(runtime: &mut Runtime<State>, text: &str) {
    for letter in text.chars() {
        press(runtime, Key::Text(letter.to_string()));
    }
}

struct Fake {
    snapshot: Mutex<Result<Snapshot, String>>,
    answers: Mutex<Vec<(String, Option<String>, bool)>>,
    failure: Mutex<Option<String>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            snapshot: Mutex::new(Err("no snapshot".into())),
            answers: Mutex::new(Vec::new()),
            failure: Mutex::new(None),
        }
    }
}

impl Backend for Fake {
    fn snapshot(&self) -> Result<Snapshot, String> {
        self.snapshot.lock().unwrap().clone()
    }

    fn poll_live(&self, fetch_asks: bool) -> Result<LiveReply, String> {
        let snapshot = self.snapshot.lock().unwrap().clone()?;
        Ok(LiveReply {
            asks: fetch_asks.then_some(snapshot.asks),
            ..LiveReply::default()
        })
    }

    fn send(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn set_issue_status(&self, _project: &str, _issue: &str, _status: &str) -> Result<(), String> {
        Ok(())
    }

    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        self.answers.lock().unwrap().push((
            ask.to_string(),
            answer.map(str::to_string),
            decline,
        ));
        if let Some(error) = self.failure.lock().unwrap().clone() {
            return Err(error);
        }
        let mut guard = self.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().map_err(|error| error.clone())?;
        if let Some(found) = snapshot.asks.iter_mut().find(|known| known.id == ask) {
            found.resolution = if decline {
                AskResolution::Declined {
                    at: "10:14".into(),
                }
            } else {
                AskResolution::Answered {
                    answer: answer.unwrap_or_default().to_string(),
                    at: "10:14".into(),
                }
            };
            if let Some(proposal) = found.proposal.as_mut() {
                proposal.state = if decline {
                    ProposalState::Dismissed
                } else {
                    ProposalState::Accepted
                };
            }
        }
        Ok(())
    }

    fn tool_output(&self, _call: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }
}

fn fixture_snapshot() -> Snapshot {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_inbox_cards_fixture(&mut state);
    state.snapshot
}

fn wired_scene(fake: &Arc<Fake>) -> Runtime<State> {
    let snapshot = fixture_snapshot();
    *fake.snapshot.lock().unwrap() = Ok(snapshot.clone());
    let backend: Arc<dyn Backend> = fake.clone();
    let mut state = State::new(Link::new(backend));
    state.snapshot = snapshot;
    state.scripted = false;
    state.fixture = false;
    seed_inbox(&mut state);
    let mut runtime =
        Runtime::new(state, monkey::view::view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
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

fn long_label_fixture(state: &mut State) {
    demo::home_inbox_cards_fixture(state);
    let ask = state
        .snapshot
        .asks
        .iter_mut()
        .find(|ask| ask.id == "mission-check")
        .expect("the fixture ask");
    ask.question = "The linked release check failed twice on the release branch. Investigate the pipeline and open a follow-up?".into();
    ask.detail = Some("checks / release · pnpm test --workspace --runInBand".into());
    ask.options = vec![
        "Investigate the failed release checks and summarize the root cause".into(),
        "Leave the pipeline alone until the next scheduled run".into(),
    ];
}

#[test]
fn long_multiline_choices_wrap_inside_a_narrow_card_and_keep_keyboard_order() {
    let mut runtime = scene((420.0, 1400.0), long_label_fixture);
    select(&mut runtime, "monkey", "mission-check");
    let card = element(&runtime, "ask-mission-check").rect;
    let question = element(&runtime, "ask-mission-check-question");
    assert!(question.wrap, "a long question wraps");
    let first = element(&runtime, "ask-mission-check-opt-0");
    let second = element(&runtime, "ask-mission-check-opt-1");
    for (button, key) in [
        (first.clone(), "ask-mission-check-opt-0"),
        (second.clone(), "ask-mission-check-opt-1"),
        (element(&runtime, "ask-mission-check-decline"), "ask-mission-check-decline"),
    ] {
        assert!(
            button.rect[0] >= card[0] - 0.5
                && button.rect[0] + button.rect[2] <= card[0] + card[2] + 0.5,
            "{key} stays inside the narrow card: {:?} vs {card:?}",
            button.rect
        );
        assert!(button.focusable, "{key} stays keyboard reachable");
    }
    assert!(
        second.rect[1] > first.rect[1] + 1.0,
        "long peer choices wrap onto separate rows: {:?} {:?}",
        first.rect,
        second.rect
    );
    let label = element(&runtime, "ask-mission-check-opt-0-label");
    assert!(
        label.text_size.is_some_and(|size| size[1] > 18.0),
        "the long option label wraps instead of clipping: {:?}",
        label.text_size
    );
    assert_eq!(first.fill, second.fill, "wrapped peer choices stay equally neutral");
    assert!(tab_to(&mut runtime, "ask-mission-check-opt-0"));
    assert!(tab_to(&mut runtime, "ask-mission-check-opt-1"));
    assert!(tab_to(&mut runtime, "ask-mission-check-decline"));
    press(&mut runtime, Key::Text(" ".into()));
    settle(&mut runtime);
    assert!(matches!(
        runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-check")
            .unwrap()
            .resolution,
        AskResolution::Declined { .. }
    ));
}

fn proposal_with_five_citations(state: &mut State) {
    demo::home_inbox_cards_fixture(state);
    let ask = state
        .snapshot
        .asks
        .iter_mut()
        .find(|ask| ask.id == "ask-prop-1")
        .expect("the fixture proposal ask");
    let evidence = ask
        .proposal
        .as_mut()
        .expect("the fixture proposal")
        .evidence
        .clone();
    let proposal = ask.proposal.as_mut().expect("the fixture proposal");
    let mut rows = evidence;
    rows.extend([
        CitationView {
            line: "The release gate was still open when the note went out.".into(),
            thread: "monkey-thread".into(),
            at: "10:58".into(),
        },
        CitationView {
            line: "Missed the breaking change in the queue retries.".into(),
            thread: "monkey-thread".into(),
            at: "10:41".into(),
        },
        CitationView {
            line: "Copied last week's note and changed the version numbers.".into(),
            thread: "monkey-thread".into(),
            at: "11:12".into(),
        },
    ]);
    proposal.evidence = rows;
}

#[test]
fn a_home_proposal_card_folds_evidence_to_three_and_opens_from_one_count() {
    let mut runtime = scene((1440.0, 1400.0), proposal_with_five_citations);
    select(&mut runtime, "monkey", "ask-prop-1");
    let text = card_text(&runtime, "proposal-prop-1");
    assert!(text.contains("Wrote Friday's release note by hand"));
    assert!(text.contains("+2 more"), "the rest, said once: {text}");
    assert!(
        !text.contains("Missed the breaking change in the queue retries."),
        "the last citations wait behind the count"
    );
    click(&mut runtime, "proposal-prop-1-more");
    settle(&mut runtime);
    let opened = card_text(&runtime, "proposal-prop-1");
    assert!(opened.contains("Missed the breaking change in the queue retries."));
    assert!(opened.contains("Show less"));
    assert!(!opened.contains("+2 more"));
}

#[test]
fn a_proposal_card_carries_attribution_title_charter_evidence_and_accept_decline() {
    let mut runtime = cards_scene();
    select(&mut runtime, "monkey", "ask-prop-1");
    let card = element(&runtime, "proposal-prop-1");
    assert_eq!(card.fill, theme::ground(), "the card sits on the ground");
    assert_eq!(card.border_color, Some(theme::border()), "bounded by the card outline");
    assert_eq!(card.radius, theme::RADIUS_CARD);

    assert_eq!(
        element(&runtime, "proposal-prop-1-bot").text.as_deref(),
        Some("Monkey"),
        "the root bot is named"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-time").text.as_deref(),
        Some("14:31"),
        "the ask's clock reading"
    );
    assert!(drawn(&runtime, "proposal-prop-1-sigil"), "the bot's house marks it");

    let name = element(&runtime, "proposal-prop-1-name");
    assert_eq!(name.text.as_deref(), Some("Release helper"));
    assert_eq!(name.text_color, Some(theme::text()));
    let style = name.text_style.clone().expect("type");
    assert_eq!((style.size, style.weight), (theme::QUESTION.size, theme::QUESTION.weight));
    assert_eq!((style.size, style.weight), (15.0, 600.0), "the active question is 15 pt semibold");
    assert!(shown(&runtime).contains("Writes the release note from what landed"));
    assert!(shown(&runtime).contains("Wrote Friday's release note by hand from the merge log."));
    assert!(drawn(&runtime, "proposal-prop-1-evidence-0"));
    assert!(drawn(&runtime, "proposal-prop-1-evidence-1"));

    let head = element(&runtime, "proposal-prop-1-head").rect;
    let body = element(&runtime, "proposal-prop-1-body").rect;
    let choices = element(&runtime, "proposal-prop-1-choices");
    assert!(head[1] + head[3] <= body[1] + 0.5, "header above body: {head:?} {body:?}");
    assert!(choices.rect[1] + choices.rect[3] <= body[1] + body[3] + 0.5,
        "choices live inside the card body, not in a separate footer");
    assert_eq!(choices.border_color, None, "the choices have no ruled footer edge");
    let verbs = element(&runtime, "proposal-prop-1-verbs").rect;
    let last = element(&runtime, "proposal-prop-1-evidence-1").rect;
    let gap = verbs[1] - (last[1] + last[3]);
    assert!((8.0..=12.0).contains(&gap), "choices sit 8–12 pt under the context: {gap}");

    let accept = element(&runtime, "proposal-prop-1-accept");
    assert_eq!(accept.role, "button");
    assert!(accept.focusable, "Accept is keyboard reachable");
    assert_eq!(accept.fill, theme::accent(), "Accept is the accent primary");
    assert_eq!(
        element(&runtime, "proposal-prop-1-accept-label").text_color,
        Some(theme::on_accent()),
        "an accent fill carries the white label"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-decline").fill.a,
        0.0,
        "Decline is the quiet secondary"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-decline-label").text_color,
        Some(theme::muted())
    );
    let primaries: Vec<_> = descendants(&runtime, "proposal-prop-1")
        .into_iter()
        .filter(|element| element.role == "button" && element.fill == theme::accent())
        .collect();
    assert_eq!(primaries.len(), 1, "one distinct primary action");

    click(&mut runtime, "proposal-prop-1-accept");
    settle(&mut runtime);
    assert!(!drawn(&runtime, "proposal-prop-1"), "the confirmed decision clears the card");
    assert!(!drawn(&runtime, "proposal-prop-1-accept"));
    assert!(!drawn(&runtime, "proposal-prop-1-decline"));
    assert!(!drawn(&runtime, "proposal-prop-1-charter"), "the settled card collapses its body");
}

#[test]
fn an_option_card_uses_equal_neutral_peer_choices_and_a_quiet_decline() {
    let mut runtime = cards_scene();
    select(&mut runtime, "monkey", "mission-check");
    let card = element(&runtime, "ask-mission-check");
    assert_eq!(card.fill, theme::ground());
    assert_eq!(card.border_color, Some(theme::border()));
    assert_eq!(
        element(&runtime, "ask-mission-check-bot").text.as_deref(),
        Some("Monkey")
    );
    assert_eq!(
        element(&runtime, "ask-mission-check-time").text.as_deref(),
        Some("14:28")
    );
    assert!(drawn(&runtime, "ask-mission-check-sigil"));
    let question = element(&runtime, "ask-mission-check-question");
    assert_eq!(question.text_color, Some(theme::text()));
    let question_style = question.text_style.clone().expect("type");
    assert_eq!((question_style.size, question_style.weight), (15.0, 600.0));
    let detail = element(&runtime, "ask-mission-check-detail");
    assert_eq!(detail.text.as_deref(), Some("checks / release · pnpm test"));
    let detail_style = detail.text_style.clone().expect("context type");
    assert_eq!((detail_style.size, detail_style.weight), (14.0, 400.0),
        "the ask's context reads at body size");
    assert_eq!(detail.text_color, Some(theme::muted()));

    let choices = element(&runtime, "ask-mission-check-choices");
    assert_eq!(choices.border_color, None, "choices are not a ruled footer");
    let options = element(&runtime, "ask-mission-check-options");
    assert!(drawn(&runtime, "ask-mission-check-options"));
    assert_eq!(options.role, "group");
    let gap = options.rect[1] - (detail.rect[1] + detail.rect[3]);
    assert!((8.0..=12.0).contains(&gap), "choices sit 8–12 pt under the question context: {gap}");
    let first = element(&runtime, "ask-mission-check-opt-0");
    assert_eq!(first.role, "button");
    assert!(first.focusable);
    assert_eq!(first.label.as_deref(), Some("Investigate"));
    assert_eq!(first.fill, theme::raised(), "peer choices are neutral, not accent-by-position");
    assert_eq!(first.border_color, None);
    assert_eq!(
        element(&runtime, "ask-mission-check-opt-0-label").text_color,
        Some(theme::text())
    );
    let second = element(&runtime, "ask-mission-check-opt-1");
    assert_eq!(second.label.as_deref(), Some("Leave it"));
    assert_eq!(second.fill, first.fill, "peer choices share one neutral treatment");
    assert_eq!(second.rect[1], first.rect[1], "peer choices share one row");
    assert_eq!(second.rect[3], first.rect[3], "peer choices share one height");
    assert_eq!(second.inset, first.inset, "peer choices share one padding");
    assert_eq!(
        element(&runtime, "ask-mission-check-opt-1-label").text_color,
        Some(theme::text())
    );
    let decline = element(&runtime, "ask-mission-check-decline");
    assert_eq!(decline.role, "button");
    assert_eq!(decline.fill.a, 0.0, "Decline stays a distinct quiet path");
    assert_eq!(decline.rect[1], first.rect[1], "Decline sits beside the choices, not in a footer");
    assert_eq!(
        element(&runtime, "ask-mission-check-decline-label").text_color,
        Some(theme::muted())
    );
    let primaries: Vec<_> = descendants(&runtime, "home-decisions")
        .into_iter()
        .filter(|element| element.role == "button" && element.fill == theme::accent())
        .collect();
    assert!(primaries.is_empty(), "peer choices claim no accent fill: {primaries:?}");

    click(&mut runtime, "ask-mission-check-opt-0");
    settle(&mut runtime);
    assert!(!drawn(&runtime, "ask-mission-check"), "the confirmed decision clears the card");
    assert!(!drawn(&runtime, "ask-mission-check-opt-0"));
    assert!(!drawn(&runtime, "ask-mission-check-decline"));
    assert!(!drawn(&runtime, "home-section-attention"), "Home has no attention section");
    assert!(matches!(
        &runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-check")
            .unwrap()
            .resolution,
        AskResolution::Answered { answer, .. } if answer == "Investigate"
    ));
}

#[test]
fn a_free_text_card_holds_an_inline_field_and_submits_through_the_answer_route() {
    let mut runtime = cards_scene();
    select(&mut runtime, "quality-lead", "mission-free");
    let card = element(&runtime, "ask-mission-free");
    assert_eq!(card.fill, theme::ground());
    assert_eq!(card.border_color, Some(theme::border()));
    assert_eq!(
        element(&runtime, "ask-mission-free-bot").text.as_deref(),
        Some("Performance Reviews Quarterly Insights"),
        "the ask's own bot is attributed"
    );
    assert_eq!(
        element(&runtime, "ask-mission-free-time").text.as_deref(),
        Some("14:24")
    );
    assert!(drawn(&runtime, "ask-mission-free-sigil"));
    let question = element(&runtime, "ask-mission-free-question");
    assert_eq!(question.text.as_deref(), Some("Which retry cap should the redrive hold?"));
    assert_eq!(
        question.text_style.as_ref().map(|style| (style.size, style.weight)),
        Some((15.0, 600.0)),
        "the active question is 15 pt semibold"
    );
    let detail = element(&runtime, "ask-mission-free-detail");
    assert_eq!(detail.text.as_deref(), Some("soak run · 12,000 connections"));
    assert_eq!(detail.text_style.as_ref().map(|style| style.size), Some(14.0),
        "context reads at 14 pt");
    assert_eq!(element(&runtime, "ask-mission-free-choices").border_color, None,
        "the answer field and verbs have no ruled footer");
    let field = element(&runtime, "ask-mission-free-answer");
    assert_eq!(field.role, "textbox");
    assert!(field.focusable, "the inline answer field is keyboard reachable");
    assert_eq!(field.label.as_deref(), Some("Answer this ask"));
    let gap = field.rect[1] - (detail.rect[1] + detail.rect[3]);
    assert!((8.0..=12.0).contains(&gap), "the answer field sits 8–12 pt under the context: {gap}");
    let submit = element(&runtime, "ask-mission-free-submit");
    assert_eq!(submit.role, "button");
    assert_eq!(submit.fill, theme::accent(), "Answer is the one primary action");
    assert_eq!(
        element(&runtime, "ask-mission-free-submit-label").text_color,
        Some(theme::on_accent())
    );
    let decline = element(&runtime, "ask-mission-free-decline");
    assert_eq!(decline.fill.a, 0.0, "Decline stays a distinct quiet path");
    assert_eq!(decline.rect[1], submit.rect[1], "Answer and Decline share one row");
    let primaries: Vec<_> = descendants(&runtime, "ask-mission-free")
        .into_iter()
        .filter(|element| element.role == "button" && element.fill == theme::accent())
        .collect();
    assert_eq!(primaries.len(), 1, "one clear primary action");

    // A blank submit sends nothing and leaves the ask open.
    click(&mut runtime, "ask-mission-free-submit");
    settle(&mut runtime);
    assert!(drawn(&runtime, "ask-mission-free-answer"));
    assert!(!drawn(&runtime, "ask-mission-free-resolution"));

    // Type into the field and press Enter: the card answers in place.
    assert!(tab_to(&mut runtime, "ask-mission-free-answer"), "Tab reaches the field");
    let focused = runtime
        .elements()
        .into_iter()
        .find(|element| element.focused)
        .expect("a focused field");
    assert!(focused.focus_visible);
    type_text(&mut runtime, "Hold it at three");
    press(&mut runtime, Key::Enter);
    settle(&mut runtime);
    assert!(!drawn(&runtime, "ask-mission-free"), "the confirmed answer clears the card");
    assert!(!drawn(&runtime, "ask-mission-free-answer"));
    assert!(!drawn(&runtime, "ask-mission-free-submit"));
    assert!(matches!(
        &runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-free")
            .unwrap()
            .resolution,
        AskResolution::Answered { answer, .. } if answer == "Hold it at three"
    ));
}

#[test]
fn a_declined_ask_collapses_to_a_muted_settled_card_with_no_controls() {
    let mut runtime = cards_scene();
    select(&mut runtime, "quality-lead", "mission-free");
    click(&mut runtime, "ask-mission-free-decline");
    settle(&mut runtime);
    assert!(!drawn(&runtime, "ask-mission-free"), "the confirmed decline clears the card");
    assert!(matches!(
        runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-free")
            .unwrap()
            .resolution,
        AskResolution::Declined { .. }
    ));
    assert!(!drawn(&runtime, "ask-mission-free-answer"));
    assert!(!drawn(&runtime, "ask-mission-free-submit"));
    assert!(!drawn(&runtime, "ask-mission-free-decline"));
}

#[test]
fn a_decided_card_is_muted_compact_and_not_clickable() {
    let mut runtime = cards_scene();
    click(&mut runtime, "home-history-toggle");
    let card = element(&runtime, "ask-mission-decided");
    assert_eq!(card.fill, theme::ground());
    assert_eq!(card.border_color, Some(theme::border()));
    assert!(!card.focusable && card.role != "button");
    assert_eq!(
        element(&runtime, "ask-mission-decided-bot").text.as_deref(),
        Some("Jo")
    );
    assert_eq!(
        element(&runtime, "ask-mission-decided-time").text.as_deref(),
        Some("14:12")
    );
    assert!(drawn(&runtime, "ask-mission-decided-sigil"));
    assert_eq!(
        element(&runtime, "ask-mission-decided-question").text_color,
        Some(theme::muted())
    );
    let record = element(&runtime, "ask-mission-decided-resolution");
    assert_eq!(record.text.as_deref(), Some("“Leave it” · 14:14"));
    assert_eq!(record.text_color, Some(theme::muted()));
    assert_ne!(record.text_color, Some(theme::danger()));
    assert!(!drawn(&runtime, "ask-mission-decided-opt-0"));
    assert!(!drawn(&runtime, "ask-mission-decided-choices"));
    assert!(
        descendants(&runtime, "ask-mission-decided")
            .iter()
            .all(|element| !element.focusable && element.role != "button"),
        "the settled card carries no focusable controls"
    );

    runtime.update(|state, tx| {
        let ask = state
            .snapshot
            .asks
            .iter_mut()
            .find(|ask| ask.id == "mission-decided")
            .expect("the fixture ask");
        ask.resolution = AskResolution::Declined {
            at: "14:16".into(),
        };
        tx.instant();
    });
    runtime.frame(0.0);
    let record = element(&runtime, "ask-mission-decided-resolution");
    assert_eq!(record.text.as_deref(), Some("Declined · 14:16"));
    assert_eq!(record.text_color, Some(theme::muted()));
    assert_ne!(record.text_color, Some(theme::danger()));
    assert!(
        descendants(&runtime, "ask-mission-decided")
            .iter()
            .all(|element| !element.focusable && element.role != "button")
    );
}

#[test]
fn every_card_action_is_keyboard_reachable_with_visible_focus_and_enter_or_space() {
    let mut runtime = cards_scene();
    select(&mut runtime, "monkey", "mission-check");
    assert!(tab_to(&mut runtime, "ask-mission-check-opt-0"), "Tab reaches the first option");
    let focused = element(&runtime, "ask-mission-check-opt-0");
    assert!(focused.focused && focused.focus_visible, "visible focus mark");
    press(&mut runtime, Key::Enter);
    settle(&mut runtime);
    assert!(matches!(
        &runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-check")
            .unwrap()
            .resolution,
        AskResolution::Answered { answer, .. } if answer == "Investigate"
    ));

    // Shift-Tab moves back through the card's controls, and Space activates the secondary.
    let mut runtime = cards_scene();
    select(&mut runtime, "monkey", "mission-check");
    assert!(tab_to(&mut runtime, "ask-mission-check-opt-1"));
    assert!(tab_to(&mut runtime, "ask-mission-check-decline"));
    tab(
        &mut runtime,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    let focused = runtime
        .elements()
        .into_iter()
        .find(|element| element.focused && !element.exiting)
        .expect("a focused control");
    assert_eq!(
        focused.key.as_deref(),
        Some("ask-mission-check-opt-1"),
        "Shift-Tab steps back to the previous option"
    );
    press(&mut runtime, Key::Text(" ".into()));
    settle(&mut runtime);
    assert!(matches!(
        &runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-check")
            .unwrap()
            .resolution,
        AskResolution::Answered { answer, .. } if answer == "Leave it"
    ));

    // The proposal's Accept is reachable and answers from the keyboard too.
    let mut runtime = cards_scene();
    select(&mut runtime, "monkey", "ask-prop-1");
    assert!(tab_to(&mut runtime, "proposal-prop-1-accept"));
    assert!(element(&runtime, "proposal-prop-1-accept").focus_visible);
    press(&mut runtime, Key::Enter);
    settle(&mut runtime);
    assert!(!drawn(&runtime, "proposal-prop-1"));
    assert_eq!(runtime.state.snapshot.asks.iter().find(|ask| ask.id == "ask-prop-1")
        .and_then(|ask| ask.proposal.as_ref()).map(|proposal| proposal.state),
        Some(ProposalState::Accepted));
}

#[test]
fn card_actions_wire_to_the_answer_route_and_preserve_the_daemons_refusal() {
    let fake = Arc::new(Fake::new());
    let refusal = "the daemon did not record that answer: POST /asks/mission-check/answer: connection reset";
    *fake.failure.lock().unwrap() = Some(refusal.to_string());
    let mut runtime = wired_scene(&fake);
    select(&mut runtime, "monkey", "mission-check");

    click(&mut runtime, "ask-mission-check-opt-0");
    assert_eq!(element(&runtime, "ask-mission-check-pending").text.as_deref(), Some("Sending decision…"));
    assert!(!drawn(&runtime, "ask-mission-check-resolution"), "an unconfirmed answer is not shown as recorded");
    runtime.update(|state, _| state.answer_ask("mission-check", "Investigate"));
    pump(&mut runtime, |state| {
        state.error.as_deref() == Some(refusal)
            && state.ask_failures.get("mission-check").map(String::as_str) == Some(refusal)
    });
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        [("mission-check".to_string(), Some("Investigate".to_string()), false)],
        "an option answers with its own words through the answer route"
    );
    assert_eq!(
        runtime
            .state
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.id == "mission-check")
            .unwrap()
            .resolution,
        AskResolution::Open,
        "the refused decision was never recorded, so the ask stays open"
    );
    let inline = element(&runtime, "home-ask-mission-check-error");
    assert_eq!(inline.text.as_deref(), Some(refusal), "the daemon's own words stay");
    assert_eq!(inline.text_color, Some(theme::danger()));
    assert!(!drawn(&runtime, "header-error"), "the refusal is said once, under its card");
    assert!(drawn(&runtime, "ask-mission-check-opt-0"), "the options remain to retry");
    assert!(!drawn(&runtime, "ask-mission-check-resolution"));

    click(&mut runtime, "home-ask-mission-check-dismiss");
    settle(&mut runtime);
    assert!(!drawn(&runtime, "home-ask-mission-check-error"));
    assert!(runtime.state.error.is_none());
    assert!(runtime.state.ask_failures.is_empty());

    *fake.failure.lock().unwrap() = None;
    click(&mut runtime, "ask-mission-check-opt-0");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("mission-check"));
    assert_eq!(fake.answers.lock().unwrap().len(), 2, "a retry goes through the same route");
    assert!(!drawn(&runtime, "ask-mission-check"));
}

#[test]
fn proposal_decline_and_free_text_submit_wire_to_the_answer_route() {
    let fake = Arc::new(Fake::new());
    let mut runtime = wired_scene(&fake);
    select(&mut runtime, "monkey", "ask-prop-1");
    click(&mut runtime, "proposal-prop-1-decline");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("ask-prop-1"));
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        [("ask-prop-1".to_string(), None, true)],
        "Decline is the route's decline, not a word the window invents"
    );
    assert!(!drawn(&runtime, "proposal-prop-1"));

    select(&mut runtime, "quality-lead", "mission-free");
    runtime.click("ask-mission-free-answer");
    runtime.frame(0.0);
    type_text(&mut runtime, "Hold it at three");
    press(&mut runtime, Key::Enter);
    pump(&mut runtime, |state| state.cleared_home_asks.contains("mission-free"));
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        [
            ("ask-prop-1".to_string(), None, true),
            (
                "mission-free".to_string(),
                Some("Hold it at three".to_string()),
                false
            )
        ],
        "the inline field submits its typed words through the answer route"
    );
    assert!(!drawn(&runtime, "ask-mission-free"));
}

#[test]
fn a_decided_card_folds_instead_of_jumping_the_page() {
    let mut runtime = cards_scene();
    select(&mut runtime, "monkey", "mission-check");
    settle(&mut runtime);
    // First load: the cards land at their full height; no entry animation replays over the
    // first moments of the scene.
    let initial_card = element(&runtime, "home-inbox-item-mission-check").rect;
    let initial_next = element(&runtime, "home-inbox-item-ask-prop-1").rect[1];
    let initial_active = element(&runtime, "home-inbox-item-mission-free").rect[1];
    for _ in 0..6 {
        runtime.frame(1.0 / 60.0);
    }
    assert_eq!(
        element(&runtime, "home-inbox-item-mission-check").rect,
        initial_card,
        "cards appearing on first load do not animate in"
    );

    // Press the option without `Runtime::click`'s internal settle/frame skip so the first
    // animation frame after the press is measured.
    let target = element(&runtime, "ask-mission-check-opt-0").rect;
    let (x, y) = (target[0] + target[2] / 2.0, target[1] + target[3] / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    let mut card_tops = Vec::new();
    let mut card_heights = Vec::new();
    let mut next_tops = Vec::new();
    let mut active_tops = Vec::new();
    for _ in 0..70 {
        runtime.frame(1.0 / 60.0);
        let card = runtime.elements().into_iter()
            .find(|element| element.key.as_deref() == Some("home-inbox-item-mission-check"))
            .map(|element| element.rect);
        card_tops.push(card.map_or(initial_card[1], |rect| rect[1]));
        card_heights.push(card.map_or(0.0, |rect| rect[3]));
        next_tops.push(element(&runtime, "home-inbox-item-ask-prop-1").rect[1]);
        active_tops.push(element(&runtime, "home-inbox-item-mission-free").rect[1]);
    }
    let final_next = *next_tops.last().expect("frames");
    let final_active = *active_tops.last().expect("frames");
    let total_drop = initial_next - final_next;
    assert!(total_drop > 8.0, "the decided card did take less room: {total_drop}");
    assert!(
        (initial_active - final_active - total_drop).abs() < 1.0,
        "the following inbox rows move with the card: {} vs {total_drop}",
        initial_active - final_active
    );
    let mut previous_next = initial_next;
    let mut previous_active = initial_active;
    let mut next_in_between = false;
    let mut active_in_between = false;
    for (step, ((next, active), height)) in next_tops
        .iter()
        .zip(active_tops.iter())
        .zip(card_heights.iter())
        .enumerate()
    {
        let delta = previous_next - *next;
        assert!(
            delta <= total_drop * 0.25 + 1.0,
            "frame {step} jumped {delta} of {total_drop} (height {height})"
        );
        assert!(delta >= -0.5, "the page below never moves back down: frame {step} {delta}");
        let active_delta = previous_active - *active;
        assert!(
            active_delta <= total_drop * 0.25 + 1.0,
            "frame {step} jumped the following inbox row {active_delta} of {total_drop}"
        );
        assert!(
            active_delta >= -0.5,
            "the following inbox row never moves back down: frame {step} {active_delta}"
        );
        if *next < initial_next - 0.5 && *next > final_next + 0.5 {
            next_in_between = true;
        }
        if *active < initial_active - 0.5 && *active > final_active + 0.5 {
            active_in_between = true;
        }
        previous_next = *next;
        previous_active = *active;
    }
    assert!(next_in_between, "the next card glided through intermediate heights");
    assert!(active_in_between, "the following inbox row glided through intermediate heights");
    let mut previous_top = initial_card[1];
    for (step, top) in card_tops.iter().enumerate() {
        let delta = previous_top - *top;
        assert!(
            delta <= total_drop * 0.25 + 1.0,
            "card top jumped at frame {step}: {delta} of {total_drop} ({card_tops:?})"
        );
        assert!(delta >= -0.5, "the card top never moves back down: frame {step} {delta}");
        previous_top = *top;
    }
    assert!(
        card_heights.last().is_some_and(|height| *height < initial_card[3] - 8.0),
        "the settled card is shorter: {:?} -> {:?}",
        initial_card[3],
        card_heights.last()
    );
    assert!(
        card_heights
            .windows(2)
            .any(|pair| pair[1] < pair[0] - 0.1 && pair[1] > pair[0] - total_drop),
        "the card height itself glides: {card_heights:?}"
    );
}
