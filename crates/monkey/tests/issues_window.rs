//! The issue window surface: enriched compose, linked chips with honest GitHub failures,
//! reverse links from pull requests and dispatches, and cross-project navigation.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::demo::{self, FIXTURE_PULL_URL};
use monkey::state::{
    Backend, BotKind, BotView, CaptainView, ConversationDispatch, EntryView, HomeIssue, HomeProject,
    HomeView, IssueChanges, IssueCommentView, IssueCreate, IssuePriority, IssueView, Link, LiveReply,
    LiveView, Page, PartView, ProjectView, Snapshot, State, Status, ThreadBrief, ThreadView,
    ToolOutput, TurnState,
};
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};

struct Fake {
    snapshot: Mutex<Snapshot>,
    filed: Mutex<Vec<(String, Option<String>, IssueCreate)>>,
    details: Mutex<Vec<(String, String)>>,
    statuses: Mutex<Vec<(String, String, String)>>,
    edits: Mutex<Vec<(String, String, IssueChanges)>>,
    comments: Mutex<Vec<(String, String, String, String)>>,
    file_failure: Mutex<Option<String>>,
    detail_failure: Mutex<Option<String>>,
    edit_failure: Mutex<Option<String>>,
    comment_failure: Mutex<Option<String>>,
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
                        exit_code: None, duration_ms: None,
                        status: None,
                    }],
                    route: None,
                    reply_to: None,
                    duration_ms: None,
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
            edits: Mutex::new(Vec::new()),
            comments: Mutex::new(Vec::new()),
            file_failure: Mutex::new(None),
            detail_failure: Mutex::new(None),
            edit_failure: Mutex::new(None),
            comment_failure: Mutex::new(None),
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

    fn edit_issue(
        &self,
        project: &str,
        issue: &str,
        changes: &IssueChanges,
    ) -> Result<IssueView, String> {
        self.edits.lock().unwrap().push((
            project.to_string(),
            issue.to_string(),
            changes.clone(),
        ));
        if let Some(refusal) = self.edit_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let mut guard = self.snapshot.lock().unwrap();
        let found = guard
            .issues
            .iter_mut()
            .find(|known| {
                known.matches_key(issue)
                    && (project.is_empty() || known.project.is_empty() || known.project == project)
            })
            .ok_or_else(|| format!("no issue {issue}"))?;
        if let Some(title) = &changes.title {
            found.title = title.clone();
        }
        if let Some(description) = &changes.description {
            found.body = description.clone();
        }
        if let Some(status) = &changes.status {
            found.status = Status::parse(status);
        }
        if let Some(assignee) = &changes.assignee {
            found.assignee = assignee.clone();
        }
        if let Some(priority) = &changes.priority {
            found.priority = *priority;
        }
        if let Some(labels) = &changes.labels {
            found.labels = labels.clone();
        }
        if let Some(pull_request) = &changes.pull_request {
            found.pull_request = pull_request.clone();
        }
        if let Some(dispatch) = &changes.dispatch {
            found.dispatch = dispatch.clone();
        }
        if let Some(thread) = &changes.thread {
            found.thread = thread.clone();
        }
        Ok(found.clone())
    }

    fn comment_issue(
        &self,
        project: &str,
        issue: &str,
        bot: &str,
        body: &str,
    ) -> Result<IssueView, String> {
        self.comments.lock().unwrap().push((
            project.to_string(),
            issue.to_string(),
            bot.to_string(),
            body.to_string(),
        ));
        if let Some(refusal) = self.comment_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let mut guard = self.snapshot.lock().unwrap();
        let found = guard
            .issues
            .iter_mut()
            .find(|known| {
                known.matches_key(issue)
                    && (project.is_empty() || known.project.is_empty() || known.project == project)
            })
            .ok_or_else(|| format!("no issue {issue}"))?;
        found.comments.push(IssueCommentView {
            id: format!("c{}", found.comments.len() + 1),
            bot: bot.to_string(),
            at: "10:15".to_string(),
            body: body.to_string(),
            dispatch: None,
        });
        Ok(found.clone())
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
    assert!(has(&runtime, "issue-compose-chip-status"));
    assert!(has(&runtime, "issue-compose-chip-priority"));
    assert!(has(&runtime, "issue-compose-chip-assignee"));
    assert!(has(&runtime, "issue-compose-chip-labels"));
    assert!(has(&runtime, "issue-compose-add-property"));
    assert!(!has(&runtime, "issue-compose-priority"));
    assert!(!has(&runtime, "issue-compose-pr-url"));
    assert_eq!(
        element(&runtime, "issue-compose-details-toggle").label.as_deref(),
        Some("More fields")
    );
    assert_eq!(
        element(&runtime, "issue-compose-chip-status").label.as_deref(),
        Some("Change status, Todo")
    );
    assert_eq!(
        element(&runtime, "issue-compose-chip-priority").label.as_deref(),
        Some("Change priority, None")
    );
    assert_eq!(
        element(&runtime, "issue-compose-chip-assignee").label.as_deref(),
        Some("Change assignee, Unassigned")
    );
    assert_eq!(
        element(&runtime, "issue-compose-chip-labels").label.as_deref(),
        Some("Change labels, Labels")
    );

    click(&mut runtime, "issue-compose-details-toggle");
    assert!(has(&runtime, "issue-compose-pr-url"));
    assert!(has(&runtime, "issue-compose-dispatch-toggle"));
    assert!(has(&runtime, "issue-compose-thread-toggle"));
    assert!(!has(&runtime, "issue-compose-priority"), "priority lives in its popover now");
    let toggles: String = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("issue-compose-")))
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!toggles.contains("Other"), "a specialist outside the project is not offered");

    click(&mut runtime, "issue-compose-chip-priority");
    assert!(has(&runtime, "issues-property-popover"));
    click(&mut runtime, "issue-compose-priority-high");
    assert!(!has(&runtime, "issues-property-popover"));
    assert_eq!(
        element(&runtime, "issue-compose-chip-priority").label.as_deref(),
        Some("Change priority, High")
    );

    click(&mut runtime, "issue-compose-chip-labels");
    click(&mut runtime, "issue-compose-labels-input");
    type_text(&mut runtime, "  bug  ");
    key(&mut runtime, Key::Enter);
    type_text(&mut runtime, "ui");
    key(&mut runtime, Key::Enter);
    key(&mut runtime, Key::Escape);
    assert!(!has(&runtime, "issues-property-popover"));
    assert_eq!(
        element(&runtime, "issue-compose-chip-labels").label.as_deref(),
        Some("Change labels, bug +1")
    );

    click(&mut runtime, "issue-compose-pr-url");
    type_text(&mut runtime, FIXTURE_PULL_URL);
    click(&mut runtime, "issue-compose-chip-assignee");
    let assignee_text: String = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("issue-compose-assignee-")))
        .filter_map(|element| element.text.or(element.label))
        .collect::<Vec<_>>()
        .join("
");
    assert!(!assignee_text.contains("Other"), "a specialist outside the project is not offered");
    click(&mut runtime, "issue-compose-assignee-q");
    assert_eq!(
        element(&runtime, "issue-compose-chip-assignee").label.as_deref(),
        Some("Change assignee, Quality")
    );
    click(&mut runtime, "issue-compose-dispatch-toggle");
    click(&mut runtime, "issue-compose-dispatch-d1");
    click(&mut runtime, "issue-compose-thread-toggle");
    click(&mut runtime, "issue-compose-thread-t1");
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
    assert_eq!(fields.status, None);
    drop(calls);
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("p1/i-new"));
    assert!(runtime.state.issue_pin.is_none(), "the cross-project list stays reachable");

    open_compose(&mut runtime, "p1", "Bound the backoff", "From the thread");
    click(&mut runtime, "issue-compose-chip-priority");
    click(&mut runtime, "issue-compose-priority-medium");
    click(&mut runtime, "issue-compose-chip-labels");
    click(&mut runtime, "issue-compose-labels-input");
    type_text(&mut runtime, "bug");
    key(&mut runtime, Key::Enter);
    key(&mut runtime, Key::Escape);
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
    assert_eq!(compose.labels, ["bug"]);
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
        element(&runtime, "issues-detail-labels-value").text.as_deref(),
        Some("bug +1")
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
    assert_eq!(
        element(&runtime, "issues-detail-priority-value").text.as_deref(),
        Some("None")
    );
    assert_eq!(
        element(&runtime, "issues-detail-labels-value").text.as_deref(),
        Some("Labels")
    );
    assert_eq!(
        element(&runtime, "issues-detail-assignee-value").text.as_deref(),
        Some("Unassigned")
    );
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
        element(&runtime, "issues-detail-labels-value").text.as_deref(),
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
    let edits = fake.edits.lock().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].0, "billing", "status edits use the issue's own project");
    assert_eq!(edits[0].1, "i2");
    assert_eq!(edits[0].2.status.as_deref(), Some("in_review"));
    assert_eq!(edits[0].2.priority, None, "only the changed key travels");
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
        if seen.contains("issue-compose-submit") {
            break;
        }
    }
    for wanted in [
        "issue-compose-chip-status",
        "issue-compose-chip-priority",
        "issue-compose-chip-assignee",
        "issue-compose-chip-labels",
        "issue-compose-add-property",
        "issue-compose-details-toggle",
        "issue-compose-create-more",
        "issue-compose-submit",
    ] {
        assert!(seen.contains(wanted), "{wanted} in {seen:?}");
    }
    click(&mut runtime, "issue-compose-chip-priority");
    assert!(has(&runtime, "issues-property-popover"));
    let mut reached_option = false;
    for _ in 0..20 {
        key(&mut runtime, Key::Tab);
        if focused(&runtime).as_deref() == Some("issue-compose-priority-high") {
            reached_option = true;
            break;
        }
    }
    assert!(reached_option, "Tab reaches the priority options");
    key(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.issue_compose.as_ref().unwrap().priority, Some(IssuePriority::High));
    click(&mut runtime, "issue-compose-details-toggle");
    assert!(has(&runtime, "issue-compose-pr-url"));

    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1200.0));
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        key(&mut runtime, Key::Tab);
        if let Some(focus) = focused(&runtime) {
            seen.insert(focus);
        }
        if seen.contains("issues-detail-pull-0")
            && seen.contains("issues-detail-pull-1")
            && seen.contains("issues-detail-dispatch-0-button")
            && seen.contains("issues-detail-thread-0-button")
            && seen.contains("issue-comment-field")
            && seen.contains("issue-comment-submit")
        {
            break;
        }
    }
    assert!(seen.contains("issues-detail-status"), "{seen:?}");
    assert!(seen.contains("issues-detail-priority"), "{seen:?}");
    assert!(seen.contains("issues-detail-assignee"), "{seen:?}");
    assert!(seen.contains("issues-detail-labels"), "{seen:?}");
    assert!(seen.contains("issues-detail-pull-0"), "{seen:?}");
    assert!(seen.contains("issues-detail-pull-1"), "{seen:?}");
    assert!(seen.contains("issues-detail-dispatch-0-button"), "{seen:?}");
    assert!(seen.contains("issues-detail-thread-0-button"), "{seen:?}");
    assert!(seen.contains("issue-comment-field"), "{seen:?}");
    assert!(seen.contains("issue-comment-submit"), "{seen:?}");
}

fn open_fake_issue(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|state, _| state.open_issue(key));
    runtime.frame(0.0);
    settle(runtime);
    pump(runtime, |state| {
        state.issue_detail_error.is_some()
            || state
                .selected_issue
                .as_deref()
                .and_then(|selected| state.issue_by_key(selected))
                .is_some_and(|issue| !issue.title.is_empty())
    });
    runtime.invalidate();
    runtime.frame(0.0);
}

#[test]
fn property_popovers_check_the_current_value_send_only_the_changed_key_and_keep_state_on_refusal() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    open_fake_issue(&mut runtime, "p1/i1");
    assert_eq!(
        element(&runtime, "issues-detail-status").label.as_deref(),
        Some("Change status, In progress")
    );
    assert_eq!(
        element(&runtime, "issues-detail-priority").label.as_deref(),
        Some("Change priority, High")
    );
    assert_eq!(
        element(&runtime, "issues-detail-labels").label.as_deref(),
        Some("Change labels, bug")
    );
    assert_eq!(
        element(&runtime, "issues-detail-assignee").label.as_deref(),
        Some("Change assignee, Unassigned")
    );
    assert!(
        element(&runtime, "issues-detail-status")
            .help
            .as_deref()
            .is_some_and(|help| help.starts_with("Change status")),
        "the chip's tooltip names its action"
    );

    click(&mut runtime, "issues-detail-status");
    assert!(has(&runtime, "issues-property-popover"));
    assert_eq!(
        element(&runtime, "issues-detail-status").expanded,
        Some(true),
        "the open chip says so"
    );
    assert!(has(&runtime, "issues-status-in_progress-check"), "the current value is checked");
    assert!(!has(&runtime, "issues-status-done-check"));
    key(&mut runtime, Key::Escape);
    assert!(!has(&runtime, "issues-property-popover"));
    assert_eq!(element(&runtime, "issues-detail-status").expanded, Some(false));

    click(&mut runtime, "issues-detail-status");
    click(&mut runtime, "issues-detail-title");
    assert!(!has(&runtime, "issues-property-popover"), "a press outside closes it");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("p1/i1"));

    click(&mut runtime, "issues-detail-priority");
    assert!(has(&runtime, "issues-priority-high-check"));
    click(&mut runtime, "issues-priority-medium");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    let edits = fake.edits.lock().unwrap().clone();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].0, "p1");
    assert_eq!(edits[0].1, "i1");
    assert_eq!(edits[0].2.priority, Some(Some(IssuePriority::Medium)));
    assert_eq!(edits[0].2.status, None, "only the changed key travels");
    assert_eq!(edits[0].2.assignee, None);
    assert_eq!(edits[0].2.labels, None);
    assert_eq!(
        element(&runtime, "issues-detail-priority").label.as_deref(),
        Some("Change priority, Medium")
    );

    click(&mut runtime, "issues-detail-assignee");
    assert!(has(&runtime, "issues-assignee-none-check"));
    click(&mut runtime, "issues-assignee-q");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().last().unwrap().2.assignee,
        Some(Some("q".to_string()))
    );
    assert_eq!(
        element(&runtime, "issues-detail-assignee").label.as_deref(),
        Some("Change assignee, Quality")
    );
    click(&mut runtime, "issues-detail-assignee");
    assert!(has(&runtime, "issues-assignee-q-check"));
    click(&mut runtime, "issues-assignee-none");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().last().unwrap().2.assignee,
        Some(None),
        "Unassigned clears the assignee through the edit route"
    );
    assert_eq!(
        element(&runtime, "issues-detail-assignee").label.as_deref(),
        Some("Change assignee, Unassigned")
    );

    click(&mut runtime, "issues-detail-labels");
    assert!(has(&runtime, "issues-labels-input"));
    click(&mut runtime, "issues-labels-input");
    type_text(&mut runtime, "   ");
    key(&mut runtime, Key::Enter);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().len(),
        3,
        "blank input sends nothing"
    );
    type_text(&mut runtime, "  ui  ");
    key(&mut runtime, Key::Enter);
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().last().unwrap().2.labels,
        Some(vec!["bug".to_string(), "ui".to_string()]),
        "a typed label is trimmed and appended"
    );
    assert_eq!(runtime.state.issue_label_input.text, "", "the input clears after adding");
    click(&mut runtime, "issues-labels-input");
    type_text(&mut runtime, "bug");
    key(&mut runtime, Key::Enter);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().len(),
        4,
        "a duplicate label sends nothing"
    );
    click(&mut runtime, "issues-detail-label-option-1");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().last().unwrap().2.labels,
        Some(vec!["bug".to_string()])
    );
    click(&mut runtime, "issues-detail-label-option-0");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(
        fake.edits.lock().unwrap().last().unwrap().2.labels,
        Some(Vec::<String>::new()),
        "removing the last label sends [] to clear it"
    );
    key(&mut runtime, Key::Escape);
    assert_eq!(
        element(&runtime, "issues-detail-labels").label.as_deref(),
        Some("Change labels, Labels")
    );
    assert_eq!(runtime.state.issue_edit_error, None);

    *fake.edit_failure.lock().unwrap() =
        Some("POST /issues/p1/i1/edit refused: the store is read-only".into());
    click(&mut runtime, "issues-detail-priority");
    click(&mut runtime, "issues-priority-low");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(
        element(&runtime, "issues-detail-priority").label.as_deref(),
        Some("Change priority, Medium"),
        "a refusal keeps the current value"
    );
    assert_eq!(
        element(&runtime, "issues-detail-edit-error").text.as_deref(),
        Some("POST /issues/p1/i1/edit refused: the store is read-only")
    );
    assert!(fake
        .snapshot
        .lock()
        .unwrap()
        .issues
        .iter()
        .find(|issue| issue.id == "i1")
        .is_some_and(|issue| issue.priority == Some(IssuePriority::Medium)));
    *fake.edit_failure.lock().unwrap() = None;
    click(&mut runtime, "issues-detail-priority");
    click(&mut runtime, "issues-priority-low");
    pump(&mut runtime, |state| !state.issue_edit_busy);
    settle(&mut runtime);
    assert_eq!(runtime.state.issue_edit_error, None);
}

#[test]
fn the_add_property_menu_offers_the_four_wire_properties_and_swaps_to_the_chosen_popover() {
    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1000.0));
    click(&mut runtime, "issues-detail-add-property");
    assert!(has(&runtime, "issues-add-property-menu"));
    for kind in ["status", "priority", "assignee", "labels"] {
        assert!(
            has(&runtime, &format!("issues-add-property-{kind}")),
            "the add menu lists {kind}"
        );
    }
    assert!(!has(&runtime, "issues-property-popover"));
    click(&mut runtime, "issues-add-property-labels");
    assert!(!has(&runtime, "issues-add-property-menu"));
    assert!(has(&runtime, "issues-property-popover"));
    assert!(has(&runtime, "issues-labels-input"));
}

#[test]
fn property_shortcuts_open_popovers_only_on_the_focused_detail_without_a_text_field() {
    let mut runtime = demo_scene(demo::issue_detail_chips_fixture_scene, (1440.0, 1000.0));
    for (letter, expectation) in [
        ("s", "Status"),
        ("p", "Priority"),
        ("a", "Assignee"),
        ("l", "Labels"),
    ] {
        click(&mut runtime, "issues-detail-tab");
        key(&mut runtime, Key::Text(letter.into()));
        let open = runtime.state.issue_popover.as_ref().unwrap_or_else(|| panic!(
            "the {letter} shortcut opens its popover; focused={:?} compose={} issues_open={} page={:?} selected={:?}",
            focused(&runtime),
            runtime.state.issue_compose.is_some(),
            runtime.state.issues_open,
            runtime.state.page,
            runtime.state.selected_issue
        ));
        assert_eq!(open.kind.label(), expectation);
        key(&mut runtime, Key::Escape);
        assert!(runtime.state.issue_popover.is_none());
    }

    click(&mut runtime, "issue-comment-field");
    key(&mut runtime, Key::Text("s".into()));
    assert!(runtime.state.issue_popover.is_none(), "typing s in the composer never steals it");
    assert!(runtime.state.issue_comment.text.contains('s'));

    let mut runtime = demo_scene(demo::issues_rows_fixture_scene, (1440.0, 1000.0));
    click(&mut runtime, "issues-list-tab");
    key(&mut runtime, Key::Text("s".into()));
    assert!(runtime.state.issue_popover.is_none(), "no detail is focused in the list");
}

#[test]
fn the_new_issue_modal_escape_requires_a_second_press_only_when_content_would_be_lost() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    open_compose(&mut runtime, "p1", "", "");
    assert!(has(&runtime, "issue-modal-layer"));
    assert!(has(&runtime, "issue-compose-breadcrumb"));
    assert_eq!(
        element(&runtime, "issue-compose-breadcrumb").text.as_deref(),
        Some("demo › New issue")
    );
    key(&mut runtime, Key::Escape);
    assert!(runtime.state.issue_compose.is_none(), "an empty modal closes at once");

    open_compose(&mut runtime, "p1", "Keep me", "Some body");
    key(&mut runtime, Key::Escape);
    assert!(runtime.state.issue_compose.is_some(), "the first Escape keeps typed words");
    assert!(runtime.state.issue_compose.as_ref().unwrap().escape_armed);
    assert!(has(&runtime, "issue-compose-discard-hint"));
    key(&mut runtime, Key::Escape);
    assert!(
        runtime.state.issue_compose.is_none(),
        "the second Escape discards: armed={:?} focused={:?}",
        runtime.state.issue_compose.as_ref().map(|compose| compose.escape_armed),
        focused(&runtime)
    );

    open_compose(&mut runtime, "p1", "Keep me", "Some body");
    click(&mut runtime, "issue-compose-cancel");
    assert!(runtime.state.issue_compose.is_none(), "Cancel always closes");
}

#[test]
fn create_more_keeps_the_modal_open_clears_the_form_and_a_refusal_keeps_every_value() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1200.0));
    open_compose(&mut runtime, "p1", "First issue", "First body");
    click(&mut runtime, "issue-compose-chip-status");
    click(&mut runtime, "issues-status-in_review");
    click(&mut runtime, "issue-compose-chip-priority");
    click(&mut runtime, "issue-compose-priority-high");
    click(&mut runtime, "issue-compose-chip-labels");
    click(&mut runtime, "issue-compose-labels-input");
    type_text(&mut runtime, "ui");
    key(&mut runtime, Key::Enter);
    key(&mut runtime, Key::Escape);
    click(&mut runtime, "issue-compose-chip-assignee");
    click(&mut runtime, "issue-compose-assignee-q");
    assert_eq!(
        element(&runtime, "issue-compose-chip-status").label.as_deref(),
        Some("Change status, In review")
    );
    click(&mut runtime, "issue-compose-create-more");
    assert!(has(&runtime, "issue-compose-create-more-check"));

    *fake.file_failure.lock().unwrap() = Some("filing refused: read-only".into());
    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| {
        state
            .issue_compose
            .as_ref()
            .and_then(|compose| compose.error.as_deref())
            == Some("filing refused: read-only")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    let compose = runtime.state.issue_compose.as_ref().expect("the modal stays open");
    assert_eq!(compose.title.text, "First issue");
    assert_eq!(compose.body.text, "First body");
    assert_eq!(compose.status, Status::InReview);
    assert_eq!(compose.priority, Some(IssuePriority::High));
    assert_eq!(compose.labels, ["ui"]);
    assert_eq!(compose.assignee.as_deref(), Some("q"));
    assert!(compose.create_more);
    *fake.file_failure.lock().unwrap() = None;

    click(&mut runtime, "issue-compose-submit");
    pump(&mut runtime, |state| state.issue_compose.as_ref().is_some_and(|compose| !compose.busy) && state.selected_issue.is_none() && state.issue_compose.as_ref().is_some_and(|compose| compose.title.text.is_empty()));
    runtime.invalidate();
    runtime.frame(0.0);
    let filed = fake.filed.lock().unwrap();
    assert_eq!(filed.len(), 2);
    let fields = &filed[1].2;
    assert_eq!(fields.status, Some(Status::InReview));
    assert_eq!(fields.priority, Some(IssuePriority::High));
    assert_eq!(fields.labels, ["ui"]);
    assert_eq!(fields.assignee.as_deref(), Some("q"));
    drop(filed);
    let compose = runtime.state.issue_compose.as_ref().expect("Create more keeps the modal open");
    assert_eq!(compose.title.text, "");
    assert_eq!(compose.body.text, "");
    assert_eq!(compose.status, Status::Todo);
    assert_eq!(compose.priority, None);
    assert!(compose.labels.is_empty());
    assert_eq!(compose.assignee, None);
    assert!(compose.create_more, "the toggle stays on for the next issue");
    click(&mut runtime, "issue-compose-cancel");
    assert!(runtime.state.issue_compose.is_none());
}

#[test]
fn the_comment_composer_posts_as_the_filing_bot_keeps_its_draft_on_refusal_and_clears_on_success() {
    let fake = Arc::new(Fake::new());
    let mut runtime = runtime_with(Arc::clone(&fake), (1440.0, 1000.0));
    open_fake_issue(&mut runtime, "p1/i1");
    assert_eq!(
        element(&runtime, "issue-comment-identity").text.as_deref(),
        Some("Comment as Quality")
    );
    assert!(!has(&runtime, "issues-activity-tabs"), "the timeline is comments only");
    assert!(has(&runtime, "issues-comments-empty"));
    click(&mut runtime, "issue-comment-submit");
    settle(&mut runtime);
    assert!(fake.comments.lock().unwrap().is_empty(), "an empty draft sends nothing");

    click(&mut runtime, "issue-comment-field");
    type_text(&mut runtime, "Looks good");
    *fake.comment_failure.lock().unwrap() =
        Some("POST /issues/p1/i1/comments refused: store read-only".into());
    click(&mut runtime, "issue-comment-submit");
    pump(&mut runtime, |state| state.issue_comment_error.is_some());
    settle(&mut runtime);
    assert_eq!(
        runtime.state.issue_comment.text, "Looks good",
        "a refusal keeps the draft"
    );
    assert_eq!(
        element(&runtime, "issue-comment-error").text.as_deref(),
        Some("POST /issues/p1/i1/comments refused: store read-only")
    );
    let attempts = fake.comments.lock().unwrap().clone();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0], ("p1".into(), "i1".into(), "q".into(), "Looks good".into()));

    *fake.comment_failure.lock().unwrap() = None;
    click(&mut runtime, "issue-comment-submit");
    pump(&mut runtime, |state| {
        state.issue_comment.text.is_empty()
            && state
                .selected_issue
                .as_deref()
                .and_then(|key| state.issue_by_key(key))
                .is_some_and(|issue| issue.comments.len() == 1)
    });
    runtime.invalidate();
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(runtime.state.issue_comment.text, "");
    assert_eq!(runtime.state.issue_comment_error, None);
    assert!(has(&runtime, "issues-comment-0"));
    assert_eq!(
        element(&runtime, "issues-comment-0-bot").text.as_deref(),
        Some("Quality")
    );
    assert_eq!(
        element(&runtime, "issues-comment-0-at").text.as_deref(),
        Some("10:15")
    );
    assert!(runtime
        .elements()
        .iter()
        .any(|element| element.text.as_deref() == Some("Looks good")));
}

#[test]
fn the_issues_surface_expands_full_width_beside_the_rail_and_returns_to_the_pane() {
    let mut runtime = runtime_with(Arc::new(Fake::new()), (1440.0, 900.0));
    runtime.update(|state, _| {
        state.rail_open = true;
        state.page = Page::Home;
        state.issues_open = true;
        state.issues_full = false;
        state.issue_pin = None;
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    let rail = element(&runtime, "rail").rect;
    assert!(has(&runtime, "issues-pane"));
    assert!(!has(&runtime, "issues-full"));
    let pane_width = element(&runtime, "issues-pane").rect[2];
    click(&mut runtime, "issues-expand");
    assert!(runtime.state.issues_full);
    assert!(has(&runtime, "issues-full"));
    assert!(!has(&runtime, "issues-pane"));
    let full = element(&runtime, "issues-full").rect;
    assert_eq!(full[0], rail[0] + rail[2], "the full surface sits beside the rail");
    assert!(full[2] > pane_width + 200.0, "{full:?} {pane_width}");
    assert!(has(&runtime, "issues-full-title"));
    assert_eq!(
        element(&runtime, "issues-full-title").text.as_deref(),
        Some("Issues")
    );
    assert_eq!(
        element(&runtime, "issues-expand").label.as_deref(),
        Some("Return issues to sidebar")
    );
    assert!(has(&runtime, "issues-row-i1"), "the same list component and state");
    assert!(has(&runtime, "issues-filter-all"));
    assert_eq!(element(&runtime, "issues-expand").expanded, Some(true));

    click(&mut runtime, "issues-row-i1");
    assert!(has(&runtime, "issues-detail-title"));
    assert!(has(&runtime, "issues-full"), "opening a row keeps the full surface");
    click(&mut runtime, "issues-expand");
    assert!(!runtime.state.issues_full);
    assert!(has(&runtime, "issues-pane"));
    assert!(!has(&runtime, "issues-full"));
    assert!(has(&runtime, "issues-detail-title"), "the detail stays in the returned pane");

    click(&mut runtime, "issues-expand");
    assert!(runtime.state.issues_full);
    click(&mut runtime, "titlebar-issues");
    assert!(!runtime.state.issues_open);
    assert!(!runtime.state.issues_full, "closing the surface leaves full mode");
}

#[test]
fn the_full_issues_surface_opens_a_row_from_the_list_and_filters_still_work() {
    let mut runtime = runtime_with(Arc::new(Fake::new()), (1440.0, 900.0));
    runtime.update(|state, _| {
        state.rail_open = true;
        state.page = Page::Home;
        state.issues_open = true;
        state.issues_full = false;
        state.issue_pin = None;
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    click(&mut runtime, "issues-expand");
    click(&mut runtime, "issues-list-tab");
    click(&mut runtime, "issues-row-i1");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("p1/i1"));
    assert!(has(&runtime, "issues-detail-project"));
    assert!(has(&runtime, "issues-expand"));
    click(&mut runtime, "issues-expand");
    click(&mut runtime, "issues-expand");
    assert!(runtime.state.issues_full);
    click(&mut runtime, "issues-list-tab");
    assert!(has(&runtime, "issues-row-i2"));
}
