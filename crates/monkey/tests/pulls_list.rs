//! Wave 2d: the global pull request list read from the live `/pulls` shape, its honest
//! grouping and repository states, scope/state/refresh transitions, row-to-pane opening,
//! entry points, and the collapsible Checks section on the existing PR pane.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::demo;
use monkey::state::{
    self, Backend, Link, LiveReply, Page, PaletteAction, Places, PullGroup, PullListRow,
    PullListView, PullState, PullVerdict, Snapshot, State,
};
use monkey::theme;
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const LIST_JSON: &str = include_str!("fixtures/pulls-list.json");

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
    for _ in 0..30 {
        runtime.frame(0.1);
    }
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is not drawn"))
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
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

fn ink(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .text_color
        .map(|color| color.hex())
        .unwrap_or_default()
        .to_lowercase()
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn key(runtime: &mut Runtime<State>, event_key: Key) {
    runtime.key(KeyEvent {
        key: event_key,
        mods: Mods::default(),
    });
    runtime.frame(0.0);
}

fn strip_bidi(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

type ListRequest = (Option<String>, Option<String>);

/// A fake daemon that answers `/pulls` with the checked-in fixture and records every call.
struct Fake {
    snapshot: Mutex<Snapshot>,
    list: Mutex<Result<PullListView, String>>,
    requests: Mutex<Vec<ListRequest>>,
    delay: Mutex<Option<Duration>>,
}

impl Fake {
    fn loaded() -> Fake {
        let value: serde_json::Value = serde_json::from_str(LIST_JSON).expect("fixture json");
        let mut snapshot = demo::snapshot();
        if let Some(project) = snapshot.project.as_mut() {
            project.name = "monkey".to_string();
        }
        snapshot.project_names = vec![
            ("brk1".to_string(), "monkey".to_string()),
            ("billing".to_string(), "billing".to_string()),
            ("queue".to_string(), "queue".to_string()),
        ];
        Fake {
            snapshot: Mutex::new(snapshot),
            list: Mutex::new(Ok(state::parse_pull_list(&value).expect("fixture parses"))),
            requests: Mutex::new(Vec::new()),
            delay: Mutex::new(None),
        }
    }
}

impl Backend for Fake {
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().unwrap().clone())
    }

    fn poll_live(&self, _fetch_asks: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }

    fn send(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn set_issue_status(&self, _project: &str, _issue: &str, _status: &str) -> Result<(), String> {
        Ok(())
    }

    fn answer_ask(&self, _ask: &str, _answer: Option<&str>, _decline: bool) -> Result<(), String> {
        Ok(())
    }

    fn tool_output(&self, call: &str) -> Result<state::ToolOutput, String> {
        Err(format!("a test has no output for {call}"))
    }

    fn pull_list(
        &self,
        project: Option<&str>,
        state: Option<&str>,
    ) -> Result<PullListView, String> {
        self.requests
            .lock()
            .unwrap()
            .push((project.map(str::to_string), state.map(str::to_string)));
        if let Some(delay) = *self.delay.lock().unwrap() {
            std::thread::sleep(delay);
        }
        self.list.lock().unwrap().clone()
    }

    fn pull_overview(&self, _url: &str) -> Result<state::PullOverviewView, String> {
        Ok(demo::pull_overview_fixture())
    }

    fn pull_checks(&self, _url: &str) -> Result<state::PullChecksView, String> {
        Ok(demo::pull_checks_fixture())
    }

    fn pull_comments(&self, _url: &str) -> Result<state::PullCommentsView, String> {
        Ok(demo::pull_comments_fixture())
    }
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the daemon's reading never arrived");
}

fn runtime_with(fake: Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    wait_for(&mut state, |state| state.snapshot.project.is_some());
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(0.02);
        if ready(&runtime.state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the window never reached the state the test waits for");
}

fn fixture_list() -> PullListView {
    let value: serde_json::Value = serde_json::from_str(LIST_JSON).expect("fixture json");
    state::parse_pull_list(&value).expect("fixture parses")
}

#[test]
fn parse_pull_list_reads_the_full_shape_optional_nulls_and_repo_rows() {
    let list = fixture_list();
    assert_eq!(list.pulls.len(), 8);
    assert_eq!(list.repos.len(), 4);
    assert!(!list.cached);
    assert_eq!(list.fetched_at.as_deref(), Some("2026-12-19T15:58:00.000Z"));
    assert_eq!(list.ttl_secs, 30);
    assert_eq!(list.open_per_repo, 100);
    assert_eq!(list.closed_per_repo, 25);

    let passing = list
        .pulls
        .iter()
        .find(|row| row.repo == "acme/alpha" && row.number == 21)
        .expect("acme/alpha#21");
    assert_eq!(passing.projects, ["brk1"]);
    assert_eq!(passing.title, "Add global pulls wire");
    assert_eq!(passing.state, PullState::Open);
    assert!(!passing.draft);
    assert_eq!(passing.url, "https://github.com/acme/alpha/pull/21");
    assert_eq!(passing.author, "ada");
    assert_eq!(passing.base, "main");
    assert_eq!(passing.head, "feat/pulls-wire");
    assert_eq!(passing.additions, 120);
    assert_eq!(passing.deletions, 14);
    assert_eq!(passing.created_at.as_deref(), Some("2026-12-18T10:00:00Z"));
    assert_eq!(passing.updated_at.as_deref(), Some("2026-12-19T15:40:00Z"));
    assert_eq!(passing.verdict, PullVerdict::Passing);
    assert_eq!(passing.checks_total, 3);
    assert!(passing.readable);
    assert_eq!(passing.error, None);
    assert_eq!(passing.state_label(), "Open");

    let draft = list.pulls.iter().find(|row| row.number == 8).unwrap();
    assert!(draft.draft);
    assert_eq!(draft.state, PullState::Open);
    assert_eq!(draft.state_label(), "Draft");

    let closed = list.pulls.iter().find(|row| row.number == 17).unwrap();
    assert_eq!(closed.state, PullState::Closed);
    assert_eq!(closed.state_label(), "Closed");
    let merged = list.pulls.iter().find(|row| row.number == 3).unwrap();
    assert_eq!(merged.state, PullState::Merged);
    assert_eq!(merged.state_label(), "Merged");

    let no_checks = list.pulls.iter().find(|row| row.number == 24).unwrap();
    assert_eq!(no_checks.verdict, PullVerdict::None);
    assert_eq!(no_checks.checks_total, 0);
    assert_eq!(no_checks.updated_at, None);
    assert_eq!(no_checks.created_at.as_deref(), Some("2026-12-19T13:00:00Z"));
    let no_timestamps = list.pulls.iter().find(|row| row.number == 2).unwrap();
    assert_eq!(no_timestamps.created_at, None);
    assert_eq!(no_timestamps.updated_at, None);
    assert_eq!(no_timestamps.author, "unknown");
    assert_eq!(no_timestamps.state, PullState::Closed);

    let broken = list.repos.iter().find(|repo| repo.repo == "acme/broken").unwrap();
    assert!(!broken.readable);
    assert_eq!(broken.projects, ["billing"]);
    assert_eq!(
        broken.error.as_deref(),
        Some("gh is not logged in; run `gh auth login` on this machine")
    );
    assert!(broken.fetched_at.is_some());
    let gamma = list.repos.iter().find(|repo| repo.repo == "acme/gamma").unwrap();
    assert!(gamma.readable);
    assert_eq!(gamma.error, None);
    let beta = list.repos.iter().find(|repo| repo.repo == "acme/beta").unwrap();
    assert_eq!(beta.projects, ["brk1", "billing"]);

    // Missing optional fields and nulls read as absent or zero, never invented.
    let sparse = state::parse_pull_list(&serde_json::json!({
        "pulls": [
            {
                "repo": "acme/sparse",
                "projects": ["p1", "", 7],
                "number": 4,
                "title": "Sparse",
                "state": "open",
                "url": "https://github.com/acme/sparse/pull/4",
                "author": null,
                "base": null,
                "head": null,
                "created_at": null,
                "updated_at": null,
                "verdict": "none",
                "checks_total": 0
            },
            {}
        ],
        "repos": [{ "repo": "acme/sparse", "readable": true, "error": null }]
    }))
    .expect("sparse payload parses");
    assert_eq!(sparse.pulls.len(), 2);
    let row = &sparse.pulls[0];
    assert_eq!(row.projects, ["p1"]);
    assert_eq!(row.author, "unknown");
    assert_eq!(row.base, "");
    assert_eq!(row.head, "");
    assert_eq!(row.additions, 0);
    assert_eq!(row.deletions, 0);
    assert_eq!(row.verdict, PullVerdict::None);
    assert_eq!(row.checks_total, 0);
    assert!(!row.draft);
    assert!(row.readable);
    assert_eq!(row.error, None);
    assert_eq!(row.created_at, None);
    assert_eq!(row.updated_at, None);
    let empty = &sparse.pulls[1];
    assert_eq!(empty.repo, "");
    assert_eq!(empty.number, 0);
    assert_eq!(empty.state, PullState::Open);
    assert_eq!(empty.verdict, PullVerdict::None);
    assert_eq!(empty.checks_total, 0);
    assert_eq!(sparse.repos[0].fetched_at, None);
    assert!(!sparse.cached);
    assert_eq!(sparse.ttl_secs, 0);
    assert_eq!(sparse.open_per_repo, 0);
    assert_eq!(sparse.closed_per_repo, 0);
    assert!(state::parse_pull_list(&serde_json::json!([])).is_err());
}

#[test]
fn grouping_uses_honest_precedence_counts_and_hides_empty_groups() {
    let list = fixture_list();
    let rows: Vec<&PullListRow> = list.pulls.iter().collect();
    let open: Vec<&PullListRow> = rows
        .iter()
        .copied()
        .filter(|row| row.state == PullState::Open)
        .collect();
    let groups = state::pull_groups(&open, false);
    let keys: Vec<&str> = groups.iter().map(|(group, _)| group.key()).collect();
    assert_eq!(
        keys,
        ["draft", "checks-failing", "checks-pending", "checks-passing", "no-checks"]
    );
    assert_eq!(
        groups.iter().map(|(_, rows)| rows.len()).collect::<Vec<_>>(),
        [1, 1, 1, 1, 1]
    );
    assert_eq!(groups[0].0.label(), "Draft");
    assert_eq!(groups[1].0.label(), "Checks failing");
    assert_eq!(groups[2].0.label(), "Checks pending");
    assert_eq!(groups[3].0.label(), "Checks passing");
    assert_eq!(groups[4].0.label(), "No checks");
    assert_eq!(
        PullGroup::OPEN_ORDER,
        [
            PullGroup::Draft,
            PullGroup::ChecksFailing,
            PullGroup::ChecksPending,
            PullGroup::ChecksPassing,
            PullGroup::NoChecks
        ]
    );

    // Precedence: Draft beats the checks verdict for an open draft; state beats draft/checks
    // for closed and merged rows.
    let row = |state: PullState, draft: bool, verdict: PullVerdict| PullListRow {
        state,
        draft,
        verdict,
        ..PullListRow::default()
    };
    assert_eq!(pull_group_of(&row(PullState::Open, true, PullVerdict::Failing)), PullGroup::Draft);
    assert_eq!(pull_group_of(&row(PullState::Open, false, PullVerdict::Failing)), PullGroup::ChecksFailing);
    assert_eq!(pull_group_of(&row(PullState::Open, false, PullVerdict::Pending)), PullGroup::ChecksPending);
    assert_eq!(pull_group_of(&row(PullState::Open, false, PullVerdict::Passing)), PullGroup::ChecksPassing);
    assert_eq!(pull_group_of(&row(PullState::Open, false, PullVerdict::None)), PullGroup::NoChecks);
    assert_eq!(pull_group_of(&row(PullState::Closed, true, PullVerdict::Failing)), PullGroup::Closed);
    assert_eq!(pull_group_of(&row(PullState::Merged, true, PullVerdict::Passing)), PullGroup::Merged);

    let closed_groups = state::pull_groups(&rows, true);
    assert_eq!(
        closed_groups
            .iter()
            .map(|(group, rows)| (group.key(), group.label(), rows.len()))
            .collect::<Vec<_>>(),
        vec![("merged", "Merged", 1), ("closed", "Closed", 2)]
    );
    assert!(closed_groups
        .iter()
        .flat_map(|(_, rows)| rows.iter())
        .all(|row| matches!(row.state, PullState::Closed | PullState::Merged)));

    // Empty groups disappear.
    let passing_row = *open
        .iter()
        .find(|row| row.number == 21)
        .expect("the passing open row");
    let only_passing = [passing_row];
    let single = state::pull_groups(&only_passing, false);
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].0, PullGroup::ChecksPassing);
    assert!(state::pull_groups(&[], false).is_empty());

    // Scope and state view matching.
    let alpha = list.pulls.iter().find(|row| row.number == 21).unwrap();
    assert!(state::pull_matches_view(alpha, None, false));
    assert!(state::pull_matches_view(alpha, Some("brk1"), false));
    assert!(!state::pull_matches_view(alpha, Some("billing"), false));
    assert!(!state::pull_matches_view(alpha, None, true));
    let merged = list.pulls.iter().find(|row| row.number == 3).unwrap();
    assert!(!state::pull_matches_view(merged, None, false));
    assert!(state::pull_matches_view(merged, Some("billing"), true));
    assert!(!state::pull_matches_view(merged, Some("brk1"), true));
}

fn pull_group_of(row: &PullListRow) -> PullGroup {
    state::pull_group(row)
}

#[test]
fn relative_age_falls_back_from_updated_to_created_and_formats_compact() {
    let list = fixture_list();
    let now = state::parse_epoch_ms("2026-12-19T16:00:00Z").unwrap();
    let updated = list.pulls.iter().find(|row| row.number == 21).unwrap();
    assert_eq!(
        updated.age_ms(now),
        Some(20 * 60 * 1000),
        "updated_at wins when present"
    );
    let created_only = list.pulls.iter().find(|row| row.number == 24).unwrap();
    assert_eq!(
        created_only.age_ms(now),
        Some(3 * 60 * 60 * 1000),
        "a null updated_at falls back to created_at"
    );
    let neither = list.pulls.iter().find(|row| row.number == 2).unwrap();
    assert_eq!(neither.age_ms(now), None, "no stamps means no invented age");
    let mut row = updated.clone();
    row.updated_at = Some("not a date".to_string());
    assert_eq!(row.age_stamp(), Some("2026-12-18T10:00:00Z"));
    assert_eq!(row.age_ms(now), Some(30 * 60 * 60 * 1000));
    row.updated_at = Some("2026-12-19T17:00:00Z".to_string());
    assert_eq!(row.age_ms(now), Some(0), "a future stamp clamps to just now");
    assert_eq!(state::relative_age(0), "just now");
    assert_eq!(state::relative_age(12_000), "12s");
    assert_eq!(state::relative_age(60_000), "1m");
    assert_eq!(state::relative_age(3_600_000), "1h");
    assert_eq!(state::relative_age(2 * 86_400_000), "2d");
    assert_eq!(state::relative_age(60 * 86_400_000), "2mo");
    assert_eq!(state::relative_age(400 * 86_400_000), "1y");
    assert_eq!(state::freshness_line("12s"), "Updated 12s ago");
    assert_eq!(state::freshness_line("just now"), "Updated just now");
}

#[test]
fn scope_state_and_refresh_ask_the_wire_with_the_right_query() {
    let fake = Arc::new(Fake::loaded());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 900.0));
    assert_eq!(runtime.state.page, Page::Home);
    runtime.state.rail_open = true;

    // Opening from Home records the previous page and asks for all open pulls.
    runtime.update(|state, tx| {
        state.open_pulls(None);
        tx.instant();
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| state.pulls_list.is_some());
    assert_eq!(
        fake.requests.lock().unwrap().as_slice(),
        [(None, None)],
        "GET /pulls with no query"
    );
    assert_eq!(runtime.state.page, Page::Pulls);
    assert_eq!(element(&runtime, "pulls-title").text.as_deref(), Some("Pull requests"));
    assert_eq!(element(&runtime, "pulls-count").text.as_deref(), Some("5 open"));
    let page = element(&runtime, "pulls-page").rect;
    assert_eq!(page[0], theme::RAIL_W, "the list sits beside the 208pt rail");
    assert!((page[2] - (1440.0 - theme::RAIL_W)).abs() < 1.0, "{page:?}");
    assert_eq!(element(&runtime, "pulls-scope-all").fill, theme::accent());
    assert_eq!(element(&runtime, "pulls-state-open").fill, theme::accent());
    assert!(has(&runtime, "pulls-freshness"));
    assert!(element(&runtime, "pulls-freshness").text.as_deref().unwrap().starts_with("Updated "));

    // Rows and honest groups are drawn.
    for group in ["draft", "checks-failing", "checks-pending", "checks-passing", "no-checks"] {
        assert!(has(&runtime, &format!("pulls-group-{group}")), "group {group} is drawn");
    }
    assert_eq!(element(&runtime, "pulls-group-draft-count").text.as_deref(), Some("1"));
    assert_eq!(element(&runtime, "pulls-group-checks-passing-count").text.as_deref(), Some("1"));
    let passing_row = element(&runtime, "pulls-row-acme/alpha#21");
    assert_eq!(passing_row.role, "button");
    assert_eq!(passing_row.label.as_deref(), Some("Open pull request acme/alpha#21 · Add global pulls wire · Open · 3 checks passing"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-id").text.as_deref(), Some("acme/alpha#21"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-title").text.as_deref(), Some("Add global pulls wire"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-state").text.as_deref(), Some("Open"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-author").text.as_deref(), Some("ada"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-branches").text.as_deref(), Some("feat/pulls-wire → main"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-additions").text.as_deref(), Some("+120"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-deletions").text.as_deref(), Some("−14"));
    assert!(ink(&runtime, "pulls-row-acme/alpha#21-additions").starts_with(&theme::success().hex()[..7]));
    assert!(ink(&runtime, "pulls-row-acme/alpha#21-deletions").starts_with(&theme::danger().hex()[..7]));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-project-0-text").text.as_deref(), Some("monkey"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21-checks").text.as_deref(), Some("3 checks"));
    assert_eq!(ink(&runtime, "pulls-row-acme/alpha#21-checks"), ink(&runtime, "pulls-group-checks-passing-label"));
    assert!(has(&runtime, "pulls-row-acme/alpha#21-age"));
    assert_eq!(
        element(&runtime, "pulls-row-acme/beta#8-state").text.as_deref(),
        Some("Draft"),
        "an open draft reads Draft"
    );
    assert_eq!(element(&runtime, "pulls-row-acme/beta#8-deletions").text.as_deref(), Some("−0"));
    assert!(ink(&runtime, "pulls-row-acme/beta#8-deletions").starts_with(&theme::muted_2().hex()[..7]));
    assert!(element(&runtime, "pulls-row-acme/alpha#24-age").text.as_deref().is_some());
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#24-author").text.as_deref(), Some("jo"));
    assert!(has(&runtime, "pulls-row-acme/beta#7-project-1-text"), "multi-project tags render");

    // Selecting a row uses the existing selected fill.
    runtime.update(|state, tx| {
        state.pulls_selected = Some("acme/alpha#21".to_string());
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#21").fill, theme::selected());

    // Scope popover narrows to one real project id and asks ?project=.
    click(&mut runtime, "pulls-scope-menu");
    assert!(has(&runtime, "pulls-scope-popover"));
    assert_eq!(element(&runtime, "pulls-scope-option-all").fill, theme::selected());
    assert_eq!(element(&runtime, "pulls-scope-option-all-label").text.as_deref(), Some("All projects"));
    assert!(has(&runtime, "pulls-scope-option-all-check"));
    assert_eq!(element(&runtime, "pulls-scope-option-brk1").role, "option");
    assert_eq!(element(&runtime, "pulls-scope-option-brk1-label").text.as_deref(), Some("monkey"));
    key(&mut runtime, Key::Escape);
    runtime.frame(0.0);
    assert!(!has(&runtime, "pulls-scope-popover"), "Escape closes the scope menu");
    click(&mut runtime, "pulls-scope-menu");
    assert!(has(&runtime, "pulls-scope-popover"));
    click(&mut runtime, "pulls-scope-option-brk1");
    pump(&mut runtime, |state| {
        state.pulls_scope.as_deref() == Some("brk1") && state.pulls_list.is_some()
    });
    assert_eq!(
        fake.requests.lock().unwrap().last().cloned(),
        Some((Some("brk1".to_string()), None))
    );
    assert!(!has(&runtime, "pulls-scope-popover"));
    assert_eq!(element(&runtime, "pulls-scope-menu-label").text.as_deref(), Some("monkey"));
    assert_eq!(element(&runtime, "pulls-count").text.as_deref(), Some("4 open"));
    assert!(has(&runtime, "pulls-row-acme/beta#7"), "multi-project row stays in the scope");
    assert!(!has(&runtime, "pulls-row-acme/beta#8"), "billing-only row leaves the scope");
    assert!(!has(&runtime, "pulls-unavailable-strip"), "billing-only broken repo leaves the scope");
    assert!(!has(&runtime, "pulls-group-draft"));

    // All projects returns to the unscoped read.
    click(&mut runtime, "pulls-scope-all");
    pump(&mut runtime, |state| state.pulls_scope.is_none() && state.pulls_list.is_some());
    assert_eq!(
        fake.requests.lock().unwrap().last().cloned(),
        Some((None, None))
    );
    assert_eq!(element(&runtime, "pulls-count").text.as_deref(), Some("5 open"));

    // Recently closed asks ?state=closed and shows only merged and closed rows.
    click(&mut runtime, "pulls-state-closed");
    pump(&mut runtime, |state| state.pulls_closed && state.pulls_list.is_some());
    assert_eq!(
        fake.requests.lock().unwrap().last().cloned(),
        Some((None, Some("closed".to_string())))
    );
    assert_eq!(element(&runtime, "pulls-state-closed").fill, theme::accent());
    assert_eq!(element(&runtime, "pulls-state-open").fill, theme::clear());
    assert_eq!(element(&runtime, "pulls-count").text.as_deref(), Some("3 recently closed"));
    assert!(has(&runtime, "pulls-group-merged"));
    assert!(has(&runtime, "pulls-group-closed"));
    assert_eq!(element(&runtime, "pulls-group-merged-count").text.as_deref(), Some("1"));
    assert_eq!(element(&runtime, "pulls-group-closed-count").text.as_deref(), Some("2"));
    assert!(!has(&runtime, "pulls-group-checks-passing"));
    assert_eq!(element(&runtime, "pulls-row-acme/beta#3-state").text.as_deref(), Some("Merged"));
    assert_eq!(element(&runtime, "pulls-row-acme/alpha#17-state").text.as_deref(), Some("Closed"));
    assert!(!has(&runtime, "pulls-row-acme/beta#8"), "open rows leave the closed view");
    assert!(!has(&runtime, "pulls-row-acme/alpha#24-age"), "null timestamps draw no age");

    // Both filters combine.
    runtime.update(|state, tx| {
        state.set_pulls_scope(Some("billing".to_string()));
        tx.instant();
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| {
        state.pulls_scope.as_deref() == Some("billing") && state.pulls_list.is_some()
    });
    assert_eq!(
        fake.requests.lock().unwrap().last().cloned(),
        Some((Some("billing".to_string()), Some("closed".to_string())))
    );
    assert_eq!(element(&runtime, "pulls-count").text.as_deref(), Some("2 recently closed"));
    assert!(has(&runtime, "pulls-row-acme/beta#3"));
    assert!(has(&runtime, "pulls-row-acme/beta#2"));
    assert!(!has(&runtime, "pulls-row-acme/alpha#17"));
    assert!(has(&runtime, "pulls-repo-error-acme/broken"));

    // Refresh asks once more with the same filters; no timer asks on its own.
    let before = fake.requests.lock().unwrap().len();
    click(&mut runtime, "pulls-refresh");
    pump(&mut runtime, |state| !state.pulls_loading && state.pulls_list.is_some());
    let after = fake.requests.lock().unwrap().len();
    assert_eq!(after, before + 1);
    assert_eq!(
        fake.requests.lock().unwrap().last().cloned(),
        Some((Some("billing".to_string()), Some("closed".to_string())))
    );
    for _ in 0..40 {
        runtime.update(|state, tx| {
            state.apply();
            tx.instant();
        });
        runtime.frame(0.05);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        fake.requests.lock().unwrap().len(),
        after,
        "no poll or timer repeats the list request"
    );

    // Freshness says Cached when the wire did.
    let mut cached = fixture_list();
    cached.cached = true;
    *fake.list.lock().unwrap() = Ok(cached);
    click(&mut runtime, "pulls-refresh");
    pump(&mut runtime, |state| !state.pulls_loading && state.pulls_list.is_some());
    assert!(
        element(&runtime, "pulls-freshness").text.as_deref().unwrap().starts_with("Cached · Updated "),
        "{:?}",
        element(&runtime, "pulls-freshness").text
    );
}

#[test]
fn loading_state_is_real_while_the_request_is_in_flight() {
    let fake = Arc::new(Fake::loaded());
    *fake.delay.lock().unwrap() = Some(Duration::from_millis(350));
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 900.0));
    runtime.update(|state, tx| {
        state.open_pulls(None);
        tx.instant();
    });
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "pulls-loading").text.as_deref(), Some("Loading pulls…"));
    assert!(!has(&runtime, "pulls-row-acme/alpha#21"), "no fabricated rows while loading");
    pump(&mut runtime, |state| state.pulls_list.is_some());
    assert!(!has(&runtime, "pulls-loading"));
    assert!(has(&runtime, "pulls-row-acme/alpha#21"));
}

#[test]
fn a_row_opens_the_existing_pr_pane_and_keeps_the_conversation() {
    let fake = Arc::new(Fake::loaded());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 900.0));
    runtime.update(|state, tx| {
        state.open_pulls(None);
        tx.instant();
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| state.pulls_list.is_some());
    click(&mut runtime, "pulls-row-acme/alpha#21");
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| {
            pane.overview.is_some() && pane.checks.is_some() && pane.comments.is_some()
        })
    });
    assert_eq!(runtime.state.page, Page::Home, "a row returns to the page it was opened from");
    assert_eq!(
        runtime.state.active_pull.as_deref(),
        Some("https://github.com/acme/alpha/pull/21")
    );
    assert_eq!(runtime.state.pulls_selected.as_deref(), Some("acme/alpha#21"));
    assert!(runtime.state.issues_open);
    assert!(has(&runtime, "pr-detail"));
    assert!(has(&runtime, "home-bands"), "the page the list was opened from stays visible");
    assert!(has(&runtime, "issues-pane"));

    // Opened from a conversation, the row keeps the conversation beside the pane.
    runtime.update(|state, tx| {
        state.page = Page::Thread;
        state.thread = "worst-thread".to_string();
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime.update(|state, tx| {
        state.open_pulls(None);
        tx.instant();
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| state.pulls_list.is_some());
    click(&mut runtime, "pulls-row-acme/alpha#21");
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| pane.overview.is_some())
    });
    assert_eq!(runtime.state.page, Page::Thread);
    assert!(has(&runtime, "pr-detail"));
    assert!(has(&runtime, "thread-column"), "the conversation stays visible");

    // Keyboard activation of a row does the same.
    runtime.update(|state, tx| {
        state.open_pulls(None);
        tx.instant();
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| state.pulls_list.is_some());
    runtime.update(|_, tx| tx.focus("pulls-row-acme/beta#7".to_string(), true));
    runtime.frame(0.0);
    assert!(element(&runtime, "pulls-row-acme/beta#7").focused);
    key(&mut runtime, Key::Enter);
    pump(&mut runtime, |state| {
        state.active_pull.as_deref() == Some("https://github.com/acme/beta/pull/7")
    });
    assert_eq!(runtime.state.page, Page::Thread);
    assert!(has(&runtime, "pr-detail"));
    assert!(has(&runtime, "thread-column"));
}

#[test]
fn palette_command_and_home_expand_open_the_list_and_back_returns() {
    // The palette entry is a Commands-group row with a grounded description.
    let commands = state::commands(&[], &[], Places { rail_open: true, plan_open: false });
    let pulls = commands
        .iter()
        .find(|command| command.action == PaletteAction::Pulls)
        .expect("Pull requests command exists");
    assert_eq!(pulls.label, "Pull requests");
    assert_eq!(pulls.group(), "Commands");
    assert_eq!(pulls.description(), "Browse open pull requests across projects");

    let fake = Arc::new(Fake::loaded());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 900.0));
    runtime.update(|state, tx| {
        state.open_palette();
        if let Some(palette) = state.palette.as_mut() {
            palette.query = rune::TextEdit::new("Pull requests");
            palette.selected = 0;
        }
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "palette-item-0-label").text.as_deref(), Some("Pull requests"));
    click(&mut runtime, "palette-item-0");
    pump(&mut runtime, |state| state.pulls_list.is_some());
    assert_eq!(runtime.state.page, Page::Pulls);
    assert!(runtime.state.palette.is_none());
    assert_eq!(fake.requests.lock().unwrap().as_slice(), [(None, None)]);
    assert!(has(&runtime, "pulls-page"));
    click(&mut runtime, "pulls-back");
    assert_eq!(runtime.state.page, Page::Home, "the back control returns to where it opened");
    assert!(has(&runtime, "home-bands"));

    // The Home Landing expand control opens the same full-width list and returns.
    let fake = Arc::new(Fake::loaded());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 900.0));
    click(&mut runtime, "home-landing-history-toggle");
    assert!(has(&runtime, "home-pulls-expand"));
    let expand = element(&runtime, "home-pulls-expand");
    assert_eq!(expand.role, "button");
    assert_eq!(expand.label.as_deref(), Some("Open all pull requests"));
    click(&mut runtime, "home-pulls-expand");
    pump(&mut runtime, |state| state.pulls_list.is_some());
    assert_eq!(runtime.state.page, Page::Pulls);
    assert_eq!(fake.requests.lock().unwrap().as_slice(), [(None, None)]);
    click(&mut runtime, "pulls-back");
    assert_eq!(runtime.state.page, Page::Home);
}

#[test]
fn repo_errors_degradation_empty_states_and_no_repos_are_honest() {
    // Mixed: one unreadable repo stays visible beside rows; an empty readable repo is quiet.
    let mut runtime = scene((1440.0, 900.0), demo::pulls_list_fixture_scene);
    assert!(has(&runtime, "pulls-unavailable-strip"));
    assert_eq!(element(&runtime, "pulls-unavailable-label").text.as_deref(), Some("Repositories unavailable"));
    assert_eq!(element(&runtime, "pulls-unavailable-count").text.as_deref(), Some("1"));
    assert!(has(&runtime, "pulls-repo-error-acme/broken"));
    assert_eq!(element(&runtime, "pulls-repo-error-acme/broken-name").text.as_deref(), Some("acme/broken"));
    assert_eq!(
        element(&runtime, "pulls-repo-error-acme/broken-error").text.as_deref(),
        Some("gh is not logged in; run `gh auth login` on this machine")
    );
    assert!(ink(&runtime, "pulls-repo-error-acme/broken-error").starts_with(&theme::danger().hex()[..7]));
    assert!(!shown(&runtime).contains("acme/gamma"), "folded empty repo stays quiet");
    let strip = element(&runtime, "pulls-group-empty");
    assert_eq!(strip.role, "button");
    assert_eq!(strip.label.as_deref(), Some("No open pull requests · 1"));
    assert_eq!(strip.expanded, Some(false));
    click(&mut runtime, "pulls-group-empty");
    assert!(has(&runtime, "pulls-empty-repo-acme/gamma"));
    assert_eq!(element(&runtime, "pulls-empty-repo-acme/gamma-name").text.as_deref(), Some("acme/gamma"));
    assert_eq!(
        element(&runtime, "pulls-empty-repo-acme/gamma-note").text.as_deref(),
        Some("No open pull requests")
    );
    assert!(has(&runtime, "pulls-row-acme/alpha#21"), "rows still draw beside the error row");

    // Scoped error state: the unreadable repo is still never hidden.
    let scoped = scene((1440.0, 900.0), demo::pulls_unreadable_fixture_scene);
    assert!(has(&scoped, "pulls-repo-error-acme/broken"));
    assert!(has(&scoped, "pulls-row-acme/beta#7"));
    assert!(!has(&scoped, "pulls-row-acme/alpha#21"));

    // Every repo unreadable: typed degradation, the daemon's errors and a short hint, not a
    // generic failure and not an empty "no open pull requests" card.
    let degraded = scene((1440.0, 900.0), demo::pulls_all_unreadable_fixture_scene);
    assert!(has(&degraded, "pulls-repo-error-acme/alpha"));
    assert!(has(&degraded, "pulls-repo-error-acme/beta"));
    assert_eq!(
        element(&degraded, "pulls-repo-error-acme/alpha-error").text.as_deref(),
        Some("gh is not logged in; run `gh auth login` on this machine")
    );
    assert_eq!(
        element(&degraded, "pulls-degraded-hint").text.as_deref(),
        Some("No repository could be read. Resolve the error above, then Refresh.")
    );
    assert!(!has(&degraded, "pulls-empty"));
    assert!(!has(&degraded, "pulls-error"), "a 200 with unreadable repos is not an HTTP failure");
    assert!(!has(&degraded, "pulls-row-acme/alpha#21"));

    // Empty: readable repos with no rows at all list honestly inside the empty card.
    let mut empty = scene((1440.0, 900.0), demo::pulls_empty_fixture_scene);
    assert!(has(&empty, "pulls-empty"));
    assert_eq!(element(&empty, "pulls-empty-title").text.as_deref(), Some("No open pull requests"));
    assert!(element(&empty, "pulls-empty-line").text.as_deref().unwrap().contains("GitHub repositories"));
    for repo in ["acme/alpha", "acme/beta", "acme/gamma"] {
        assert!(has(&empty, &format!("pulls-empty-repo-{repo}")), "{repo} listed");
        assert_eq!(
            element(&empty, &format!("pulls-empty-repo-{repo}-note")).text.as_deref(),
            Some("No open pull requests")
        );
    }
    assert!(!has(&empty, "pulls-unavailable-strip"));
    assert!(!has(&empty, "pulls-group-empty"));
    // The closed view's empty copy uses the wire's closed bound and the view's own words.
    empty.update(|state, tx| {
        state.pulls_closed = true;
        tx.instant();
    });
    empty.frame(0.0);
    settle(&mut empty);
    assert_eq!(
        element(&empty, "pulls-empty-title").text.as_deref(),
        Some("No recently closed pull requests")
    );
    assert!(element(&empty, "pulls-empty-line").text.as_deref().unwrap().contains("25 most recently updated"));

    // No repositories configured at all: an honest line, not a fake empty list of PRs.
    let norepos = scene((1440.0, 900.0), demo::pulls_no_repos_fixture_scene);
    assert!(has(&norepos, "pulls-empty-norepos"));
    assert_eq!(
        element(&norepos, "pulls-empty-norepos-title").text.as_deref(),
        Some("No repositories configured")
    );
    assert!(has(&norepos, "pulls-empty-norepos-line"));
    assert!(!has(&norepos, "pulls-empty"));

    // The in-flight state is the real loading state, not a fake skeleton.
    let loading = scene((1440.0, 900.0), demo::pulls_loading_fixture_scene);
    assert_eq!(element(&loading, "pulls-loading").text.as_deref(), Some("Loading pulls…"));
    assert!(!has(&loading, "pulls-row-acme/alpha#21"));
}

#[test]
fn the_list_offers_no_merge_ready_approve_or_bulk_selection_controls() {
    for setup in [
        demo::pulls_list_fixture_scene as fn(&mut State),
        demo::pulls_closed_fixture_scene,
        demo::pulls_all_unreadable_fixture_scene,
        demo::pulls_empty_fixture_scene,
    ] {
        let runtime = scene((1440.0, 900.0), setup);
        for element in runtime.elements().into_iter().filter(|element| !element.exiting) {
            if element.role == "checkbox" {
                panic!("no bulk-selection checkbox exists: {:?}", element.label);
            }
            if element.role == "button" {
                let key = element.key.as_deref().unwrap_or_default().to_lowercase();
                let label = element.label.as_deref().unwrap_or_default().to_lowercase();
                let words_of = |text: &str| -> Vec<String> {
                    text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
                        .filter(|word| !word.is_empty())
                        .flat_map(|word| word.split('-').map(str::to_string).collect::<Vec<_>>())
                        .collect()
                };
                let key_words = words_of(&key);
                let label_words = words_of(&label);
                for forbidden in ["merge", "ready", "approve", "approved", "approval", "auto"] {
                    assert!(
                        !key_words.iter().any(|word| word == forbidden),
                        "button key {key:?} invents a {forbidden:?} control"
                    );
                    assert!(
                        !label_words.iter().any(|word| word == forbidden),
                        "button label {label:?} invents a {forbidden:?} control"
                    );
                }
            }
        }
        let text = strip_bidi(&shown(&runtime)).to_lowercase();
        assert!(!text.contains("ready to merge"));
        assert!(!text.contains("capy review"));
    }
}

#[test]
fn pr_checks_section_collapses_from_pointer_and_keyboard_and_keeps_its_rows() {
    let mut runtime = scene((1440.0, 900.0), demo::pr_detail_fixture_scene);
    let toggle = element(&runtime, "pr-checks-toggle");
    assert_eq!(toggle.role, "button");
    assert_eq!(toggle.label.as_deref(), Some("Hide checks"));
    assert_eq!(toggle.expanded, Some(true));
    assert!(has(&runtime, "pr-checks-verdict"));
    assert!(has(&runtime, "pr-check-failing-0"));
    assert!(has(&runtime, "pr-check-failing-0-glyph"), "failing check draws its status mark");
    assert!(has(&runtime, "pr-check-pending-0-glyph"), "pending check draws its status mark");
    assert!(has(&runtime, "pr-checks-verdict-glyph"));

    click(&mut runtime, "pr-checks-toggle");
    assert!(!runtime.state.shown_pull().unwrap().checks_open);
    assert_eq!(element(&runtime, "pr-checks-toggle").label.as_deref(), Some("Show checks"));
    assert_eq!(element(&runtime, "pr-checks-toggle").expanded, Some(false));
    assert!(has(&runtime, "pr-checks-caption"));
    assert!(!has(&runtime, "pr-checks-verdict"));
    assert!(!has(&runtime, "pr-check-failing-0"));
    assert!(!has(&runtime, "pr-check-pending-0"));

    runtime.update(|_, tx| tx.focus("pr-checks-toggle".to_string(), true));
    runtime.frame(0.0);
    assert!(element(&runtime, "pr-checks-toggle").focused);
    key(&mut runtime, Key::Enter);
    assert!(runtime.state.shown_pull().unwrap().checks_open);
    assert!(has(&runtime, "pr-checks-verdict"));
    assert!(has(&runtime, "pr-check-failing-0"));

    let collapsed = scene((1440.0, 900.0), demo::pr_checks_collapsed_fixture_scene);
    assert!(has(&collapsed, "pr-checks-toggle"));
    assert!(!has(&collapsed, "pr-checks-verdict"));
    assert!(!has(&collapsed, "pr-check-failing-0"));
}

#[test]
fn the_pr_pane_keeps_its_issue_back_links_and_no_invented_diff_tab() {
    let runtime = scene((1440.0, 1200.0), demo::pr_issues_fixture_scene);
    assert!(has(&runtime, "pr-issues"), "the existing issues[] back-link stays quiet and visible");
    assert_eq!(element(&runtime, "pr-issues-caption").text.as_deref(), Some("ISSUES"));
    assert!(
        !runtime
            .elements()
            .iter()
            .any(|element| !element.exiting
                && element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("pr-diff"))),
        "no PR diff tab is invented while the wire has no PR diff route"
    );
}
