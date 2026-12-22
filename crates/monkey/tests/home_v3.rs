//! Home v3 behaviour beyond the rendered fixture: the daemon's `recently_completed[]` shape,
//! one bounded cached `/pulls/get` + `/pulls/checks` read per visible linked PR (never a
//! polling loop, never comments), verdict mapping, refusal words, honest no-PR state, and
//! the rail working mark fed by the daemon's live rollup, Home thread status, live works and
//! non-terminal dispatch records.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::demo::{self, FIXTURE_PULL_URL, FIXTURE_SECOND_PULL_URL};
use monkey::state::{
    Backend, BotKind, BotView, CaptainView, ConversationDispatch, ConversationPull,
    ConversationResult, HomeIssue, HomeProject, HomePullStatus, HomeView, HomeWork, Link,
    LiveReply, ProjectView, PullChecksView, PullCommentsView, PullOverviewView, PullVerdict,
    RecentlyCompletedIssue, Snapshot, State, ThreadBrief, TurnState,
};
use monkey::theme;
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const PULL_THIRD: &str = "https://github.com/charliemartin0/monkey/pull/77";
const PULL_FOURTH: &str = "https://github.com/charliemartin0/monkey/pull/73";
const PULL_FIFTH: &str = "https://github.com/charliemartin0/monkey/pull/69";

struct Fake {
    snapshot: Mutex<Snapshot>,
    overviews: Mutex<BTreeMap<String, Result<PullOverviewView, String>>>,
    checks: Mutex<BTreeMap<String, Result<PullChecksView, String>>>,
    overview_calls: Mutex<Vec<String>>,
    checks_calls: Mutex<Vec<String>>,
    comments_calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new(snapshot: Snapshot) -> Fake {
        Fake {
            snapshot: Mutex::new(snapshot),
            overviews: Mutex::new(BTreeMap::new()),
            checks: Mutex::new(BTreeMap::new()),
            overview_calls: Mutex::new(Vec::new()),
            checks_calls: Mutex::new(Vec::new()),
            comments_calls: Mutex::new(Vec::new()),
        }
    }

    fn overview(self, url: &str, result: Result<PullOverviewView, String>) -> Fake {
        self.overviews.lock().unwrap().insert(url.to_string(), result);
        self
    }

    fn checks(self, url: &str, result: Result<PullChecksView, String>) -> Fake {
        self.checks.lock().unwrap().insert(url.to_string(), result);
        self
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

    fn tool_output(&self, _call: &str) -> Result<monkey::state::ToolOutput, String> {
        Ok(monkey::state::ToolOutput::Settled)
    }

    fn pull_overview(&self, url: &str) -> Result<PullOverviewView, String> {
        self.overview_calls.lock().unwrap().push(url.to_string());
        self.overviews
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err(format!("no overview fixture for {url}")))
    }

    fn pull_checks(&self, url: &str) -> Result<PullChecksView, String> {
        self.checks_calls.lock().unwrap().push(url.to_string());
        self.checks
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err(format!("no checks fixture for {url}")))
    }

    fn pull_comments(&self, url: &str) -> Result<PullCommentsView, String> {
        self.comments_calls.lock().unwrap().push(url.to_string());
        Err(format!("comments are never read for {url} on Home"))
    }
}

fn overview(url: &str, repo: &str, number: u64, state: &str, draft: bool) -> PullOverviewView {
    PullOverviewView {
        repo: repo.to_string(),
        number,
        title: format!("Pull request {number}"),
        state: state.to_string(),
        draft,
        url: url.to_string(),
        base: "main".to_string(),
        head: format!("feat/pr-{number}"),
        mergeable: Some("mergeable".to_string()),
        review_decision: None,
        approvals: 0,
        additions: 10,
        deletions: 2,
        body: String::new(),
        issues: Vec::new(),
    }
}

fn checks(repo: &str, number: u64, verdict: PullVerdict, total: usize, failing: usize, pending: usize) -> PullChecksView {
    PullChecksView {
        repo: repo.to_string(),
        number,
        verdict,
        total,
        failing: (0..failing)
            .map(|index| monkey::state::PullCheckView {
                name: format!("failing-{index}"),
                status: "completed".to_string(),
                conclusion: Some("failure".to_string()),
                url: None,
            })
            .collect(),
        pending: (0..pending)
            .map(|index| monkey::state::PullCheckView {
                name: format!("pending-{index}"),
                status: "in_progress".to_string(),
                conclusion: None,
                url: None,
            })
            .collect(),
    }
}

fn bot(id: &str, name: &str, kind: BotKind, project: Option<&str>, thread: &str) -> BotView {
    BotView {
        id: id.to_string(),
        name: name.to_string(),
        kind,
        charter: format!("{name}'s charter"),
        project: project.map(str::to_string),
        thread: Some(thread.to_string()),
        catch_up: String::new(),
        updated_at: String::new(),
        avatar: None,
    }
}

fn recent(id: &str, title: &str, assignee: Option<&str>, pull_request: Option<&str>) -> RecentlyCompletedIssue {
    RecentlyCompletedIssue {
        id: id.to_string(),
        title: title.to_string(),
        status: "done".to_string(),
        completed_at: "2026-12-18T12:00:00Z".to_string(),
        assignee: assignee.map(str::to_string),
        pull_request: pull_request.map(str::to_string),
    }
}

fn snapshot_with(completed: Vec<RecentlyCompletedIssue>, dispatches: Vec<ConversationDispatch>) -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "brk1".to_string(),
            name: "monkey".to_string(),
            roots: Vec::new(),
        }),
        bots: vec![
            bot("monkey", "Monkey", BotKind::Root, None, "monkey-thread"),
            bot("quality-lead", "Performance", BotKind::Project, Some("brk1"), "worst-thread"),
            bot("py-lines", "PyLines", BotKind::Specialist, Some("brk1"), "py-thread"),
        ],
        home: HomeView {
            root_bot: "monkey".to_string(),
            root_catch_up: "A quiet morning.".to_string(),
            root_updated: "14:31".to_string(),
            changed_dispatches: dispatches,
            threads: vec![ThreadBrief {
                id: "monkey-thread".to_string(),
                bot: "monkey".to_string(),
                bot_kind: BotKind::Root,
                project: None,
                status: TurnState::Idle,
                open_asks: 0,
                last_at: "14:31".to_string(),
                last_text: String::new(),
            }],
            projects: vec![HomeProject {
                id: "brk1".to_string(),
                name: "monkey".to_string(),
                issues: vec![HomeIssue {
                    id: "open-1".to_string(),
                    project: "brk1".to_string(),
                    qualified_id: "brk1/open-1".to_string(),
                    title: "Still open".to_string(),
                    status: "in_progress".to_string(),
                    assignee: Some("quality-lead".to_string()),
                    dispatch_running: false,
                    pull_request: None,
                    ..HomeIssue::default()
                }],
                recently_completed: completed,
            }],
            ..HomeView::default()
        },
        project_names: vec![("brk1".to_string(), "monkey".to_string())],
        captains: vec![
            CaptainView {
                id: "quality-lead".to_string(),
                name: "Performance".to_string(),
                threads: Vec::new(),
                turn: TurnState::Idle,
            },
            CaptainView {
                id: "py-lines".to_string(),
                name: "PyLines".to_string(),
                threads: Vec::new(),
                turn: TurnState::Idle,
            },
        ],
        ..Snapshot::default()
    }
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the daemon's reading never arrived");
}

fn fixture_scene(
    snapshot: Snapshot,
    home_pulls: BTreeMap<String, HomePullStatus>,
    size: (f32, f32),
    rail_open: bool,
) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = snapshot;
    state.home_pulls = home_pulls;
    state.page = monkey::state::Page::Home;
    state.fixture = true;
    state.scripted = true;
    state.rail_open = rail_open;
    state.landing_history_open = true;
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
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

fn ink(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .text_color
        .map(|color| color.hex().to_lowercase())
        .unwrap_or_default()
}

#[test]
fn home_reads_each_visible_linked_pr_once_and_caches_it() {
    let fake = Arc::new(
        Fake::new(snapshot_with(
            vec![
                recent("done-a1b2", "Bound the retry backoff", Some("quality-lead"), Some(FIXTURE_PULL_URL)),
                recent("done-b2c4", "Summarize the soak run", Some("py-lines"), None),
                recent("done-c3d4", "Keep the sweep under its lease", Some("quality-lead"), Some(FIXTURE_SECOND_PULL_URL)),
            ],
            Vec::new(),
        ))
        .overview(
            FIXTURE_PULL_URL,
            Ok(overview(FIXTURE_PULL_URL, "charliemartin0/monkey", 84, "open", true)),
        )
        .checks(
            FIXTURE_PULL_URL,
            Ok(checks("charliemartin0/monkey", 84, PullVerdict::Failing, 6, 1, 2)),
        )
        .overview(
            FIXTURE_SECOND_PULL_URL,
            Ok(overview(FIXTURE_SECOND_PULL_URL, "charliemartin0/monkey", 81, "merged", false)),
        )
        .checks(
            FIXTURE_SECOND_PULL_URL,
            Ok(checks("charliemartin0/monkey", 81, PullVerdict::Passing, 4, 0, 0)),
        ),
    );
    let mut state = State::new(Link::new(Arc::clone(&fake) as Arc<dyn Backend>));
    wait_for(&mut state, |state| state.snapshot.project.is_some());
    wait_for(&mut state, |state| {
        state
            .home_pull(FIXTURE_PULL_URL)
            .is_some_and(|status| !status.loading)
            && state
                .home_pull(FIXTURE_SECOND_PULL_URL)
                .is_some_and(|status| !status.loading)
    });
    let overview_calls = fake.overview_calls.lock().unwrap().clone();
    assert_eq!(overview_calls.len(), 2, "one overview read per visible linked PR");
    assert!(overview_calls.contains(&FIXTURE_PULL_URL.to_string()));
    assert!(overview_calls.contains(&FIXTURE_SECOND_PULL_URL.to_string()));
    let checks_calls = fake.checks_calls.lock().unwrap().clone();
    assert_eq!(checks_calls.len(), 2, "one checks read per visible linked PR");
    assert!(checks_calls.contains(&FIXTURE_PULL_URL.to_string()));
    assert!(checks_calls.contains(&FIXTURE_SECOND_PULL_URL.to_string()));
    assert!(
        fake.comments_calls.lock().unwrap().is_empty(),
        "Home never reads comments; the read is bounded to overview and checks"
    );
    assert_eq!(
        state.home_pull(FIXTURE_PULL_URL).and_then(HomePullStatus::repo_number).as_deref(),
        Some("charliemartin0/monkey#84")
    );
    assert_eq!(
        state
            .home_pull(FIXTURE_PULL_URL)
            .and_then(|status| status.checks.as_ref())
            .map(PullChecksView::verdict_line)
            .as_deref(),
        Some("Failing · 1 of 6 checks")
    );
    assert!(
        state.home_pull("https://github.com/charliemartin0/monkey/pull/999").is_none(),
        "a URL that is not on the visible list is never read"
    );

    // Re-applying and asking again never refetches: the cache is the answer.
    for _ in 0..5 {
        state.ensure_home_pulls();
        state.apply();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fake.overview_calls.lock().unwrap().len(), 2);
    assert_eq!(fake.checks_calls.lock().unwrap().len(), 2);

    state.landing_history_open = true;
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    assert_eq!(
        element(&runtime, "home-completed-done-a1b2-pr-number").text.as_deref(),
        Some("charliemartin0/monkey#84")
    );
    assert_eq!(element(&runtime, "home-completed-done-a1b2-pr-state").text.as_deref(), Some("Draft"));
    assert_eq!(
        element(&runtime, "home-completed-done-a1b2-pr-verdict").text.as_deref(),
        Some("Failing · 1 of 6 checks")
    );
    assert_eq!(
        element(&runtime, "home-completed-done-c3d4-pr-state").text.as_deref(),
        Some("Merged")
    );
    assert_eq!(
        element(&runtime, "home-completed-done-c3d4-pr-verdict").text.as_deref(),
        Some("Passing · 4 checks")
    );
}

#[test]
fn linked_pull_verdicts_map_to_the_pr_panes_words_and_glyphs() {
    let mut pulls = BTreeMap::new();
    let rows = [
        (PULL_FOURTH, "done-0004", 4, PullVerdict::Passing, 0, "Passing · 4 checks", theme::success()),
        (FIXTURE_PULL_URL, "done-0001", 1, PullVerdict::Failing, 1, "Failing · 1 of 6 checks", theme::danger()),
        (PULL_THIRD, "done-0003", 3, PullVerdict::Pending, 2, "Pending · 2 of 3 checks", theme::warning()),
        (FIXTURE_SECOND_PULL_URL, "done-0002", 2, PullVerdict::None, 0, "No checks", theme::muted()),
    ];
    let mut completed = Vec::new();
    for (index, (url, id, _, verdict, failing, _, _)) in rows.iter().enumerate() {
        let number = 80 + index as u64;
        let repo = "charliemartin0/monkey";
        pulls.insert(
            url.to_string(),
            HomePullStatus {
                url: url.to_string(),
                overview: Some(overview(url, repo, number, if index == 1 { "open" } else { "merged" }, index == 1)),
                checks: Some(match *verdict {
                    PullVerdict::Passing => checks(repo, number, *verdict, 4, 0, 0),
                    PullVerdict::Failing => checks(repo, number, *verdict, 6, *failing, 2),
                    PullVerdict::Pending => checks(repo, number, *verdict, 3, 0, 2),
                    PullVerdict::None => checks(repo, number, *verdict, 0, 0, 0),
                }),
                overview_error: None,
                checks_error: None,
                loading: false,
            },
        );
        completed.push(recent(id, &format!("Completed {id}"), Some("quality-lead"), Some(url)));
    }
    completed.push(recent("done-0005", "Not read yet", Some("py-lines"), Some(PULL_FIFTH)));
    let runtime = fixture_scene(snapshot_with(completed, Vec::new()), pulls, (1440.0, 1000.0), false);
    for (url, id, _, _, _, line, expected_ink) in rows.iter() {
        let number = {
            let status = runtime.state.home_pull(url).expect("cached");
            status.overview.as_ref().unwrap().number
        };
        assert_eq!(
            element(&runtime, &format!("home-completed-{id}-pr-number")).text.as_deref(),
            Some(format!("charliemartin0/monkey#{number}").as_str())
        );
        let verdict = element(&runtime, &format!("home-completed-{id}-pr-verdict"));
        assert_eq!(verdict.text.as_deref(), Some(*line));
        assert_eq!(verdict.text_color, Some(*expected_ink), "{id} verdict ink");
        let glyph = element(&runtime, &format!("home-completed-{id}-pr-glyph"));
        assert_eq!([glyph.rect[2], glyph.rect[3]], [10.0, 10.0], "{id} verdict glyph is 10pt");
    }
    assert_eq!(element(&runtime, "home-completed-done-0001-pr-state").text.as_deref(), Some("Draft"));
    assert_eq!(element(&runtime, "home-completed-done-0002-pr-state").text.as_deref(), Some("Merged"));
    assert_eq!(element(&runtime, "home-completed-done-0003-pr-state").text.as_deref(), Some("Merged"));
    assert_eq!(element(&runtime, "home-completed-done-0004-pr-state").text.as_deref(), Some("Merged"));

    // A linked PR whose status has not arrived yet shows its number from the URL and says
    // so honestly instead of inventing a state or verdict.
    assert_eq!(
        element(&runtime, "home-completed-done-0005-pr-number").text.as_deref(),
        Some("#69")
    );
    assert_eq!(
        element(&runtime, "home-completed-done-0005-pr").label.as_deref(),
        Some("Open pull request #69")
    );
    assert_eq!(
        element(&runtime, "home-completed-done-0005-pr-loading").text.as_deref(),
        Some("Checking pull request…")
    );
    assert!(!drawn(&runtime, "home-completed-done-0005-pr-verdict"));
}

#[test]
fn pull_refusals_keep_the_daemons_words_and_never_loop() {
    let refusal = "gh is not logged in; run `gh auth login` on this machine";
    let fake = Arc::new(
        Fake::new(snapshot_with(
            vec![
                recent("done-0001", "Needs a PR", Some("quality-lead"), Some(FIXTURE_PULL_URL)),
                recent("done-0002", "Checks refused", Some("py-lines"), Some(FIXTURE_SECOND_PULL_URL)),
            ],
            Vec::new(),
        ))
        .overview(FIXTURE_PULL_URL, Err(refusal.to_string()))
        .checks(FIXTURE_PULL_URL, Err(refusal.to_string()))
        .overview(
            FIXTURE_SECOND_PULL_URL,
            Ok(overview(FIXTURE_SECOND_PULL_URL, "charliemartin0/monkey", 81, "open", false)),
        )
        .checks(FIXTURE_SECOND_PULL_URL, Err("checks read refused: HTTP 403".to_string())),
    );
    let mut state = State::new(Link::new(Arc::clone(&fake) as Arc<dyn Backend>));
    wait_for(&mut state, |state| state.snapshot.project.is_some());
    wait_for(&mut state, |state| {
        state
            .home_pull(FIXTURE_PULL_URL)
            .is_some_and(|status| !status.loading)
            && state
                .home_pull(FIXTURE_SECOND_PULL_URL)
                .is_some_and(|status| !status.loading)
    });
    assert_eq!(
        state.home_pull(FIXTURE_PULL_URL).and_then(|status| status.overview_error.as_deref()),
        Some(refusal)
    );
    assert_eq!(fake.overview_calls.lock().unwrap().len(), 2);
    for _ in 0..5 {
        state.ensure_home_pulls();
        state.apply();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fake.overview_calls.lock().unwrap().len(), 2, "a refusal is cached, not polled");

    state.landing_history_open = true;
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let error = element(&runtime, "home-completed-done-0001-pr-error");
    assert_eq!(error.text.as_deref(), Some(refusal));
    assert!(ink(&runtime, "home-completed-done-0001-pr-error").starts_with(&theme::danger().hex()[..7]));
    assert_eq!(
        element(&runtime, "home-completed-done-0002-pr-state").text.as_deref(),
        Some("Open"),
        "overview still reads when only checks were refused"
    );
    let checks_error = element(&runtime, "home-completed-done-0002-pr-checks-error");
    assert_eq!(checks_error.text.as_deref(), Some("checks read refused: HTTP 403"));
    assert!(ink(&runtime, "home-completed-done-0002-pr-checks-error").starts_with(&theme::danger().hex()[..7]));
}

#[test]
fn completed_rows_show_honest_applied_done_and_unassigned_states() {
    let dispatches = vec![
        ConversationDispatch {
            id: "d-applied".to_string(),
            bot: "quality-lead".to_string(),
            project: "brk1".to_string(),
            assignment: "Apply the cap".to_string(),
            state: "settled".to_string(),
            applied: true,
            issue: Some("done-0001".to_string()),
            result: Some(ConversationResult {
                summary: "Applied.".to_string(),
                ..ConversationResult::default()
            }),
            ..ConversationDispatch::default()
        },
        ConversationDispatch {
            id: "d-draft".to_string(),
            bot: "py-lines".to_string(),
            project: "brk1".to_string(),
            assignment: "Open a draft".to_string(),
            state: "settled".to_string(),
            issue: Some("done-0002".to_string()),
            pull: Some(ConversationPull {
                url: PULL_THIRD.to_string(),
                number: 77,
            }),
            result: Some(ConversationResult {
                summary: "Opened a draft.".to_string(),
                ..ConversationResult::default()
            }),
            ..ConversationDispatch::default()
        },
        ConversationDispatch {
            id: "d-running".to_string(),
            bot: "quality-lead".to_string(),
            project: "brk1".to_string(),
            assignment: "Still running".to_string(),
            state: "running".to_string(),
            issue: Some("done-0003".to_string()),
            ..ConversationDispatch::default()
        },
    ];
    let snapshot = snapshot_with(
        vec![
            recent("done-0001", "Applied work", None, None),
            recent("done-0002", "Draft work", Some("py-lines"), None),
            recent("done-0003", "No record landed", Some("quality-lead"), None),
            recent("done-0004", "Nobody assigned", None, None),
        ],
        dispatches,
    );
    let runtime = fixture_scene(snapshot, BTreeMap::new(), (1440.0, 900.0), false);
    let completed = runtime.state.completed_issues();
    assert_eq!(
        completed[0].assignee.as_deref(),
        Some("quality-lead"),
        "an absent assignee falls back to the tied dispatch's bot"
    );
    assert!(completed[0].applied);
    assert_eq!(completed[1].pull_request.as_deref(), Some(PULL_THIRD), "a tied draft is a linked PR");
    assert!(completed[2].pull_request.is_none(), "a running dispatch is not a landed fact");
    assert_eq!(completed[2].assignee.as_deref(), Some("quality-lead"));
    assert_eq!(completed[3].assignee, None);

    assert_eq!(element(&runtime, "home-completed-done-0001-landed").text.as_deref(), Some("Applied"));
    assert_eq!(
        element(&runtime, "home-completed-done-0001-meta").text.as_deref(),
        Some("monkey · Performance")
    );
    assert!(
        !drawn(&runtime, "home-completed-done-0001-pr"),
        "the no-PR row has no pull-request control"
    );
    assert_eq!(element(&runtime, "home-completed-done-0002-pr-number").text.as_deref(), Some("#77"));
    assert_eq!(
        element(&runtime, "home-completed-done-0003-landed").text.as_deref(),
        Some("Done")
    );
    assert_eq!(
        element(&runtime, "home-completed-done-0004-meta").text.as_deref(),
        Some("monkey · Unassigned"),
        "a row with no bot named says Unassigned, never a guess"
    );
}

#[test]
fn the_rail_working_mark_reads_every_cheap_daemon_status_without_a_new_poll() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = snapshot_with(Vec::new(), Vec::new());
    assert_eq!(state.turn_of("quality-lead"), TurnState::Idle);

    // 1. The live rollup names it working.
    state.snapshot.captains[0].turn = TurnState::Working;
    assert_eq!(state.turn_of("quality-lead"), TurnState::Working);
    state.snapshot.captains[0].turn = TurnState::Idle;

    // 2. Home's own thread status names it waiting, which outranks working.
    state.snapshot.home.threads.push(ThreadBrief {
        id: "worst-thread".to_string(),
        bot: "quality-lead".to_string(),
        bot_kind: BotKind::Project,
        project: Some("brk1".to_string()),
        status: TurnState::Waiting,
        open_asks: 1,
        last_at: String::new(),
        last_text: String::new(),
    });
    assert_eq!(state.turn_of("quality-lead"), TurnState::Waiting);
    state.snapshot.home.threads.clear();
    state.snapshot.home.threads.push(ThreadBrief {
        id: "monkey-thread".to_string(),
        bot: "monkey".to_string(),
        bot_kind: BotKind::Root,
        project: None,
        status: TurnState::Idle,
        open_asks: 0,
        last_at: String::new(),
        last_text: String::new(),
    });

    // 3. A live work row from the live routes' works[] names it working.
    state.snapshot.home_works.push(HomeWork {
        thread: "worst-thread".to_string(),
        bot: "quality-lead".to_string(),
        project: Some("brk1".to_string()),
        streaming: true,
        settled: false,
        ..HomeWork::default()
    });
    assert_eq!(state.turn_of("quality-lead"), TurnState::Working);
    state.snapshot.home_works.clear();

    // 4. A non-terminal dispatch record with no live view yet still names its bot working.
    state.snapshot.home.changed_dispatches = vec![ConversationDispatch {
        id: "d9".to_string(),
        bot: "quality-lead".to_string(),
        project: "brk1".to_string(),
        assignment: "Review".to_string(),
        state: "queued".to_string(),
        ..ConversationDispatch::default()
    }];
    assert_eq!(state.turn_of("quality-lead"), TurnState::Working);
    // A terminal dispatch is not live work.
    state.snapshot.home.changed_dispatches[0].state = "settled".to_string();
    assert_eq!(state.turn_of("quality-lead"), TurnState::Idle);
    assert_eq!(state.turn_of("py-lines"), TurnState::Idle, "an unnamed bot stays idle");
}

#[test]
fn the_rail_draws_the_working_mark_for_live_work_and_keeps_inbox_cards_intact() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_mission_fixture_scene(&mut state);
    state.landing_history_open = true;
    let asks = state.snapshot.asks.iter()
        .filter(|ask| matches!(ask.resolution, monkey::state::AskResolution::Open))
        .map(|ask| monkey::state::BotInboxRow {
            bot: ask.captain.clone(),
            thread: ask.thread.clone(),
            project: None,
            audience: "person".into(),
            actionable: true,
            ask: ask.clone(),
        }).collect();
    state.bot_inbox = Some(("monkey".into(), Some(Ok(monkey::state::BotInboxView {
        bot: "monkey".into(), kind: "root".into(), asks, completions: Vec::new(),
    }))));
    state.home_decision_initialized = true;
    state.home_decision = Some(("monkey".into(), "mission-check".into()));
    state.home_history_open = true;
    state.page = monkey::state::Page::Home;
    state.rail_open = true;
    let mut runtime = Runtime::new(state, view, (1440.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    assert!(drawn(&runtime, "bot-quality-lead-turn"));
    assert_eq!(
        element(&runtime, "bot-quality-lead-turn").label.as_deref(),
        Some("Working")
    );
    assert!(drawn(&runtime, "home-link-turn"));
    assert_eq!(element(&runtime, "home-link-turn").label.as_deref(), Some("Working"));
    assert!(!drawn(&runtime, "bot-py-lines-turn"));
    // Inbox cards are untouched by the rail mark and the Landing rewrite.
    assert!(drawn(&runtime, "ask-mission-check"));
    runtime.click("home-decision-monkey-ask-prop-1");
    runtime.frame(0.0);
    assert!(drawn(&runtime, "proposal-prop-1"));
    assert!(drawn(&runtime, "ask-mission-decided-resolution"));
}

#[test]
fn a_completed_rows_linked_pr_is_keyboard_reachable_and_opens_the_pane() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::home_mission_fixture_scene(&mut state);
    let mut runtime = Runtime::new(state, view, (1440.0, 1000.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let key = "home-issue-fixture-done-7f3a-pr";
    let target = element(&runtime, key);
    assert_eq!(target.role, "button");
    assert!(target.focusable);
    let mut focused = false;
    for _ in 0..120 {
        runtime.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        runtime.frame(0.0);
        if runtime
            .elements()
            .into_iter()
            .any(|element| !element.exiting && element.key.as_deref() == Some(key) && element.focused)
        {
            focused = true;
            break;
        }
    }
    assert!(focused, "the linked PR control is Tab reachable");
    runtime.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    runtime.frame(0.0);
    assert_eq!(runtime.state.active_pull.as_deref(), Some(FIXTURE_PULL_URL));
    assert!(runtime.state.issues_open);
}

#[test]
fn completed_rows_do_not_animate_on_first_load() {
    let mut runtime = fixture_scene(
        {
            let mut snapshot = snapshot_with(
                vec![recent("done-0001", "Bound the retry backoff", Some("quality-lead"), None)],
                Vec::new(),
            );
            snapshot.home.projects[0].issues.clear();
            snapshot
        },
        BTreeMap::new(),
        (1440.0, 900.0),
        false,
    );
    let first = element(&runtime, "home-completed-done-0001").rect;
    let landing = element(&runtime, "home-section-landing").rect;
    for _ in 0..10 {
        runtime.frame(1.0 / 60.0);
    }
    assert_eq!(element(&runtime, "home-completed-done-0001").rect, first);
    assert_eq!(element(&runtime, "home-section-landing").rect, landing);
}
