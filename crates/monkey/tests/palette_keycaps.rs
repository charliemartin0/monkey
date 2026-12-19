//! Wave 2c: the 720-point command-palette modal, the shared keycap badge, the titlebar
//! palette trigger and the Settings → Shortcuts table built from the one bound inventory.

use std::sync::Arc;

use monkey::state::{Link, Page, PropertyKind, State};
use monkey::view::view;
use monkey::{demo, shortcuts, theme};
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

fn scene(size: (f32, f32), setup: fn(&mut State)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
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
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
    runtime
        .elements()
        .into_iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn plain(key: Key) -> KeyEvent {
    KeyEvent { key, mods: Mods::default() }
}

fn press(runtime: &mut Runtime<State>, event: KeyEvent) {
    runtime.key(event);
    runtime.frame(0.0);
    settle(runtime);
}

fn chord(letter: char) -> KeyEvent {
    KeyEvent {
        key: Key::Command(letter),
        mods: Mods { cmd: true, ctrl: true, ..Mods::default() },
    }
}

fn letter(letter: &str) -> KeyEvent {
    KeyEvent { key: Key::Text(letter.to_string()), mods: Mods::default() }
}

/// The event for one listed key combo, read from the Settings row itself. A row with a combo
/// this map does not know fails the binding test instead of passing silently.
fn event_for(keys: &[&str]) -> KeyEvent {
    match keys {
        ["Ctrl", "K"] => chord('k'),
        ["S"] => letter("s"),
        ["P"] => letter("p"),
        ["A"] => letter("a"),
        ["L"] => letter("l"),
        ["↑"] => plain(Key::Up),
        ["↓"] => plain(Key::Down),
        ["Enter"] => plain(Key::Enter),
        ["Esc"] => plain(Key::Escape),
        other => panic!("Settings lists a shortcut with no bound event mapping: {other:?}"),
    }
}

fn assert_keycap(runtime: &Runtime<State>, key: &str, label: &str) {
    let badge = element(runtime, key);
    assert_eq!(badge.rect[3], theme::KEYCAP_HEIGHT, "{key} is one keycap tall");
    assert!(badge.rect[2] >= theme::KEYCAP_HEIGHT, "{key} is at least square: {:?}", badge.rect);
    assert_eq!(badge.fill, theme::keycap_fill(), "{key} sits on the raised keycap step");
    assert_eq!(badge.border_color, Some(theme::border()), "{key} carries the hairline border");
    assert_eq!(badge.radius, theme::KEYCAP_RADIUS, "{key} uses the small radius");
    let ink = element(runtime, &format!("{key}-label"));
    assert_eq!(ink.text.as_deref(), Some(label), "{key} reads its key");
    assert_eq!(ink.text_color, Some(theme::text()), "{key} label uses text ink");
    let style = ink.text_style.expect("keycap label style");
    assert_eq!(style.size, 11.0);
    assert_eq!(style.weight, 500.0);
    assert_eq!(style.tracking, 0.2);
}

#[test]
fn the_palette_is_a_centred_720_modal_with_grouped_sections_and_a_real_keycap_footer() {
    let runtime = scene((1440.0, 900.0), demo::palette_scene);
    let layer = element(&runtime, "palette-layer");
    assert_eq!(layer.rect, [0.0, 0.0, 1440.0, 900.0], "the backdrop covers the window");
    assert_eq!(layer.fill, theme::overlay(), "the backdrop is the measured black 65%");
    let card = element(&runtime, "palette");
    assert_eq!(card.rect[2], 720.0, "the palette is 720 points wide");
    assert!((card.rect[0] - 360.0).abs() < 0.6, "horizontally centred: {:?}", card.rect);
    let centre = card.rect[1] + card.rect[3] / 2.0;
    assert!((centre - 450.0).abs() < 0.6, "vertically centred: {:?}", card.rect);
    assert_eq!(card.fill, theme::popover(), "the floating palette sits on the popover step");
    assert_eq!(card.border_color, Some(theme::border()), "hairline .14 outline");
    assert_eq!(card.radius, theme::RADIUS_COMPOSER, "radius 12");
    let query = element(&runtime, "palette-query");
    assert_eq!(query.label.as_deref(), Some("Command palette"));
    assert_eq!(query.text_color, Some(theme::text()));
    assert!(query.rect[3] >= 44.0, "the query row has comfortable padding: {:?}", query.rect);
    assert!(query.focused, "typing filters at once");

    for (key, label, ink) in [
        ("palette-group-commands-label", "Commands", theme::muted()),
        ("palette-group-bots-label", "Bots", theme::muted()),
        ("palette-group-projects-label", "Projects", theme::muted()),
    ] {
        let section = element(&runtime, key);
        assert_eq!(section.text.as_deref(), Some(label));
        assert_eq!(section.text_color, Some(ink), "quiet muted section labels");
    }
    let commands = element(&runtime, "palette-group-commands-label").rect[1];
    let bots = element(&runtime, "palette-group-bots-label").rect[1];
    let projects = element(&runtime, "palette-group-projects-label").rect[1];
    assert!(commands < bots && bots < projects, "sections run Commands → Bots → Projects");
    let first = element(&runtime, "palette-item-0");
    let first_label = element(&runtime, "palette-item-0-label").text.unwrap();
    assert!(commands < first.rect[1], "Commands labels the window's own places");
    assert!(first.rect[1] < bots, "the bot rows follow under Bots");
    let selected = element(&runtime, "palette-item-2");
    assert_eq!(selected.fill, theme::selected(), "the selected row keeps the active fill");
    assert_eq!(element(&runtime, "palette-item-2-mark").fill, theme::accent(), "and accent mark");
    let hint = element(&runtime, "palette-item-2-hint");
    assert_keycap(&runtime, "palette-item-2-hint", "Enter");
    assert!(hint.rect[2] >= theme::KEYCAP_HEIGHT);
    assert!(!has(&runtime, "palette-item-0-hint"), "only the highlighted row shows Enter");
    let description = element(&runtime, "palette-item-0-description");
    assert_eq!(description.text.as_deref(), Some("Choose the engine and review setup"));
    assert_eq!(description.text_color, Some(theme::muted_2()));
    assert_eq!(first_label, "Settings");

    let footer = element(&runtime, "palette-footer");
    assert_eq!(footer.border_color, Some(theme::line()), "a hairline separates the footer");
    let badges: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| {
            let key = element.key.as_deref()?;
            (key.starts_with("palette-footer-") && key.contains("-key-") && key.ends_with("-label"))
                .then_some(element.text)
                .flatten()
        })
        .collect();
    assert_eq!(badges, ["↑", "↓", "Enter", "Esc"], "footer lists only the keys the palette answers to");
    assert_keycap(&runtime, "palette-footer-nav-key-0", "↑");
    assert_keycap(&runtime, "palette-footer-nav-key-1", "↓");
    assert_keycap(&runtime, "palette-footer-run-key-0", "Enter");
    assert_keycap(&runtime, "palette-footer-close-key-0", "Esc");
    for (key, label) in [
        ("palette-footer-nav-label", "Navigate"),
        ("palette-footer-run-label", "Run"),
        ("palette-footer-close-label", "Close"),
    ] {
        assert_eq!(element(&runtime, key).text.as_deref(), Some(label));
    }
}

#[test]
fn palette_search_filters_to_the_matching_group_and_keeps_keyboard_and_mouse_working() {
    let mut runtime = scene((1440.0, 900.0), demo::palette_search_fixture_scene);
    assert!(runtime.state.palette.is_some());
    assert_eq!(element(&runtime, "palette-group-bots-label").text.as_deref(), Some("Bots"));
    assert!(!has(&runtime, "palette-group-commands-label"), "empty groups disappear");
    assert!(!has(&runtime, "palette-group-projects-label"));
    assert!(element(&runtime, "palette-item-1").item_selected);
    assert_eq!(element(&runtime, "palette-item-1-hint-label").text.as_deref(), Some("Enter"));
    assert_eq!(element(&runtime, "palette-item-1-description").text.as_deref(), Some("Open conversation"));

    for _ in 0..12 {
        press(&mut runtime, plain(Key::Down));
    }
    let count = runtime.state.palette.as_ref().unwrap().items(
        &runtime.state.snapshot.captains,
        &runtime.state.palette_projects(),
        runtime.state.places(),
    ).len();
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, count - 1, "Down clamps");
    for _ in 0..12 {
        press(&mut runtime, plain(Key::Up));
    }
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 0, "Up clamps");
    press(&mut runtime, plain(Key::Down));
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 1, "arrows move");
    press(&mut runtime, plain(Key::Escape));
    assert!(runtime.state.palette.is_none(), "Escape closes");
    assert_eq!(runtime.state.page, Page::Home);
}

#[test]
fn ctrl_k_the_titlebar_trigger_and_outside_click_open_and_close_the_palette() {
    let mut runtime = scene((1440.0, 900.0), demo::thread_scene);
    click(&mut runtime, "draft");
    assert!(element(&runtime, "draft").focused);
    press(&mut runtime, chord('k'));
    assert!(runtime.state.palette.is_some(), "Ctrl+K opens the palette");
    assert!(element(&runtime, "palette-query").focused);
    press(&mut runtime, chord('k'));
    assert!(runtime.state.palette.is_none(), "Ctrl+K closes the palette it opened");
    assert!(element(&runtime, "draft").focused, "focus returns to where it was");
    press(&mut runtime, chord('k'));
    assert!(runtime.state.palette.is_some());
    runtime.pointer_move(20.0, 20.0);
    runtime.frame(0.0);
    runtime.pointer_down(20.0, 20.0);
    runtime.frame(0.0);
    runtime.pointer_up(20.0, 20.0);
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(runtime.state.palette.is_none(), "a click outside closes the modal; hits at (20,20): {:?}", runtime.elements_at(20.0, 20.0));
    assert!(element(&runtime, "draft").focused, "focus returns after a backdrop click");

    // The titlebar trigger is a real button: click and keyboard both open the palette, and
    // its tooltip names the real Ctrl K chord.
    let mut runtime = scene((1440.0, 900.0), demo::thread_scene);
    let trigger = element(&runtime, "titlebar-palette");
    assert_eq!(trigger.role, "button");
    assert_eq!(trigger.label.as_deref(), Some("Command palette"));
    assert_eq!(trigger.help.as_deref(), Some("Command palette Ctrl K"));
    click(&mut runtime, "titlebar-palette");
    assert!(runtime.state.palette.is_some(), "the titlebar trigger opens the palette");
    press(&mut runtime, plain(Key::Escape));
    assert!(runtime.state.palette.is_none());
    runtime.update(|_, tx| tx.focus("titlebar-palette".to_string(), true));
    runtime.frame(0.0);
    settle(&mut runtime);
    press(&mut runtime, plain(Key::Enter));
    assert!(runtime.state.palette.is_some(), "Enter on the focused trigger opens it");
    press(&mut runtime, plain(Key::Escape));
    assert!(runtime.state.palette.is_none());

    // Gating: while the new-project dialog is open the window does not take Ctrl+K.
    let mut runtime = scene((1440.0, 900.0), demo::home_add_project_scene);
    assert!(runtime.state.add_project_open);
    press(&mut runtime, chord('k'));
    assert!(runtime.state.palette.is_none(), "the new-project dialog keeps Ctrl+K out of the palette");
}

#[test]
fn the_titlebar_trigger_tooltip_opens_with_the_bound_keycaps() {
    let mut runtime = scene((1440.0, 900.0), demo::home_scene);
    let trigger = element(&runtime, "titlebar-palette").rect;
    runtime.pointer_move(trigger[0] + trigger[2] / 2.0, trigger[1] + trigger[3] / 2.0);
    runtime.frame(0.01);
    runtime.frame(1.0);
    let (text, rect) = runtime.help_tooltip().expect("the trigger's tooltip opens on hover");
    assert_eq!(text, "Command palette Ctrl K");
    assert!(rect[3] >= 28.0, "the shared tooltip look carries the 20-point keycap: {rect:?}");
    runtime.pointer_leave();
}

#[test]
fn the_issue_detail_property_tooltips_carry_their_real_keys_in_the_shared_look() {
    let mut runtime = scene((1440.0, 900.0), demo::issue_detail_chips_fixture_scene);
    for (key, kind, _label, help) in [
        ("issues-detail-status", PropertyKind::Status, "S", "Change status S"),
        ("issues-detail-priority", PropertyKind::Priority, "P", "Change priority P"),
        ("issues-detail-assignee", PropertyKind::Assignee, "A", "Change assignee A"),
        ("issues-detail-labels", PropertyKind::Labels, "L", "Change labels L"),
    ] {
        let chip = element(&runtime, key);
        assert_eq!(chip.help.as_deref(), Some(help));
        assert_eq!(chip.label.as_deref().map(|value| value.starts_with(kind.action())), Some(true));
        let rect = chip.rect;
        runtime.pointer_move(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        runtime.frame(0.01);
        runtime.frame(1.0);
        let (text, tip) = runtime.help_tooltip().unwrap_or_else(|| panic!("{key} tooltip opens"));
        assert_eq!(text, help, "{key} names its key");
        assert!(tip[3] >= 28.0, "{key} keycap uses the shared 20-point keycap look: {tip:?}");
        runtime.pointer_leave();
        runtime.frame(0.0);
    }
}

#[test]
fn palette_opens_at_rest_without_entry_motion() {
    let mut runtime = scene((1440.0, 900.0), demo::thread_scene);
    runtime.update(|state, _| state.open_palette());
    runtime.frame(0.0);
    let card = element(&runtime, "palette");
    assert_eq!(card.opacity, 1.0, "a keyboard surface appears at once");
    assert!(!card.moving, "and never glides its entry");
    let layer = element(&runtime, "palette-layer");
    assert_eq!(layer.opacity, 1.0);
    assert!(!layer.moving);
    runtime.key(plain(Key::Escape));
    runtime.frame(0.0);
    assert!(!has(&runtime, "palette"), "and leaves at once, with no exit fade");
}

#[test]
fn settings_shortcuts_lists_every_bound_shortcut_with_its_keycaps_and_nothing_else() {
    let runtime = scene((1440.0, 900.0), demo::settings_shortcuts_fixture_scene);
    assert_eq!(element(&runtime, "settings-shortcuts-title").text.as_deref(), Some("Shortcuts"));
    assert_eq!(
        element(&runtime, "settings-shortcuts-title").text_color,
        Some(theme::muted())
    );
    for group in shortcuts::GROUPS {
        let slug = group.to_ascii_lowercase().replace(' ', "-");
        assert_eq!(
            element(&runtime, &format!("settings-shortcuts-group-{slug}-label")).text.as_deref(),
            Some(*group),
            "group {group} is named"
        );
    }
    let mut listed_keys = Vec::new();
    for row in shortcuts::SHORTCUTS {
        let action = element(&runtime, &format!("settings-shortcuts-{}-action", row.id));
        assert_eq!(action.text.as_deref(), Some(row.action), "row {}", row.id);
        assert_eq!(action.text_color, Some(theme::text()));
        let detail = element(&runtime, &format!("settings-shortcuts-{}-detail", row.id));
        assert_eq!(detail.text.as_deref(), Some(row.detail), "row {}", row.id);
        assert_eq!(detail.text_color, Some(theme::muted()));
        for (index, label) in row.keys.iter().enumerate() {
            assert_keycap(
                &runtime,
                &format!("settings-shortcuts-{}-key-{index}", row.id),
                label,
            );
            listed_keys.push((*label).to_string());
        }
        assert!(
            !has(&runtime, &format!("settings-shortcuts-{}-key-{}", row.id, row.keys.len())),
            "no extra keycap past the listed chord for {}",
            row.id
        );
    }
    let expected: Vec<String> = shortcuts::SHORTCUTS
        .iter()
        .flat_map(|row| row.keys.iter().map(|key| (*key).to_string()))
        .collect();
    let drawn: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| {
            let key = element.key.as_deref()?;
            (key.starts_with("settings-shortcuts-") && key.contains("-key-") && key.ends_with("-label"))
                .then_some(element.text)
                .flatten()
        })
        .collect();
    assert_eq!(drawn, expected, "the rendered keycaps are exactly the bound inventory");
    assert!(!listed_keys.iter().any(|key| key == "Shift" || key == "Alt" || key == "B" || key == ","));
    assert_eq!(runtime.state.page, Page::Settings);
}

#[test]
fn every_settings_shortcut_resolves_to_a_binding_and_unbound_combos_are_absent() {
    for row in shortcuts::SHORTCUTS {
        let event = event_for(row.keys);
        match row.id {
            "palette-toggle" => {
                let mut rt = scene((1080.0, 720.0), demo::thread_scene);
                click(&mut rt, "draft");
                press(&mut rt, event);
                assert!(rt.state.palette.is_some(), "{} opens the palette", row.id);
                press(&mut rt, event_for(row.keys));
                assert!(rt.state.palette.is_none(), "{} closes the palette", row.id);
            }
            "issue-status" | "issue-priority" | "issue-assignee" | "issue-labels" => {
                let mut rt = scene((1440.0, 900.0), demo::issue_detail_chips_fixture_scene);
                click(&mut rt, "issues-detail-tab");
                press(&mut rt, event);
                let open = rt.state.issue_popover.as_ref().unwrap_or_else(|| panic!("{} opens its menu", row.id));
                assert_eq!(open.kind.action(), row.action);
                press(&mut rt, plain(Key::Escape));
                assert!(rt.state.issue_popover.is_none());
            }
            "issue-close-menu" => {
                let mut rt = scene((1440.0, 900.0), demo::issue_detail_chips_fixture_scene);
                click(&mut rt, "issues-detail-tab");
                press(&mut rt, letter("s"));
                assert!(rt.state.issue_popover.is_some());
                press(&mut rt, event);
                assert!(rt.state.issue_popover.is_none(), "Escape closes the property menu");
            }
            "palette-up" => {
                let mut rt = scene((1440.0, 900.0), demo::palette_scene);
                let before = rt.state.palette.as_ref().unwrap().selected;
                assert!(before > 0);
                press(&mut rt, event);
                assert_eq!(rt.state.palette.as_ref().unwrap().selected, before - 1);
            }
            "palette-down" => {
                let mut rt = scene((1440.0, 900.0), demo::palette_scene);
                let before = rt.state.palette.as_ref().unwrap().selected;
                press(&mut rt, event);
                assert_eq!(rt.state.palette.as_ref().unwrap().selected, before + 1);
            }
            "palette-run" => {
                let mut rt = scene((1440.0, 900.0), demo::palette_keyboard_scene);
                assert!(rt.state.palette.is_some());
                press(&mut rt, event);
                assert!(rt.state.palette.is_none(), "Enter runs the selected row and closes");
                assert_eq!(rt.state.page, Page::Thread);
            }
            "palette-close" => {
                let mut rt = scene((1440.0, 900.0), demo::palette_scene);
                press(&mut rt, event);
                assert!(rt.state.palette.is_none(), "Escape closes the palette");
            }
            "composer-send" => {
                let mut rt = scene((1440.0, 900.0), demo::thread_scene);
                rt.update(|state, _| state.draft = rune::TextEdit::new("hello from the keys"));
                rt.frame(0.0);
                click(&mut rt, "draft");
                press(&mut rt, event);
                assert_eq!(rt.state.draft.text, "", "Enter sends the focused draft");
            }
            "suggestion-up" => {
                let mut rt = scene((1440.0, 900.0), demo::slash_suggestions_scene);
                rt.update(|state, _| state.suggestion_selected = 1);
                rt.frame(0.0);
                click(&mut rt, "draft");
                press(&mut rt, event);
                assert_eq!(rt.state.highlighted_suggestion(), Some(0), "Up moves the highlight");
            }
            "suggestion-down" => {
                let mut rt = scene((1440.0, 900.0), demo::slash_suggestions_scene);
                click(&mut rt, "draft");
                assert_eq!(rt.state.highlighted_suggestion(), Some(0));
                press(&mut rt, event);
                assert_eq!(rt.state.highlighted_suggestion(), Some(1), "Down moves the highlight");
            }
            "suggestion-accept" => {
                let mut rt = scene((1440.0, 900.0), demo::slash_suggestions_scene);
                click(&mut rt, "draft");
                press(&mut rt, event);
                assert_eq!(rt.state.draft.text, "/dispatch ", "Enter accepts the highlighted suggestion");
                assert!(rt.state.suggestion_rows().is_empty());
            }
            "suggestion-dismiss" => {
                let mut rt = scene((1440.0, 900.0), demo::slash_suggestions_scene);
                click(&mut rt, "draft");
                press(&mut rt, event);
                assert!(rt.state.suggestion_rows().is_empty(), "Escape dismisses the suggestions");
                assert_eq!(rt.state.draft.text, "/", "without editing the draft");
            }
            "new-issue-close" => {
                let mut rt = scene((1440.0, 900.0), demo::issue_compose_enriched_fixture_scene);
                assert!(rt.state.issue_compose.is_some());
                press(&mut rt, event);
                assert!(
                    rt.state.issue_compose.as_ref().is_some_and(|compose| compose.escape_armed),
                    "the first Escape arms discard when there is content"
                );
                press(&mut rt, event_for(row.keys));
                assert!(rt.state.issue_compose.is_none(), "the second Escape closes");
            }
            "setup-cancel" => {
                let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
                state.snapshot = demo::snapshot();
                state.fixture = true;
                let bootstrap = serde_json::json!({"state": "rerun", "step": "engine"});
                let config = serde_json::json!({
                    "engine": {
                        "base_url": "http://localhost/v1",
                        "model": "monkey/model",
                        "limits_status": "set",
                        "context_window": 32768,
                        "max_output_tokens": 4096,
                        "key": {"path": "/state/model.key", "set": true, "usable": true},
                        "omp": {"status": "ok"}
                    },
                    "image": {
                        "base_url": "http://localhost/image",
                        "model": "image",
                        "key": {"path": "/state/image.key", "set": true, "usable": true}
                    }
                });
                state.setup = Some(
                    monkey::onboarding::Flow::new(&bootstrap, &config, true).expect("a rerun flow"),
                );
                let mut rt = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
                rt.on_key = Some(|state: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    shortcuts::handle(state, event)
                });
                rt.frame(0.0);
                press(&mut rt, event);
                assert!(rt.state.setup.is_none(), "Escape leaves a setup rerun");
            }
            other => panic!("unverified Settings shortcut row: {other}"),
        }
    }

    // Capy's shortcut sheet is not Monkey's: nothing unbound is listed or answered.
    let capy_only: [&[&str]; 6] = [
        &["Ctrl", "Shift", "O"],
        &["Ctrl", ","],
        &["Alt", "S"],
        &["Ctrl", "B"],
        &["Ctrl", "Alt", "↑"],
        &["Ctrl", "F"],
    ];
    for combo in capy_only {
        assert!(
            shortcuts::SHORTCUTS.iter().all(|row| row.keys != combo),
            "unbound combo {combo:?} must not appear in Settings"
        );
    }
    let runtime = scene((1440.0, 900.0), demo::settings_shortcuts_fixture_scene);
    let key_texts: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| {
            let key = element.key.as_deref()?;
            (key.starts_with("settings-shortcuts-") && key.contains("-key-") && key.ends_with("-label"))
                .then_some(element.text)
                .flatten()
        })
        .collect();
    for forbidden in ["Shift", "Alt", "B", "O", "F"] {
        assert!(!key_texts.iter().any(|key| key == forbidden), "unbound key {forbidden} is not listed");
    }

    let mut rt = scene((1440.0, 900.0), demo::thread_scene);
    let page = rt.state.page.clone();
    let rail = rt.state.rail_open;
    let issues = rt.state.issues_open;
    let unbound = [
        KeyEvent { key: Key::Command('o'), mods: Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() } },
        KeyEvent { key: Key::Command(','), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } },
        KeyEvent { key: Key::Text("s".into()), mods: Mods { alt: true, ..Mods::default() } },
        KeyEvent { key: Key::Command('b'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } },
        KeyEvent { key: Key::Up, mods: Mods { cmd: true, ctrl: true, alt: true, ..Mods::default() } },
        KeyEvent { key: Key::Command('f'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } },
    ];
    for event in unbound {
        press(&mut rt, event);
        assert!(rt.state.palette.is_none(), "unbound combos never open the palette");
        assert!(rt.state.issue_popover.is_none(), "unbound combos never open a property menu");
        assert_eq!(rt.state.page, page);
        assert_eq!(rt.state.rail_open, rail);
        assert_eq!(rt.state.issues_open, issues);
    }
}
