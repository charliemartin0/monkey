//! The visual-fidelity layer's own checks: the treatments the private references justified,
//! asserted on the real view at 1x. No new feature and no daemon: every fixture is the demo
//! snapshot, and each assertion is a property the view draws into the element tree.

use std::sync::Arc;

use monkey::{demo, state::{Link, State}, theme, view::view};
use rune::{Env, ElementInfo, Key, KeyEvent, Mods, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    state.landing_history_open = true;
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..40 {
        runtime.frame(0.1);
    }
}

fn element(runtime: &Runtime<State>, key: &str) -> ElementInfo {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

const ASK: &str = "ask-15f4503e91d50e6e";

#[test]
fn an_open_ask_gives_each_decision_its_own_line_and_its_text_ink() {
    let runtime = scene((1080.0, 720.0), demo::ask_scene);
    let options = element(&runtime, &format!("{ASK}-options"));
    let words = ["Approve", "Approve bash for this session", "Deny"];
    let mut previous = element(&runtime, &format!("{ASK}-opt-0"));
    assert_eq!(previous.role, "button");
    assert!(previous.focusable, "a decision is a control");
    assert_eq!(previous.rect[2], options.rect[2], "an option takes the ask's width");
    for (index, word) in words.iter().enumerate() {
        let option = element(&runtime, &format!("{ASK}-opt-{index}"));
        assert_eq!(option.label.as_deref(), Some(*word), "the accessible name is its words");
        if index > 0 {
            assert!(previous.rect[1] + previous.rect[3] <= option.rect[1] + 0.5,
                "option {index} sits under the one before it: {:?} then {:?}", previous.rect, option.rect);
        }
        let label = element(&runtime, &format!("{ASK}-opt-{index}-label"));
        assert_eq!(label.text_color, Some(theme::text()),
            "the decision's own word carries the window's text ink");
        assert_eq!(label.text.as_deref(), Some(*word));
        previous = option;
    }

    let last = previous.rect;
    let composer = element(&runtime, "composer-field").rect;
    assert!(composer[1] - (last[1] + last[3]) >= 24.0,
        "an open ask keeps {:.1}pt above the composer", composer[1] - (last[1] + last[3]));
}

fn a_long_choice_ask(state: &mut State) {
    demo::ask_scene(state);
    let ask = state.snapshot.asks.iter_mut()
        .find(|ask| ask.id == "15f4503e91d50e6e")
        .expect("the fixture ask");
    ask.options = vec![
        "Approve bash for this session and remember it for the rest of the project week, including every command that starts with the same prefix".to_string(),
        "Deny".to_string(),
    ];
}

#[test]
fn a_long_decision_wraps_at_a_narrow_window_and_answers_from_the_keyboard() {
    let mut runtime = scene((600.0, 720.0), a_long_choice_ask);
    let choice = "Approve bash for this session and remember it for the rest of the project week, including every command that starts with the same prefix";
    let row = element(&runtime, &format!("{ASK}-opt-0"));
    let label = element(&runtime, &format!("{ASK}-opt-0-label"));
    assert_eq!(label.text.as_deref(), Some(choice));
    assert!(label.wrap, "a long decision wraps rather than clipping");
    assert!(!label.text_cut, "and none of it is cut away");
    assert!(label.rect[3] > 22.0, "the choice takes more than one line: {:?}", label.rect);
    assert!(label.rect[0] + label.rect[2] <= row.rect[0] + row.rect[2] + 0.5,
        "it stays inside the row: {:?} in {:?}", label.rect, row.rect);
    assert!(row.rect[3] > 26.0, "the row grows with it: {:?}", row.rect);

    let mut reached = false;
    for _ in 0..25 {
        runtime.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        runtime.frame(0.0);
        let focused = runtime.elements().into_iter()
            .find(|element| !element.exiting && element.focused)
            .and_then(|element| element.key);
        if focused.as_deref() == Some(&format!("{ASK}-opt-0")) {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the wrapped choice");
    runtime.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    settle(&mut runtime);
    let ask = runtime.state.snapshot.asks.iter()
        .find(|ask| ask.id == "15f4503e91d50e6e")
        .expect("the fixture ask");
    match &ask.resolution {
        monkey::state::AskResolution::Answered { answer, .. } => assert_eq!(answer, choice),
        monkey::state::AskResolution::Open => panic!("the keyboard answer did not land"),
        monkey::state::AskResolution::Declined { .. } => panic!("the keyboard answer was declined"),
    }
}

#[test]
fn an_answered_ask_keeps_its_muted_record() {
    let runtime = scene((1080.0, 720.0), demo::answered_scene);
    let resolution = element(&runtime, &format!("{ASK}-resolution"));
    assert_eq!(resolution.text_color, Some(theme::muted()),
        "a decided ask is memory, not a call to act");
    assert!(runtime.elements().iter().all(|element| element.exiting
        || element.key.as_deref() != Some(&format!("{ASK}-options"))),
        "the options are gone once the ask is answered");
}

#[test]
fn the_composer_keeps_its_accessible_name_and_text_ink() {
    let runtime = scene((1080.0, 720.0), demo::bot_conversation_closed_scene);
    let draft = element(&runtime, "draft");
    assert_eq!(draft.label.as_deref(), Some("Message the captain"),
        "the field's accessible name survives the visible placeholder");
    assert_eq!(draft.text_color, Some(theme::text()),
        "what the person types is text ink, like every other word in the window");
}

#[test]
fn the_palette_floats_one_step_above_the_page() {
    let mut runtime = scene((1080.0, 720.0), |state| state.open_palette());
    let palette = element(&runtime, "palette");
    assert_eq!(palette.fill, theme::popover(), "the floating layer sits on the popover step");
    assert!(palette.border_color.is_some(), "and is outlined");
    let query = element(&runtime, "palette-query");
    assert_eq!(query.label.as_deref(), Some("Command palette"));
    assert_eq!(query.text_color, Some(theme::text()));
    let selected = element(&runtime, "palette-item-0");
    assert_eq!(selected.fill, theme::selected(), "the selection steps up from the card");
    runtime.state.close_palette();
}

#[test]
fn a_live_dispatch_reads_at_the_answers_weight() {
    let runtime = scene((1080.0, 720.0), demo::dispatch_progress_fixture_scene);
    let state_word = element(&runtime, "live-dispatch-dispatch-live-state");
    assert_eq!(state_word.text_color, Some(theme::text()),
        "the live state word is as loud as the mark beside the attribution");
    let streamed = element(&runtime, "live-dispatch-dispatch-live-text");
    assert_eq!(streamed.text_color, Some(theme::text()), "words being said are text ink");
    let thinking = element(&runtime, "live-dispatch-dispatch-live-thinking-caption");
    assert_eq!(thinking.text_color, Some(theme::muted()), "collapsed thinking stays a quiet pre-answer hint");
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || element.key.as_deref() != Some("live-dispatch-dispatch-live-thinking-text")),
        "the thought text waits until the person expands it"
    );
}

#[test]
fn a_settled_dispatch_keeps_its_quiet_state_word() {
    let runtime = scene((1080.0, 720.0), demo::dispatch_settled_scene);
    let state_word = runtime.elements().into_iter()
        .find(|element| !element.exiting
            && element.key.as_deref().is_some_and(|key| key.ends_with("-state"))
            && element.text.as_deref() == Some("settled"))
        .expect("the record carries its state");
    assert_eq!(state_word.text_color, Some(theme::muted()),
        "a record that has settled does not keep the live ink");
}

#[test]
fn every_list_row_keeps_its_leading_words() {
    let mut runtime = scene((1080.0, 720.0), |state| {
        state.rail_open = true;
        state.expanded = vec!["quality-lead".to_string()];
    });
    let filing = element(&runtime, "issue-01m9brk0001-title");
    assert!(filing.truncate && !filing.wrap, "a filing cuts at the tail, one line");
    let name = element(&runtime, "bot-quality-lead-name");
    assert!(name.truncate && !name.wrap, "a bot's name is one line in the rail");
    assert!(name.rect[3] <= 20.0, "and its row does not grow: {:?}", name.rect);

    click(&mut runtime, "titlebar-issues");
    let pane_title = element(&runtime, "issues-row-01m9brk0001-title");
    assert!(pane_title.truncate && !pane_title.wrap, "the pane's rows cut at the tail too");

    let mut dashboard = scene((1080.0, 720.0), demo::home_mission_fixture_scene);
    settle(&mut dashboard);
    let meta = element(&dashboard, "home-completed-fixture-done-7f3a-meta");
    assert!(meta.truncate && !meta.wrap, "a completed issue's attribution stays one line");
    let title = element(&dashboard, "home-completed-fixture-done-7f3a-title");
    assert!(title.wrap && !title.truncate, "a completed issue's title wraps rather than cuts");
}

#[test]
fn a_citation_source_cuts_at_the_tail() {
    let runtime = scene((1080.0, 720.0), demo::proposal_scene);
    let source = runtime.elements().into_iter()
        .find(|element| !element.exiting
            && element.key.as_deref().is_some_and(|key| key.ends_with("-source")))
        .expect("a citation names its source");
    assert!(source.truncate && !source.wrap);
}

#[test]
fn a_filing_mark_is_a_step_larger_and_the_status_pill_carries_a_caret() {
    let mut runtime = scene((1080.0, 720.0), demo::bot_conversation_closed_scene);
    click(&mut runtime, "titlebar-bots");
    click(&mut runtime, "bot-quality-lead-caret");
    let rail = element(&runtime, "issue-01m9brk0001-status");
    assert_eq!([rail.rect[2], rail.rect[3]], [12.0, 12.0], "a rail glyph is 12pt");

    click(&mut runtime, "titlebar-issues");
    let pane = element(&runtime, "issues-row-01m9brk0001-status");
    assert_eq!([pane.rect[2], pane.rect[3]], [12.0, 12.0], "and so is the pane's");

    click(&mut runtime, "issues-row-01m9brk0001");
    let pill = element(&runtime, "issues-detail-status");
    assert_eq!(pill.label.as_deref(), Some("Change status, In progress"));
    assert_eq!(pill.expanded, Some(false));
    let caret = element(&runtime, "issues-detail-status-caret");
    assert_eq!([caret.rect[2], caret.rect[3]], [12.0, 12.0], "the pill carries the caret");
}

#[test]
fn composer_box_uses_the_raised_step_ring_and_quiet_control_row() {
    let runtime = scene((1080.0, 720.0), demo::composer_empty_fixture);
    let field = element(&runtime, "composer-field");
    assert_eq!(field.fill, theme::raised(), "the composer sits on the raised step");
    assert_eq!(field.radius, theme::RADIUS_COMPOSER, "the box takes the 12pt corner");
    assert_eq!(field.border_color, Some(theme::line()), "resting hairline is white .09");
    assert!(field.rect[2] <= theme::MEASURE + 0.5, "the box keeps the reading measure");
    assert_eq!(element(&runtime, "composer-attach").role, "button");
    assert_eq!(element(&runtime, "composer-attach-label").text.as_deref(), Some("Attach"));
    let send = element(&runtime, "send");
    assert_eq!(send.role, "button");
    assert!(send.focusable, "Send is in the keyboard order");
    assert_ne!(send.fill, theme::accent(), "nothing to send leaves Send unfilled");
    assert_eq!(element(&runtime, "send-label").text_color, Some(theme::muted()));
    let draft = element(&runtime, "draft");
    assert_eq!(draft.label.as_deref(), Some("Message the captain"));
    assert_eq!(draft.text_color, Some(theme::text()));
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || element.key.as_deref().is_none_or(|key| !key.contains("stop"))),
        "no stop control is drawn while no stop route exists"
    );
    assert!(runtime.elements().iter().all(|element| element.exiting
        || element.key.as_deref() != Some("composer-meta-project")));
    assert!(runtime.elements().iter().all(|element| element.exiting
        || element.key.as_deref() != Some("composer-meta")));
}

#[test]
fn pending_chips_and_reply_bar_grow_upward_without_moving_the_composer_box() {
    let empty = scene((1080.0, 720.0), demo::composer_empty_fixture);
    let plain = element(&empty, "composer-field");
    let pending = scene((1080.0, 720.0), demo::composer_pending_fixture);
    let boxed = element(&pending, "composer-field");
    assert_eq!(boxed.rect[0], plain.rect[0], "the box keeps its left edge");
    assert_eq!(boxed.rect[2], plain.rect[2], "and its width");
    assert_eq!(boxed.rect[3], plain.rect[3], "and its height");
    assert_eq!(boxed.rect[1], plain.rect[1], "chips sit above it without shifting it");
    assert_eq!(element(&pending, "send").fill, theme::accent());
    assert!(element(&pending, "composer-reply-bar").rect[1] + element(&pending, "composer-reply-bar").rect[3]
        <= element(&pending, "composer-attachments").rect[1] + 0.5);
    assert!(element(&pending, "composer-attachments").rect[1] + element(&pending, "composer-attachments").rect[3]
        <= boxed.rect[1] + 0.5);
}

#[test]
fn focused_composer_border_and_send_fill_change_without_moving_the_box() {
    let mut runtime = scene((1080.0, 720.0), demo::composer_draft_fixture);
    let resting = element(&runtime, "composer-field");
    let send_before = element(&runtime, "send").rect;
    click(&mut runtime, "draft");
    let focused = element(&runtime, "composer-field");
    assert_eq!(focused.rect, resting.rect, "focus paints the edge, it never moves the box");
    assert_eq!(focused.border_color, Some(theme::border()), "focus-within steps the hairline to .14");
    assert_eq!(element(&runtime, "send").fill, theme::accent(), "typed text earns the accent fill");
    assert_eq!(
        element(&runtime, "send-label").text_color,
        Some(theme::on_accent()),
        "the label on accent is white, never text ink"
    );
    assert_eq!(element(&runtime, "send").rect, send_before, "enabling Send never moves it");
}

#[test]
fn composer_metadata_reads_only_real_fields_and_keeps_the_live_line_exact() {
    let runtime = scene((1080.0, 720.0), demo::composer_metadata_fixture);
    assert!(element(&runtime, "composer-metadata").rect[3] > 0.0);
    let bot = element(&runtime, "composer-meta-bot");
    assert_eq!(bot.text.as_deref(), Some("Monkey"));
    assert_eq!(bot.text_color, Some(theme::muted_2()));
    let engine = element(&runtime, "composer-meta-engine");
    assert_eq!(engine.text.as_deref(), Some("omp"));
    assert_eq!(engine.text_color, Some(theme::muted_2()));
    let model = element(&runtime, "composer-meta-model");
    assert_eq!(model.text.as_deref(), Some("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"));
    assert_eq!(model.text_color, Some(theme::muted_2()));
    let live = element(&runtime, "composer-meta");
    assert_eq!(live.text.as_deref(), Some("Context 38% · 2 queued"));
    assert_eq!(live.text_color, Some(theme::muted_2()));
    assert!(runtime.elements().iter().all(|element| element.exiting
        || element.key.as_deref() != Some("composer-meta-project")));

    let running = scene((1080.0, 720.0), demo::composer_running_fixture);
    let project = element(&running, "composer-meta-project-label");
    assert_eq!(project.text.as_deref(), Some("Aleksandra Wiśniewska-Kowalczyk"));
    assert_eq!(project.text_color, Some(theme::muted_2()));
    assert_eq!(element(&running, "composer-meta").text.as_deref(), Some("Context 94% · 3 queued"));
    assert!(element(&running, "composer-no-steer").rect[3] > 0.0);
    assert_ne!(element(&running, "send").fill, theme::accent(), "a turn this engine cannot steer stays disabled");
}

fn composer_without_real_metadata(state: &mut State) {
    demo::composer_empty_fixture(state);
    state.snapshot.bots.clear();
    state.snapshot.captains.clear();
    state.snapshot.home = Default::default();
    state.engine = Default::default();
}

#[test]
fn composer_metadata_row_is_omitted_when_nothing_real_is_present() {
    let runtime = scene((1080.0, 720.0), composer_without_real_metadata);
    assert!(element(&runtime, "composer-field").rect[3] > 0.0);
    assert!(runtime.elements().iter().all(|element| element.exiting
        || !matches!(
            element.key.as_deref(),
            Some("composer-metadata" | "composer-meta" | "composer-meta-bot" | "composer-meta-model")
        )));
}

#[test]
fn suggestion_and_palette_popovers_carry_real_descriptions_and_elevation_tokens() {
    let slash = scene((1080.0, 720.0), demo::slash_suggestions_keyboard_scene);
    let popover = element(&slash, "composer-suggestions");
    assert_eq!(popover.fill, theme::popover());
    assert_eq!(popover.border_color, Some(theme::border()));
    assert_eq!(popover.radius, theme::RADIUS_CARD);
    let hint = element(&slash, "slash-suggestion-0-hint");
    assert_eq!(hint.text.as_deref(), Some("send a dispatch to this bot"));
    assert_eq!(hint.text_color, Some(theme::muted_2()));
    assert_eq!(element(&slash, "slash-suggestion-1").fill, theme::selected());
    assert_eq!(element(&slash, "slash-suggestion-1-mark").fill, theme::accent());
    assert!(slash.elements().iter().all(|element| element.exiting
        || element.key.as_deref().is_none_or(|key| !key.contains("chevron"))));

    let mention = scene((1080.0, 720.0), demo::mention_suggestions_keyboard_scene);
    let detail = element(&mention, "mention-suggestion-2-detail");
    assert_eq!(detail.text.as_deref(), Some("specialist bot · Aleksandra Wiśniewska-Kowalczyk"));
    assert_eq!(detail.text_color, Some(theme::muted_2()));
    assert_eq!(element(&mention, "mention-suggestion-0-detail").text.as_deref(), Some("root bot"));
    assert_eq!(element(&mention, "mention-suggestion-2").fill, theme::selected());

    let palette = scene((1080.0, 720.0), demo::palette_scene);
    let card = element(&palette, "palette");
    assert_eq!(card.fill, theme::popover());
    assert_eq!(card.border_color, Some(theme::border()));
    assert_eq!(card.radius, theme::RADIUS_COMPOSER, "the palette is a modal on the composer's 12 step");
    assert_eq!(card.rect[2], 720.0, "the palette is the 720-point modal");
    let layer = element(&palette, "palette-layer");
    assert_eq!(layer.fill, theme::overlay(), "over the 65% black backdrop");
    let description = element(&palette, "palette-item-0-description");
    assert_eq!(description.text.as_deref(), Some("Choose the engine and review setup"));
    assert_eq!(description.text_color, Some(theme::muted_2()));
    assert_eq!(element(&palette, "palette-item-2").fill, theme::selected());
    assert!(palette.elements().iter().all(|element| element.exiting
        || element.key.as_deref().is_none_or(|key| !key.contains("chevron"))));
}

#[test]
fn the_plan_keeps_its_floor_clear() {
    let runtime = scene((1080.0, 720.0), |state| {
        demo::thread_scene(state);
        state.plan_open = true;
    });
    assert!(runtime.elements().iter().all(|element| element.exiting
        || !matches!(element.key.as_deref(), Some("plan" | "plan-lines"))));
    assert!(element(&runtime, "thread-column").rect[2] > 0.0);
}
