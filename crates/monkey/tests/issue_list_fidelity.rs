//! Wave 1a issue-surface fidelity: the five-state vocabulary, the issues list's chip row,
//! local filter/search, two-line rows with wire-backed metadata only, fold defaults and the
//! honest empty/no-match cards.

use std::sync::Arc;

use monkey::demo::{self, FIXTURE_PULL_URL};
use monkey::state::{
    IssuePullChip, IssueView, Link, Page, PullVerdict, State, StateGlyph, Status,
};
use monkey::theme;
use monkey::view::view;
use rune::{Env, ElementInfo, Key, KeyEvent, Mods, Runtime, TextEdit};

fn base_state() -> State {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state
}

fn runtime_scene(scene: fn(&mut State), size: (f32, f32)) -> Runtime<State> {
    let mut state = base_state();
    scene(&mut state);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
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
        .iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn type_text(runtime: &mut Runtime<State>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent {
            key: Key::Text(letter.to_string()),
            mods: Mods::default(),
        });
    }
    runtime.frame(0.0);
    settle(runtime);
}

fn focused(runtime: &Runtime<State>) -> Option<String> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.focused)
        .and_then(|element| element.key)
}

fn tab_to(runtime: &mut Runtime<State>, key: &str) -> bool {
    for _ in 0..160 {
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        runtime.frame(0.0);
        if focused(runtime).as_deref() == Some(key) {
            return true;
        }
    }
    false
}

fn hex(color: rune::Color) -> String {
    color.hex().to_lowercase()[..7].to_string()
}

fn luminance(hex: &str) -> f32 {
    let hex = hex.trim_start_matches('#');
    let channel = |at: usize| {
        let value = u8::from_str_radix(&hex[at..at + 2], 16).expect("hex") as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(0) + 7152.0 / 10000.0 * channel(2) + 0.0722 * channel(4)
}

fn contrast(a: &str, b: &str) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn the_five_states_have_one_label_glyph_and_colour_table() {
    let expected = [
        (Status::Todo, "Todo", StateGlyph::Ring, hex(theme::muted()), "#a3a3a6"),
        (
            Status::InProgress,
            "In progress",
            StateGlyph::HalfRing,
            hex(theme::warning()),
            "#e8c547",
        ),
        (
            Status::InReview,
            "In review",
            StateGlyph::ThickRing,
            hex(theme::success()),
            "#3fb950",
        ),
        (
            Status::Done,
            "Done",
            StateGlyph::Check,
            hex(theme::purple()),
            "#b392f0",
        ),
        (
            Status::Canceled,
            "Canceled",
            StateGlyph::Cross,
            hex(theme::muted_2()),
            "#8e8e93",
        ),
    ];
    assert_eq!(Status::ALL.len(), expected.len());
    let mut glyphs = Vec::new();
    for (index, (status, label, glyph, color, named)) in expected.into_iter().enumerate() {
        assert_eq!(Status::ALL[index], status, "the domain's five states in order");
        let style = status.style();
        assert_eq!(style.status, status);
        assert_eq!(style.label, label, "{label} keeps its domain wording");
        assert_eq!(status.label(), label, "the label comes from the one table");
        assert_eq!(style.glyph, glyph, "{label} has its one glyph");
        assert_eq!(hex(style.color), color, "{label} wears its ladder ink");
        assert_eq!(color, named);
        assert_eq!(Status::parse(status.as_str()), status, "the wire word round-trips");
        glyphs.push(style.glyph);
    }
    glyphs.sort_by_key(|glyph| format!("{glyph:?}"));
    glyphs.dedup();
    assert_eq!(glyphs.len(), 5, "every state has its own glyph");

    // Every state label clears WCAG AA as readable text on every dark surface.
    let surfaces = [
        ("ground", "#09090a"),
        ("panel", "#121213"),
        ("raised", "#1a1a1b"),
        ("popover", "#222223"),
    ];
    for status in Status::ALL {
        let style = status.style();
        for (name, surface) in surfaces {
            let ratio = contrast(&hex(style.color), surface);
            assert!(
                ratio >= 4.5,
                "{} label on {name}: {ratio:.2}",
                style.label
            );
        }
    }
}

#[test]
fn filters_narrow_the_loaded_rows_and_clear_returns_to_all() {
    let mut state = base_state();
    demo::issues_rows_fixture_scene(&mut state);
    assert_eq!(state.filtered_issues().len(), 6);
    assert!(!state.issue_filter_active());

    state.set_issue_assignee_filter(Some("jo".into()));
    let rows = state.filtered_issues();
    assert_eq!(rows.len(), 1, "only rows assigned to that bot survive");
    assert_eq!(rows[0].id, "01m9rws0002");
    assert!(state.issue_filter_active());

    state.set_issue_assignee_filter(None);
    assert_eq!(state.filtered_issues().len(), 6, "All brings every row back");

    state.issue_search = TextEdit::new("retry");
    let rows: Vec<&str> = state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect();
    assert_eq!(rows, ["01m9rws0001", "01m9rws0003"], "title search is local over loaded rows");

    state.issue_search = TextEdit::new("BOUND");
    assert_eq!(state.filtered_issues().len(), 1, "search is case-insensitive");
    state.issue_search = TextEdit::new("0004");
    assert_eq!(
        state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>(),
        ["01m9rws0004"],
        "the short id matches"
    );
    state.issue_search = TextEdit::new("01m9rws0005");
    assert_eq!(
        state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>(),
        ["01m9rws0005"],
        "the full id matches"
    );
    state.issue_search = TextEdit::new("BUG");
    assert_eq!(
        state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>(),
        ["01m9rws0001"],
        "labels match"
    );
    state.issue_search = TextEdit::new("billing");
    assert_eq!(
        state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>(),
        ["01m9rws0003"],
        "the project id/name matches"
    );
    state.issue_search = TextEdit::new("monkey");
    assert_eq!(
        state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>(),
        ["01m9rws0001", "01m9rws0002", "01m9rws0004", "01m9rws0005"],
        "the project's display name matches and legacy project-less rows do not"
    );

    state.issue_search = TextEdit::new("retry");
    state.set_issue_assignee_filter(Some("quality-lead".into()));
    assert_eq!(
        state.filtered_issues().len(),
        2,
        "assignee filter and search narrow together"
    );
    state.set_issue_assignee_filter(Some("jo".into()));
    assert!(state.filtered_issues().is_empty(), "both have to match");

    state.issue_assignee_menu_open = true;
    state.clear_issue_filters();
    assert_eq!(state.issue_assignee_filter, None);
    assert!(state.issue_search.text.is_empty());
    assert!(!state.issue_assignee_menu_open);
    assert!(!state.issue_filter_active());
    assert_eq!(state.filtered_issues().len(), 6);

    state.issue_pin = Some("billing".into());
    assert_eq!(
        state.filtered_issues().iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>(),
        ["01m9rws0003", "01m9leg0006"],
        "the pane's project pin still scopes before the chip filters; legacy project-less rows stay visible"
    );
}

fn small_fold_fixture(state: &mut State) {
    demo::issues_empty_fixture_scene(state);
    let issue = |id: &str, title: &str, status: Status, assignee: Option<&str>| IssueView {
        id: id.into(),
        project: "brk1".into(),
        qualified_id: format!("brk1/{id}"),
        captain: "quality-lead".into(),
        title: title.into(),
        status,
        assignee: assignee.map(str::to_string),
        ..Default::default()
    };
    state.snapshot.issues = vec![
        issue("r1", "Retry one", Status::InReview, Some("quality-lead")),
        issue("r2", "Retry two", Status::InReview, Some("quality-lead")),
        issue("p1", "Other progress", Status::InProgress, Some("jo")),
        issue("t1", "Todo thing", Status::Todo, None),
        issue("d1", "Done thing", Status::Done, None),
        issue("c1", "Canceled thing", Status::Canceled, None),
    ];
}

#[test]
fn the_list_draws_raised_group_strips_and_folds_done_and_canceled_by_default() {
    let mut runtime = runtime_scene(small_fold_fixture, (1440.0, 900.0));
    assert_eq!(
        runtime.state.closed_issue_groups,
        vec![Status::Done, Status::Canceled],
        "Done and Canceled start folded, as today"
    );
    for status in [Status::InReview, Status::InProgress, Status::Todo] {
        let key = format!("issues-section-{}", status.as_str());
        let strip = element(&runtime, &key);
        assert_eq!(strip.rect[3], 30.0, "{key} is a 30 pt strip: {:?}", strip.rect);
        assert_eq!(strip.fill, theme::raised(), "{key} sits on the raised step");
        assert_eq!(strip.radius, theme::RADIUS_CONTROL);
        assert_eq!(strip.expanded, Some(true));
        assert_eq!(strip.role, "button");
        assert!(strip.focusable);
        assert!(has(&runtime, &format!("{key}-glyph")), "{key} carries the state glyph");
        assert_eq!(
            element(&runtime, &format!("{key}-label")).text_color,
            Some(status.style().color),
            "{key} names the state in its vocabulary ink"
        );
    }
    for status in [Status::Done, Status::Canceled] {
        let key = format!("issues-section-{}", status.as_str());
        let strip = element(&runtime, &key);
        assert_eq!(strip.expanded, Some(false), "{key} starts folded");
        assert_eq!(strip.fill, theme::raised());
    }
    assert!(!has(&runtime, "issues-row-d1"), "folded Done hides its rows");

    click(&mut runtime, "issues-section-done");
    assert_eq!(element(&runtime, "issues-section-done").expanded, Some(true));
    assert!(has(&runtime, "issues-row-d1"));

    click(&mut runtime, "issues-row-d1");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("brk1/d1"));
    click(&mut runtime, "issues-list-tab");
    assert_eq!(
        element(&runtime, "issues-section-done").expanded,
        Some(true),
        "a trip through the detail keeps the fold"
    );
    assert_eq!(element(&runtime, "issues-section-canceled").expanded, Some(false));

    click(&mut runtime, "issues-section-canceled");
    click(&mut runtime, "titlebar-issues");
    click(&mut runtime, "titlebar-issues");
    assert_eq!(
        element(&runtime, "issues-section-canceled").expanded,
        Some(true),
        "closing and reopening the pane keeps it too"
    );

    // Group counts reflect the filtered rows, not the whole snapshot.
    runtime.update(|state, _| {
        state.issue_assignee_filter = Some("quality-lead".into());
        state.issue_search = TextEdit::new("retry");
    });
    runtime.invalidate();
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(
        element(&runtime, "issues-section-in_review").label.as_deref(),
        Some("In review · 2")
    );
    assert_eq!(
        element(&runtime, "issues-section-in_progress").label.as_deref(),
        Some("In progress · 0")
    );
    assert_eq!(
        element(&runtime, "issues-section-done").label.as_deref(),
        Some("Done · 0")
    );
    assert!(has(&runtime, "issues-row-r1"));
    assert!(has(&runtime, "issues-row-r2"));
    assert!(!has(&runtime, "issues-row-p1"));
}

#[test]
fn the_chip_row_filters_by_bot_assignee_searches_locally_and_clears() {
    let mut runtime = runtime_scene(demo::issues_rows_fixture_scene, (1440.0, 900.0));
    assert!(has(&runtime, "issues-chips"));
    let all = element(&runtime, "issues-filter-all");
    assert_eq!(all.fill, theme::accent(), "All is the active filled pill");
    assert_eq!(element(&runtime, "issues-filter-all-label").text_color, Some(theme::on_accent()));
    assert_eq!(element(&runtime, "issues-filter-all-label").text.as_deref(), Some("All"));
    assert_eq!(element(&runtime, "issues-assignee-filter").label.as_deref(), Some("Filter by assignee bot"));
    assert_eq!(element(&runtime, "issues-assignee-filter").expanded, Some(false));
    assert!(has(&runtime, "issues-search"));
    assert_eq!(element(&runtime, "issues-search").label.as_deref(), Some("Filter issues"));

    click(&mut runtime, "issues-assignee-filter");
    assert!(runtime.state.issue_assignee_menu_open);
    let menu = element(&runtime, "issues-assignee-menu");
    assert_eq!(menu.fill, theme::popover(), "the filter menu floats on the popover step");
    assert_eq!(menu.radius, theme::RADIUS_CARD);
    assert!(has(&runtime, "issues-assignee-all"));
    assert_eq!(
        element(&runtime, "issues-assignee-all").fill,
        theme::selected(),
        "All bots is the current option"
    );
    assert!(has(&runtime, "issues-assignee-all-check"));
    for (id, name) in [
        ("monkey", "Monkey"),
        ("quality-lead", "Performance Reviews Quarterly Insights"),
        ("jo", "Jo"),
        ("py-lines", "PyLines"),
    ] {
        let key = format!("issues-assignee-{id}");
        assert!(has(&runtime, &key), "the real roster row {id} is listed");
        assert_eq!(element(&runtime, &key).label.as_deref(), Some(name));
        assert!(has(&runtime, &format!("{key}-portrait")), "{id} carries its portrait");
    }
    // The menu overlays above the rows instead of pushing the list down.
    let menu_rect = element(&runtime, "issues-assignee-menu").rect;
    let list_rect = element(&runtime, "issues-list").rect;
    assert!(menu_rect[1] < list_rect[1] + 120.0, "the menu sits near the chip row");
    assert!(menu_rect[1] >= element(&runtime, "issues-chips").rect[1] + 20.0);

    click(&mut runtime, "issues-assignee-jo");
    assert_eq!(runtime.state.issue_assignee_filter.as_deref(), Some("jo"));
    assert!(!runtime.state.issue_assignee_menu_open);
    assert!(has(&runtime, "issues-row-01m9rws0002"));
    assert!(!has(&runtime, "issues-row-01m9rws0001"));
    assert_ne!(element(&runtime, "issues-filter-all").fill, theme::accent());
    assert_eq!(
        element(&runtime, "issues-assignee-filter").label.as_deref(),
        Some("Filter by assignee, Jo")
    );
    assert_eq!(element(&runtime, "issues-section-in_progress").label.as_deref(), Some("In progress · 1"));
    assert_eq!(element(&runtime, "issues-section-in_review").label.as_deref(), Some("In review · 0"));

    click(&mut runtime, "issues-filter-all");
    assert_eq!(runtime.state.issue_assignee_filter, None);
    assert_eq!(element(&runtime, "issues-filter-all").fill, theme::accent());
    assert!(has(&runtime, "issues-row-01m9rws0001"));

    assert!(tab_to(&mut runtime, "issues-search"), "Tab reaches the local search field");
    type_text(&mut runtime, "retry");
    assert_eq!(runtime.state.issue_search.text, "retry");
    assert!(has(&runtime, "issues-row-01m9rws0001"));
    assert!(has(&runtime, "issues-row-01m9rws0003"));
    assert!(!has(&runtime, "issues-row-01m9rws0002"));
    assert!(!has(&runtime, "issues-row-01m9rws0004"));
    assert_eq!(element(&runtime, "issues-section-in_review").label.as_deref(), Some("In review · 2"));
    assert_eq!(element(&runtime, "issues-section-in_progress").label.as_deref(), Some("In progress · 0"));
    assert_ne!(element(&runtime, "issues-filter-all").fill, theme::accent());

    type_text(&mut runtime, "zzz");
    assert!(has(&runtime, "issues-no-match"), "no row matching the search shows the card");
    assert!(!has(&runtime, "issues-list-scroll") || !has(&runtime, "issues-row-01m9rws0001"));
    click(&mut runtime, "issues-clear-filter");
    assert_eq!(runtime.state.issue_search.text, "");
    assert!(!has(&runtime, "issues-no-match"));
    assert!(has(&runtime, "issues-row-01m9rws0001"));
    assert_eq!(element(&runtime, "issues-filter-all").fill, theme::accent());
}

#[test]
fn rows_are_two_lines_and_carry_only_served_metadata() {
    let mut runtime = runtime_scene(demo::issues_rows_fixture_scene, (1440.0, 900.0));

    // Row 1: state glyph, 13 px title, muted project/id + label chips, priority High, a
    // readable passing PR pill and an assignee portrait.
    let row = element(&runtime, "issues-row-01m9rws0001");
    assert_eq!(row.rect[3], 46.0, "the row is ~46 pt: {:?}", row.rect);
    let glyph = element(&runtime, "issues-row-01m9rws0001-status");
    assert_eq!([glyph.rect[2], glyph.rect[3]], [12.0, 12.0]);
    assert_eq!(glyph.label.as_deref(), Some("In review"));
    let title = element(&runtime, "issues-row-01m9rws0001-title");
    assert_eq!(title.text_style.as_ref().expect("type").size, 13.0, "title is 13 px");
    assert_eq!(title.text_color, Some(theme::text()));
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-project").text.as_deref(), Some("monkey"));
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-project").text_color, Some(theme::muted_2()));
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-id").text.as_deref(), Some("0001"));
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-id").text_color, Some(theme::muted_2()));
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-label-0-text").text.as_deref(), Some("bug"));
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-label-1-text").text.as_deref(), Some("retry"));
    let priority = element(&runtime, "issues-row-01m9rws0001-priority");
    assert_eq!(priority.text.as_deref(), Some("High"));
    assert_eq!(priority.text_color, Some(theme::warning()));
    let pr = element(&runtime, "issues-row-01m9rws0001-pr");
    assert_eq!(pr.radius, theme::RADIUS_PILL);
    assert_eq!(
        element(&runtime, "issues-row-01m9rws0001-pr-label").text.as_deref(),
        Some("charliemartin0/monkey#84")
    );
    assert_eq!(element(&runtime, "issues-row-01m9rws0001-pr-label").text_color, Some(theme::muted()));
    assert!(has(&runtime, "issues-row-01m9rws0001-pr-verdict"), "a readable passing PR draws its verdict glyph");
    let avatar = element(&runtime, "issues-row-01m9rws0001-assignee");
    assert_eq!([avatar.rect[2], avatar.rect[3]], [20.0, 20.0]);

    // Row 2: Urgent in danger ink; its PR is unreadable, so it shows the plain repo#number
    // label with no verdict glyph at all.
    let priority = element(&runtime, "issues-row-01m9rws0002-priority");
    assert_eq!(priority.text.as_deref(), Some("Urgent"));
    assert_eq!(priority.text_color, Some(theme::danger()));
    let pr = element(&runtime, "issues-row-01m9rws0002-pr-label");
    assert_eq!(pr.text.as_deref(), Some("acme/private#9"));
    assert_eq!(pr.text_color, Some(theme::muted_2()), "an unreadable PR stays plain");
    assert!(
        !has(&runtime, "issues-row-01m9rws0002-pr-verdict"),
        "an unreadable PR never draws a fake verdict"
    );
    assert!(has(&runtime, "issues-row-01m9rws0002-assignee"));

    // Row 3: Low priority and no linked PR: only priority and assignee render on the right.
    assert_eq!(element(&runtime, "issues-row-01m9rws0003-priority").text_color, Some(theme::muted_2()));
    assert_eq!(element(&runtime, "issues-row-01m9rws0003-project").text.as_deref(), Some("billing"));
    assert!(!has(&runtime, "issues-row-01m9rws0003-pr"), "no pulls[] means no PR pill");
    assert!(has(&runtime, "issues-row-01m9rws0003-assignee"));

    // Row 4: Done check glyph and Medium priority.
    assert_eq!(element(&runtime, "issues-row-01m9rws0004-status").label.as_deref(), Some("Done"));
    assert_eq!(
        element(&runtime, "issues-row-01m9rws0004-priority").text_color,
        Some(theme::info())
    );

    // Row 5: Canceled cross glyph, no metadata at all on the right.
    assert_eq!(element(&runtime, "issues-row-01m9rws0005-status").label.as_deref(), Some("Canceled"));
    assert!(!has(&runtime, "issues-row-01m9rws0005-priority"));
    assert!(!has(&runtime, "issues-row-01m9rws0005-pr"));
    assert!(!has(&runtime, "issues-row-01m9rws0005-assignee"));
    assert!(!has(&runtime, "issues-row-01m9rws0005-right"));

    // Row 6: legacy row with no project, priority, labels, PR or assignee.
    assert_eq!(element(&runtime, "issues-row-01m9leg0006-status").label.as_deref(), Some("Todo"));
    assert_eq!(element(&runtime, "issues-row-01m9leg0006-id").text.as_deref(), Some("0006"));
    assert!(!has(&runtime, "issues-row-01m9leg0006-project"), "no project, no project tag");
    assert!(!has(&runtime, "issues-row-01m9leg0006-label-0"));
    assert!(!has(&runtime, "issues-row-01m9leg0006-priority"));
    assert!(!has(&runtime, "issues-row-01m9leg0006-pr"));
    assert!(!has(&runtime, "issues-row-01m9leg0006-assignee"));
    assert!(!has(&runtime, "issues-row-01m9leg0006-right"));

    // The payload has no timestamp field, so no row draws an age.
    for element in runtime.elements().into_iter().filter(|element| !element.exiting) {
        assert!(
            !element.key.as_deref().is_some_and(|key| key.starts_with("issues-row-") && key.ends_with("-age")),
            "no age is drawn without a wire timestamp"
        );
    }

    // A readable PR whose checks verdict is "No checks" keeps its label and its muted ring.
    runtime.update(|state, _| {
        let issue = state
            .snapshot
            .issues
            .iter_mut()
            .find(|issue| issue.id == "01m9rws0003")
            .expect("row 3");
        issue.pulls = vec![IssuePullChip {
            url: FIXTURE_PULL_URL.into(),
            repo: Some("charliemartin0/monkey".into()),
            number: Some(85),
            readable: true,
            verdict: Some(PullVerdict::None),
            ..Default::default()
        }];
    });
    runtime.invalidate();
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(
        element(&runtime, "issues-row-01m9rws0003-pr-label").text.as_deref(),
        Some("charliemartin0/monkey#85")
    );
    assert!(
        has(&runtime, "issues-row-01m9rws0003-pr-verdict"),
        "a readable No checks verdict draws its muted ring"
    );
}

#[test]
fn empty_and_no_match_cards_are_honest_and_clearable() {
    let runtime = runtime_scene(demo::issues_empty_fixture_scene, (1440.0, 900.0));
    assert!(has(&runtime, "issues-empty"));
    assert!(!has(&runtime, "issues-no-match"));
    let card = element(&runtime, "issues-empty");
    assert_eq!(card.fill, theme::raised(), "the empty card is the raised step");
    assert_eq!(card.radius, theme::RADIUS_CARD);
    assert!(card.border_color.is_some(), "with a hairline");
    assert_eq!(element(&runtime, "issues-empty-title").text.as_deref(), Some("No issues yet"));
    let line = element(&runtime, "issues-empty-line").text.clone().expect("the filing hint");
    assert!(line.contains("Bots file issues"), "{line}");
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || !element.key.as_deref().is_some_and(|key| key.starts_with("issues-row-"))),
        "no rows under the empty card"
    );
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || !matches!(element.key.as_deref(), Some(key) if key.contains("new-issue") || key.contains("file-issue"))),
        "no hand-create button was added"
    );

    let mut runtime = runtime_scene(demo::issues_no_match_fixture_scene, (1440.0, 900.0));
    assert!(has(&runtime, "issues-no-match"));
    assert!(!has(&runtime, "issues-empty"));
    let card = element(&runtime, "issues-no-match");
    assert_eq!(card.fill, theme::raised());
    assert_eq!(card.radius, theme::RADIUS_CARD);
    assert_eq!(element(&runtime, "issues-no-match-title").text.as_deref(), Some("No issues match"));
    assert_eq!(element(&runtime, "issues-clear-filter").label.as_deref(), Some("Clear filter"));
    assert!(
        runtime.elements().iter().all(|element| element.exiting
            || !element.key.as_deref().is_some_and(|key| key.starts_with("issues-row-"))),
        "no rows under the no-match card"
    );
    click(&mut runtime, "issues-clear-filter");
    assert!(!has(&runtime, "issues-no-match"));
    assert!(has(&runtime, "issues-row-01m9rws0001"));
    assert_eq!(runtime.state.issue_search.text, "");
    assert_eq!(element(&runtime, "issues-filter-all").fill, theme::accent());
}

#[test]
fn the_state_vocabulary_reaches_the_detail_chip_and_work_rows() {
    let mut runtime = runtime_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 900.0));
    let chip = element(&runtime, "issues-detail-status");
    assert_eq!(chip.label.as_deref(), Some("Change status, In progress"));
    assert_eq!(
        element(&runtime, "issues-detail-status-glyph").label.as_deref(),
        Some("In progress")
    );
    let label = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting
            && element.text.as_deref() == Some("In progress")
            && element.key.is_none())
        .expect("the chip's state label");
    assert_eq!(label.text_color, Some(theme::warning()));

    click(&mut runtime, "issues-detail-status");
    assert_eq!(
        element(&runtime, "issues-status-in_review-glyph").label.as_deref(),
        Some("In review")
    );
    assert_eq!(
        element(&runtime, "issues-status-done-glyph").label.as_deref(),
        Some("Done")
    );

    let work = runtime_scene(|state| {
        demo::issues_rows_fixture_scene(state);
        state.page = Page::Work;
        state.issues_open = false;
        state.snapshot.home.projects = vec![monkey::state::HomeProject {
            id: "brk1".into(),
            name: "monkey".into(),
            issues: vec![monkey::state::HomeIssue {
                id: "01m9rws0004".into(),
                project: "brk1".into(),
                qualified_id: "brk1/01m9rws0004".into(),
                title: "Ship the dead-letter runbook".into(),
                status: "done".into(),
                ..Default::default()
            }],
            recently_completed: Vec::new(),
        }];
    }, (1440.0, 900.0));
    assert_eq!(element(&work, "work-issue-01m9rws0004-status-glyph").label.as_deref(), Some("Done"));
    assert_eq!(element(&work, "work-issue-01m9rws0004-status").text.as_deref(), Some("Done"));
    assert_eq!(element(&work, "work-issue-01m9rws0004-status").text_color, Some(theme::purple()));
}
