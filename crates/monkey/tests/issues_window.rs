//! The issue window surface: enriched compose, linked chips with honest GitHub failures,
//! reverse links from pull requests and dispatches, and cross-project navigation.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::demo::{self, FIXTURE_PULL_URL};
use monkey::state::{
    Backend, BotKind, BotView, CaptainView, ConversationDispatch, EntryView, HomeIssue, HomeProject,
    HomeView, IssueCreate, IssuePriority, IssueView, Link, LiveReply, LiveView, Page, PartView,
    ProjectView, Snapshot, State, Status, ThreadBrief, ThreadView, ToolOutput, TurnState,
};
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};

struct Fake {
    snapshot: Mutex<Snapshot>,
    filed: Mutex<Vec<(String, Option<String>, IssueCreate)>>,
    details: Mutex<Vec<(String, String)>>,
    statuses: Mutex<Vec<(String, String, String)>>,
    file_failure: Mutex<Option<String>>,
    detail_failure: Mutex<Option<String>>,
}

fn fixture_dispatch() -> ConversationDispatch {
    ConversationDispatch {
        id: "d1".into(),
        bot: "q".into(),
        thread: Some("t1".into()),
        project: "p1".into(),
        assignment: "Ground the worker".into(),
        state: "running".into(),
        issue: Some("i1".into()),
        issue_qualified_id: Some("p1/i1".into()),
        ..Default::default()
    }
}

fn fake_snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "p1".into(),
            name: "demo".into(),
            roots: vec!["/home/otter/demo".into()],
        }),
        project_names: vec![("p1".into(), "demo".into()), ("billing".into(), "billing".into())],
        bots: vec![
            BotView {
                id: "root".into(),
                name: "Monkey".into(),
                kind: BotKind::Root,
                thread: None,
                ..Default::default()
            },
            BotView {
                id: "q".into(),
                name: "Quality".into(),
                kind: BotKind::Project,
                project: Some("p1".into()),
                thread: Some("t1".into()),
                ..Default::default()
            },
            BotView {
                id: "other".into(),
                name: "Other".into(),
                kind: BotKind::Specialist,
                ..Default::default()
            },
        ],
        captains: vec![CaptainView {
            id: "q".into(),
            name: "Quality".into(),
            turn: TurnState::Idle,
            threads: vec![ThreadView {
                id: "t1".into(),
                title: "Worker thread".into(),
                entries: vec![EntryView {
                    id: "dispatch-turn".into(),
                    role: "captain".into(),
                    parts: vec![PartView::Tool {
                        call: "call".into(),
                        name: "monkey.dispatch".into(),
                        command: String::new(),
                        output: vec![r#"{"id":"d1","state":"running"}"#.into()],
                        done: true,
                    }],
                    route: None,
                    reply_to: None,
                }],
                live: LiveView {
                    dispatches: BTreeMap::from([("d1".into(), fixture_dispatch())]),
                    ..Default::default()
                },
            }],
        }],
        home: HomeView {
            root_bot: "root".into(),
            projects: vec![
                HomeProject {
                    id: "p1".into(),
                    name: "demo".into(),
                    issues: vec![HomeIssue {
                        id: "i1".into(),
                        project: "p1".into(),
                        qualified_id: "p1/i1".into(),
                        title: "First issue".into(),
                        status: "in_progress".into(),
                        priority: Some(IssuePriority::High),
                        labels: vec!["bug".into()],
                        ..Default::default()
                    }],
                    recently_completed: Vec::new(),
                },
                HomeProject {
                    id: "billing".into(),
                    name: "billing".into(),
                    issues: vec![HomeIssue {
                        id: "i2".into(),
                        project: "billing".into(),
                        qualified_id: "billing/i2".into(),
                        title: "Second issue".into(),
                        status: "todo".into(),
                        priority: Some(IssuePriority::Urgent),
                        labels: vec!["billing".into()],
                        ..Default::default()
                    }],
                    recently_completed: Vec::new(),
                },
            ],
            threads: vec![ThreadBrief {
                id: "t1".into(),
                bot: "q".into(),
                bot_kind: BotKind::Project,
                project: Some("p1".into()),
                status: TurnState::Idle,
                open_asks: 0,
                last_at: String::new(),
                last_text: String::new(),
            }],
            changed_dispatches: vec![fixture_dispatch()],
            ..Default::default()
        },
        issues: vec![
            IssueView {
                id: "i1".into(),
                project: "p1".into(),
                qualified_id: "p1/i1".into(),
                captain: "q".into(),
                title: "First issue".into(),
                status: Status::InProgress,
                body: "First body".into(),
                priority: Some(IssuePriority::High),
                labels: vec!["bug".into()],
                ..Default::default()
            },
            IssueView {
                id: "i2".into(),
                project: "billing".into(),
                qualified_id: "billing/i2".into(),
                captain: "q".into(),
                title: "Second issue".into(),
                status: Status::Todo,
                body: "Second body".into(),
                priority: Some(IssuePriority::Urgent),
                labels: vec!["billing".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

impl Fake {
    fn new() -> Fake {
        Fake {
            snapshot: Mutex::new(fake_snapshot()),
            filed: Mutex::new(Vec::new()),
            details: Mutex::new(Vec::new()),
            statuses: Mutex::new(Vec::new()),
            file_failure: Mutex::new(None),
            detail_failure: Mutex::new(None),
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

    fn set_issue_status(&self, project: &str, issue: &str, status: &str) -> Result<(), String> {
        self.statuses
            .lock()
            .unwrap()
            .push((project.to_string(), issue.to_string(), status.to_string()));
        let mut guard = self.snapshot.lock().unwrap();
        if let Some(found) = guard.issues.iter_mut().find(|known| {
            known.matches_key(issue)
                && (project.is_empty() || known.project.is_empty() || known.project == project)
        }) {
            found.status = Status::parse(status);
        }
        Ok(())
    }

    fn answer_ask(&self, _ask: &str, _answer: Option<&str>, _decline: bool) -> Result<(), String> {
        Ok(())
    }

    fn tool_output(&self, _call: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }

    fn file_issue(
        &self,
        project: &str,
        bot: Option<&str>,
        fields: &IssueCreate,
    ) -> Result<IssueView, String> {
        self.filed.lock().unwrap().push((
            project.to_string(),
            bot.map(str::to_string),
            fields.clone(),
        ));
        if let Some(refusal) = self.file_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let issue = IssueView {
            id: "i-new".into(),
            project: project.to_string(),
            qualified_id: format!("{project}/i-new"),
            captain: bot.unwrap_or("q").to_string(),
            title: fields.title.clone(),
            status: Status::Todo,
            body: fields.description.clone(),
            pull_request: fields.pull_request.clone(),
            priority: fields.priority,
            labels: fields.labels.clone(),
            assignee: fields.assignee.clone(),
            dispatch: fields.dispatch.clone(),
            thread: fields.thread.clone(),
            ..Default::default()
        };
        self.snapshot.lock().unwrap().issues.push(issue.clone());
        Ok(issue)
    }

    fn issue_detail(&self, project: &str, issue: &str) -> Result<IssueView, String> {
        self.details
            .lock()
            .unwrap()
            .push((project.to_string(), issue.to_string()));
        if let Some(error) = self.detail_failure.lock().unwrap().clone() {
            return Err(error);
        }
        let guard = self.snapshot.lock().unwrap();
        guard
            .issues
            .iter()
            .find(|known| {
                known.matches_key(issue)
                    && (project.is_empty()
                        || known.project.is_empty()
                        || known.project == project)
            })
            .cloned()
            .ok_or_else(|| format!("no issue {issue}"))
    }
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the daemon's reading never arrived");
}

fn runtime_with(fake: Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    wait_for(&mut state, |state| {
        state.snapshot.project.is_some() || state.error.is_some()
    });
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn demo_scene(setup: fn(&mut State), size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    for _ in 0..30 {
        runtime.frame(0.1);
    }
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
        runtime.frame(0.1);
    }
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
    panic!("the window never reached the state the test waits for");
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

fn focused(runtime: &Runtime<State>) -> Option<String> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.focused)
        .and_then(|element| element.key)
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn key(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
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
}

fn open_compose(runtime: &mut Runtime<State>, project: &str, title: &str, body: &str) {
    runtime.update(|state, _| {
        state.file_issue_in(project);
        let compose = state.issue_compose.as_mut().expect("the compose opens");
        compose.title = TextEdit::new(title);
        compose.body = TextEdit::new(body);
    });
    runtime.frame(0.0);
    settle(runtime);
}

#[test]
fn compose_disclosure_sends_only_set_fields_and_keeps_every_value_on_refusal() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1200.0));
    open_compose(&mut runtime, "p1", "Bound the backoff", "From the thread");
    assert!(has(&runtime, "issue-compose-details-toggle"));
    assert!(!has(&runtime, "issue-compose-priority"));
    assert_eq!(
        element(&runtime, "issue-compose-details-toggle").label.as_deref(),
        Some("More fields")
    );

    click(&mut runtime, "issue-compose-details-toggle");
    assert!(has(&runtime, "issue-compose-priority"));
    assert!(has(&runtime, "issue-compose-labels"));
    assert!(has(&runtime, "issue-compose-pr-url"));
    assert!(has(&runtime, "issue-compose-assignee-toggle"));
    assert!(has(&runtime, "issue-compose-dispatch-toggle"));
    assert!(has(&runtime, "issue-compose-thread-toggle"));
    let toggles = shown(&runtime);
    assert!(!toggles.contains("Other"), "a specialist outside the project is not offered");
    assert!(!toggles.contains("Unassigned") || element(&runtime, "issue-compose-assignee-toggle").label.as_deref() == Some("Assignee: Unassigned"));

    click(&mut runtime, "issue-compose-priority-high");
    click(&mut runtime, "issue-compose-labels");
    type_text(&mut runtime, "bug, ui");
    click(&mut runtime, "issue-compose-pr-url");
    type_text(&mut runtime, FIXTURE_PULL_URL);
    click(&mut runtime, "issue-compose-assignee-toggle");
    click(&mut runtime, "issue-compose-assignee-q");
    click(&mut runtime, "issue-compose-dispatch-toggle");
    click(&mut runtime, "issue-compose-dispatch-d1");
    click(&mut runtime, "issue-compose-thread-toggle");
    click(&mut runtime, "issue-compose-thread-t1");
    assert_eq!(
        element(&runtime, "issue-compose-assignee-toggle").label.as_deref(),
        Some("Assignee: Quality")
    );
    assert_eq!(
        element(&runtime, "issue-compose-details-toggle").label.as_deref(),
        Some("Fewer fields")
    );

    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| state.issue_compose.is_none());
    let calls = fake.filed.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let (project, _, fields) = &calls[0];
    assert_eq!(project, "p1");
    assert_eq!(fields.title, "Bound the backoff");
    assert_eq!(fields.description, "From the thread");
    assert_eq!(fields.priority, Some(IssuePriority::High));
    assert_eq!(fields.labels, ["bug", "ui"]);
    assert_eq!(fields.assignee.as_deref(), Some("q"));
    assert_eq!(fields.pull_request.as_deref(), Some(FIXTURE_PULL_URL));
    assert_eq!(fields.dispatch.as_deref(), Some("d1"));
    assert_eq!(fields.thread.as_deref(), Some("t1"));
    drop(calls);
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("p1/i-new"));
    assert!(runtime.state.issue_pin.is_none(), "the cross-project list stays reachable");

    open_compose(&mut runtime, "p1", "Bound the backoff", "From the thread");
    click(&mut runtime, "issue-compose-details-toggle");
    click(&mut runtime, "issue-compose-priority-medium");
    click(&mut runtime, "issue-compose-labels");
    type_text(&mut runtime, "bug");
    *fake.file_failure.lock().unwrap() =
        Some("project p1 refuses: the issue store is read-only".into());
    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| {
        state
            .issue_compose
            .as_ref()
            .and_then(|compose| compose.error.as_deref())
            == Some("project p1 refuses: the issue store is read-only")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    let compose = runtime.state.issue_compose.as_ref().expect("the compose stays open");
    assert_eq!(compose.title.text, "Bound the backoff");
    assert_eq!(compose.body.text, "From the thread");
    assert_eq!(compose.priority, Some(IssuePriority::Medium));
    assert_eq!(compose.labels.text, "bug");
    assert!(shown(&runtime).contains("the issue store is read-only"));
    *fake.file_failure.lock().unwrap() = None;
    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| state.issue_compose.is_none());
    let calls = fake.filed.lock().unwrap();
    assert_eq!(calls.len(), 3, "the refused attempt and the retry both reached the route");
    for refused_or_retried in [&calls[1], &calls[2]] {
        assert_eq!(refused_or_retried.2.priority, Some(IssuePriority::Medium));
        assert_eq!(refused_or_retried.2.labels, ["bug"]);
        assert_eq!(refused_or_retried.2.assignee, None);
        assert_eq!(refused_or_retried.2.pull_request, None);
        assert_eq!(refused_or_retried.2.dispatch, None);
        assert_eq!(refused_or_retried.2.thread, None);
    }
}

#[test]
fn compose_rejects_a_bad_pull_url_locally_and_sends_nothing() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1200.0));
    open_compose(&mut runtime, "p1", "Bound the backoff", "");
    click(&mut runtime, "issue-compose-details-toggle");
    click(&mut runtime, "issue-compose-pr-url");
    type_text(&mut runtime, "not a pull request");
    click(&mut runtime, "issue-compose-submit");
    runtime.frame(0.0);
    let compose = runtime.state.issue_compose.as_ref().expect("the compose stays open");
    assert_eq!(
        compose.error.as_deref(),
        Some("Enter a pull request URL like https://github.com/owner/repo/pull/12.")
    );
    assert_eq!(compose.pull_request.text, "not a pull request");
    assert!(fake.filed.lock().unwrap().is_empty());
}

#[test]
fn compose_sends_only_title_and_description_when_no_optional_field_is_set() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    open_compose(&mut runtime, "p1", "Plain issue", "Just the basics");
    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| state.issue_compose.is_none());
    let calls = fake.filed.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let fields = &calls[0].2;
    assert_eq!(fields.title, "Plain issue");
    assert_eq!(fields.description, "Just the basics");
    assert_eq!(fields.priority, None);
    assert!(fields.labels.is_empty());
    assert_eq!(fields.assignee, None);
    assert_eq!(fields.pull_request, None);
    assert_eq!(fields.dispatch, None);
    assert_eq!(fields.thread, None);
}

#[test]
fn issue_detail_draws_priority_labels_chips_and_unreadable_github_honestly() {
    let runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    let text = shown(&runtime);
    assert_eq!(
        element(&runtime, "issues-detail-priority-value").text.as_deref(),
        Some("High")
    );
    assert_eq!(
        element(&runtime, "issues-detail-label-0-text").text.as_deref(),
        Some("bug")
    );
    assert_eq!(
        element(&runtime, "issues-detail-label-1-text").text.as_deref(),
        Some("nightly")
    );
    assert!(has(&runtime, "issues-detail-chips"));
    assert_eq!(
        element(&runtime, "issues-detail-pull-0-label").text.as_deref(),
        Some("charliemartin0/monkey#84")
    );
    assert_eq!(
        element(&runtime, "issues-detail-pull-0-state").text.as_deref(),
        Some("Draft")
    );
    assert_eq!(
        element(&runtime, "issues-detail-pull-0-verdict").text.as_deref(),
        Some("Checks failing")
    );
    assert_eq!(
        element(&runtime, "issues-detail-pull-1-label").text.as_deref(),
        Some("acme/private#9")
    );
    assert_eq!(
        element(&runtime, "issues-detail-pull-1-error").text.as_deref(),
        Some("Could not read from GitHub: gh is not logged in; run `gh auth login` on this machine")
    );
    assert!(!has(&runtime, "issue-pull-request"), "the chip replaces the legacy single button");
    assert!(has(&runtime, "issues-detail-dispatches"));
    assert_eq!(
        element(&runtime, "issues-detail-dispatch-0-state").text.as_deref(),
        Some("settled")
    );
    assert_eq!(
        element(&runtime, "issues-detail-dispatch-0-summary").text.as_deref(),
        Some("Bound the retry backoff and documented the cap")
    );
    assert_eq!(
        element(&runtime, "issues-detail-dispatch-1-state").text.as_deref(),
        Some("working")
    );
    assert!(has(&runtime, "issues-detail-threads"));
    assert!(has(&runtime, "issues-detail-thread-0-button"));
    assert!(has(&runtime, "issues-detail-thread-0-unread"));
    assert!(!text.contains("null"), "no raw null placeholder is drawn: {text}");
}

#[test]
fn chips_open_the_pr_pane_dispatch_detail_and_thread() {
    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    click(&mut runtime, "issues-detail-pull-0");
    assert_eq!(runtime.state.active_pull.as_deref(), Some(FIXTURE_PULL_URL));
    assert!(has(&runtime, "pr-detail"));

    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    click(&mut runtime, "issues-detail-pull-1");
    assert_eq!(
        runtime.state.active_pull.as_deref(),
        Some("https://github.com/acme/private/pull/9"),
        "an unreadable chip still opens its PR pane"
    );

    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    click(&mut runtime, "issues-detail-dispatch-0-button");
    assert!(runtime.state.dispatch_diff.is_some(), "the dispatch chip opens its detail");
    assert_eq!(
        runtime.state.dispatch_diff.as_ref().map(|pane| pane.dispatch.as_str()),
        Some("dispatch-1")
    );

    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    click(&mut runtime, "issues-detail-thread-1-button");
    assert_eq!(runtime.state.thread, "py-thread", "the thread chip opens that conversation");
}

#[test]
fn legacy_issue_detail_shows_no_placeholders_and_keeps_the_pull_request_action() {
    let mut runtime = demo_scene(demo::pr_issue_link_fixture_scene, (1440.0, 900.0));
    assert!(!has(&runtime, "issues-detail-priority"));
    assert!(!has(&runtime, "issues-detail-labels"));
    assert!(!has(&runtime, "issues-detail-chips"));
    assert!(has(&runtime, "issue-pull-request"));
    click(&mut runtime, "issue-pull-request");
    assert_eq!(runtime.state.active_pull.as_deref(), Some(FIXTURE_PULL_URL));
}

#[test]
fn issue_detail_refusal_keeps_the_list_copy_and_shows_the_daemon_words() {
    let fake = Arc::new(Fake::new());
    *fake.detail_failure.lock().unwrap() =
        Some("GET /issues/p1/i1 failed: the issue store is read-only".into());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 900.0));
    runtime.update(|state, _| {
        state.open_issue("p1/i1");
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| {
        state.issue_detail_error.as_deref()
            == Some("GET /issues/p1/i1 failed: the issue store is read-only")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    assert_eq!(
        fake.details.lock().unwrap().as_slice(),
        [("p1".to_string(), "i1".to_string())],
        "the detail read uses the canonical project and issue"
    );
    assert_eq!(
        element(&runtime, "issues-detail-title").text.as_deref(),
        Some("First issue")
    );
    assert_eq!(
        element(&runtime, "issues-detail-refresh-error").text.as_deref(),
        Some("GET /issues/p1/i1 failed: the issue store is read-only")
    );
}

#[test]
fn pr_pane_links_back_to_issues_across_projects() {
    let mut runtime = demo_scene(demo::pr_issues_fixture_scene, (1440.0, 1200.0));
    assert!(has(&runtime, "pr-issues"));
    assert_eq!(
        element(&runtime, "pr-issue-0-title").text.as_deref(),
        Some("Incorrect 🌟 handling in the nightly sweep summary line")
    );
    assert_eq!(
        element(&runtime, "pr-issue-0-project").text.as_deref(),
        Some("monkey")
    );
    assert_eq!(
        element(&runtime, "pr-issue-1-title").text.as_deref(),
        Some("Send the receipt after the retry settles")
    );
    assert_eq!(
        element(&runtime, "pr-issue-1-status").text.as_deref(),
        Some("Todo")
    );
    click(&mut runtime, "pr-issue-1");
    assert_eq!(runtime.state.active_pull, None);
    assert_eq!(
        runtime.state.selected_issue.as_deref(),
        Some("billing/01m9other001")
    );
    assert_eq!(
        element(&runtime, "issues-detail-title").text.as_deref(),
        Some("Send the receipt after the retry settles")
    );
    assert_eq!(
        element(&runtime, "issues-detail-project").text.as_deref(),
        Some("in billing")
    );
}

#[test]
fn dispatch_work_and_issue_rows_link_back_through_qualified_ids() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    runtime.update(|state, _| {
        state.page = Page::Thread;
        state.thread = "t1".into();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(has(&runtime, "part-dispatch-turn-0-issue-link"));
    click(&mut runtime, "part-dispatch-turn-0-issue-link");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("p1/i1"));
    assert!(runtime.state.issues_open);
    assert_eq!(
        element(&runtime, "issues-detail-title").text.as_deref(),
        Some("First issue")
    );

    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    runtime.update(|state, _| {
        state.page = Page::Work;
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "work-issue-i2-priority").text.as_deref(), Some("Urgent"));
    assert!(has(&runtime, "work-issue-i2-labels"));
    assert!(has(&runtime, "work-issue-i2-label-0"));
    click(&mut runtime, "work-issue-i2");
    assert_eq!(runtime.state.page, Page::Home, "a Work issue opens Home's issues pane");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("billing/i2"));
    assert!(runtime.state.issues_open);
    assert_eq!(
        element(&runtime, "issues-detail-project").text.as_deref(),
        Some("in billing")
    );
    pump(&mut runtime, |state| {
        state.issue_detail_error.is_none()
            && fake.details.lock().unwrap().contains(&("billing".into(), "i2".into()))
    });
    assert!(fake.details.lock().unwrap().contains(&("billing".into(), "i2".into())));
}

#[test]
fn cross_project_list_pins_filters_clears_and_opens_canonical_detail() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    runtime.update(|state, _| {
        state.open_project_issues("p1");
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(has(&runtime, "issues-row-i1"));
    assert!(!has(&runtime, "issues-row-i2"), "the pinned project hides another project's issue");
    assert!(has(&runtime, "issues-scope"));
    assert!(!has(&runtime, "issues-project-scope"));
    assert!(!has(&runtime, "issues-row-i1-project"), "a pinned row needs no project tag");

    click(&mut runtime, "issues-scope");
    assert_eq!(runtime.state.issue_pin, None);
    assert!(has(&runtime, "issues-row-i1"));
    assert!(has(&runtime, "issues-row-i2"));
    assert_eq!(
        element(&runtime, "issues-row-i1-project").text.as_deref(),
        Some("demo")
    );
    assert_eq!(
        element(&runtime, "issues-row-i2-project").text.as_deref(),
        Some("billing")
    );
    assert_eq!(
        element(&runtime, "issues-project-scope").text.as_deref(),
        Some("All projects")
    );

    click(&mut runtime, "issues-row-i2");
    pump(&mut runtime, |state| {
        state.selected_issue.as_deref() == Some("billing/i2")
            && fake.details.lock().unwrap().contains(&("billing".into(), "i2".into()))
    });
    runtime.invalidate();
    runtime.frame(0.0);
    assert_eq!(
        element(&runtime, "issues-detail-project").text.as_deref(),
        Some("in billing")
    );
    assert_eq!(
        element(&runtime, "issues-detail-priority-value").text.as_deref(),
        Some("Urgent")
    );
    assert_eq!(
        element(&runtime, "issues-detail-label-0-text").text.as_deref(),
        Some("billing")
    );

    click(&mut runtime, "issues-detail-status");
    click(&mut runtime, "issues-status-in_review");
    pump(&mut runtime, |state| {
        state
            .snapshot
            .issues
            .iter()
            .find(|known| known.qualified() == "billing/i2")
            .is_some_and(|known| known.status == Status::InReview)
    });
    assert_eq!(
        fake.statuses.lock().unwrap().last().cloned(),
        Some(("billing".into(), "i2".into(), "in_review".into())),
        "status moves use the issue's own project"
    );
}

#[test]
fn compose_and_chips_are_keyboard_reachable() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1200.0));
    open_compose(&mut runtime, "p1", "Keyboard issue", "");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..80 {
        key(&mut runtime, Key::Tab);
        if let Some(focus) = focused(&runtime) {
            seen.insert(focus);
        }
        if seen.contains("issue-compose-details-toggle") {
            break;
        }
    }
    assert!(seen.contains("issue-compose-details-toggle"), "{seen:?}");
    key(&mut runtime, Key::Enter);
    assert!(has(&runtime, "issue-compose-priority-high"));
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..120 {
        key(&mut runtime, Key::Tab);
        if let Some(focus) = focused(&runtime) {
            seen.insert(focus);
        }
        if seen.contains("issue-compose-priority-high")
            && seen.contains("issue-compose-labels")
            && seen.contains("issue-compose-pr-url")
            && seen.contains("issue-compose-submit")
        {
            break;
        }
    }
    assert!(seen.contains("issue-compose-priority-high"), "{seen:?}");
    assert!(seen.contains("issue-compose-labels"), "{seen:?}");
    assert!(seen.contains("issue-compose-pr-url"), "{seen:?}");
    assert!(seen.contains("issue-compose-submit"), "{seen:?}");

    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..160 {
        key(&mut runtime, Key::Tab);
        if let Some(focus) = focused(&runtime) {
            seen.insert(focus);
        }
        if seen.contains("issues-detail-pull-0")
            && seen.contains("issues-detail-pull-1")
            && seen.contains("issues-detail-dispatch-0-button")
            && seen.contains("issues-detail-thread-0-button")
        {
            break;
        }
    }
    assert!(seen.contains("issues-detail-pull-0"), "{seen:?}");
    assert!(seen.contains("issues-detail-pull-1"), "{seen:?}");
    assert!(seen.contains("issues-detail-dispatch-0-button"), "{seen:?}");
    assert!(seen.contains("issues-detail-thread-0-button"), "{seen:?}");
}
