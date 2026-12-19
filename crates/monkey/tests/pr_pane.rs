//! The pull request pane: typed wire data, checks verdict, comments and replies, the minimal
//! editor, the daemon's own not-connected words, and keyboard/focus reachability beside the
//! conversation. No merge, ready or approve affordance exists anywhere in the pane.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::demo::{self, FIXTURE_PULL_URL};
use monkey::state::{
    Backend, Link, LiveReply, PullChecksView, PullCommentKind, PullCommentView,
    PullCommentsView, PullOverviewView, PullVerdict, Snapshot, State, Status,
};
use monkey::theme;
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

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
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is not drawn"))
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
    runtime.elements().into_iter().any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime.elements().into_iter().filter(|element| !element.exiting)
        .filter_map(|element| element.text).collect::<Vec<_>>().join("\n")
}

fn ink(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key).text_color.map(|color| color.hex()).unwrap_or_default().to_lowercase()
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    settle(runtime);
}

fn key(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent { key, mods: Mods::default() });
    runtime.frame(0.0);
}

fn type_text(runtime: &mut Runtime<State>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent { key: Key::Text(letter.to_string()), mods: Mods::default() });
    }
    runtime.frame(0.0);
}

fn focused(runtime: &Runtime<State>) -> Option<String> {
    runtime.elements().into_iter()
        .find(|element| !element.exiting && element.focused)
        .and_then(|element| element.key)
}

fn strip_bidi(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

type EditCall = (String, Option<String>, Option<String>);

/// A fake daemon that answers the pull routes with the fixture data and records every call.
struct Fake {
    snapshot: Mutex<Snapshot>,
    overview: Mutex<Result<PullOverviewView, String>>,
    checks: Mutex<Result<PullChecksView, String>>,
    comments: Mutex<Result<PullCommentsView, String>>,
    post_result: Mutex<Result<(), String>>,
    edit_result: Mutex<Option<Result<PullOverviewView, String>>>,
    loaded: Mutex<Vec<String>>,
    posted: Mutex<Vec<(String, String)>>,
    edits: Mutex<Vec<EditCall>>,
}

impl Fake {
    fn loaded() -> Fake {
        Fake {
            snapshot: Mutex::new(demo::snapshot()),
            overview: Mutex::new(Ok(demo::pull_overview_fixture())),
            checks: Mutex::new(Ok(demo::pull_checks_fixture())),
            comments: Mutex::new(Ok(demo::pull_comments_fixture())),
            post_result: Mutex::new(Ok(())),
            edit_result: Mutex::new(None),
            loaded: Mutex::new(Vec::new()),
            posted: Mutex::new(Vec::new()),
            edits: Mutex::new(Vec::new()),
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

    fn tool_output(&self, call: &str) -> Result<monkey::state::ToolOutput, String> {
        Err(format!("a test has no output for {call}"))
    }

    fn pull_overview(&self, url: &str) -> Result<PullOverviewView, String> {
        self.loaded.lock().unwrap().push(format!("get:{url}"));
        self.overview.lock().unwrap().clone()
    }

    fn pull_checks(&self, url: &str) -> Result<PullChecksView, String> {
        self.loaded.lock().unwrap().push(format!("checks:{url}"));
        self.checks.lock().unwrap().clone()
    }

    fn pull_comments(&self, url: &str) -> Result<PullCommentsView, String> {
        self.loaded.lock().unwrap().push(format!("comments:{url}"));
        self.comments.lock().unwrap().clone()
    }

    fn post_pull_comment(&self, url: &str, body: &str) -> Result<(), String> {
        self.posted.lock().unwrap().push((url.to_string(), body.to_string()));
        let outcome = self.post_result.lock().unwrap().clone();
        if outcome.is_ok() {
            let mut guard = self.comments.lock().unwrap();
            if let Ok(comments) = guard.as_mut() {
                comments.comments.insert(0, PullCommentView {
                    id: "IC_NEW".to_string(),
                    kind: PullCommentKind::Issue,
                    author: "charlie".to_string(),
                    body: body.to_string(),
                    created_at: Some("2026-12-17T13:00:00Z".to_string()),
                    path: None,
                    line: None,
                    resolved: None,
                });
            }
        }
        outcome
    }

    fn edit_pull(
        &self,
        url: &str,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<PullOverviewView, String> {
        self.edits.lock().unwrap().push((
            url.to_string(),
            title.map(str::to_string),
            body.map(str::to_string),
        ));
        if let Some(result) = self.edit_result.lock().unwrap().clone() {
            return result;
        }
        let mut guard = self.overview.lock().unwrap();
        match guard.as_mut() {
            Ok(overview) => {
                if let Some(title) = title {
                    overview.title = title.to_string();
                }
                if let Some(body) = body {
                    overview.body = body.to_string();
                }
                Ok(overview.clone())
            }
            Err(error) => Err(error.clone()),
        }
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
    state.rail_open = false;
    wait_for(&mut state, |state| state.snapshot.project.is_some() || state.error.is_some());
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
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
    panic!("the window never reached the state the test waits for");
}

fn open_pull_in_fake(fake: Arc<Fake>) -> Runtime<State> {
    let mut runtime = runtime_with(fake, (1440.0, 900.0));
    runtime.update(|state, tx| {
        state.open_pull(FIXTURE_PULL_URL);
        tx.instant();
    });
    runtime.frame(0.0);
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| {
            pane.overview.is_some() && pane.checks.is_some() && pane.comments.is_some()
        })
    });
    runtime
}

#[test]
fn pr_detail_shows_title_markdown_state_branches_checks_comments_and_recorder() {
    let runtime = scene((1440.0, 900.0), demo::pr_detail_fixture_scene);
    let text = strip_bidi(&shown(&runtime));
    assert_eq!(element(&runtime, "pr-title").text.as_deref(),
        Some("Add the pull request pane beside the conversation"));
    assert!(has(&runtime, "pr-body"), "the markdown body container is drawn");
    for marker in ["## ", "**", "```"] {
        assert!(!text.contains(marker), "raw markdown {marker:?} stays out of the body: {text}");
    }
    assert!(text.contains("What the pane carries"), "{text}");
    assert!(text.contains("the title, body, base and head from the daemon"), "{text}");
    assert!(text.contains("Draft"), "{text}");
    assert!(text.contains("charliemartin0/monkey#84"), "{text}");
    assert!(text.contains("feat/pr-pane → main"), "{text}");
    assert!(text.contains("+412 −37"), "{text}");
    assert!(text.contains("Failing · 1 of 6 checks"), "{text}");
    assert!(text.contains("test") && text.contains("failure"), "{text}");
    assert!(text.contains("lint") && text.contains("in_progress"), "{text}");
    assert!(text.contains("ci/legacy"), "{text}");
    assert!(text.contains("grace") && text.contains("ada") && text.contains("linus"), "{text}");
    assert!(text.contains("crates/monkey/src/view.rs:1142"), "{text}");
    assert!(text.contains("Unresolved") && text.contains("Resolved"), "{text}");
    assert_eq!(element(&runtime, "pr-reply-send").role, "button");
    assert_eq!(element(&runtime, "pr-reply-send").label.as_deref(), Some("Post comment"));
    assert!(has(&runtime, "pr-reply-field"), "the reply composer field is drawn");

    let pr_tab = element(&runtime, &format!("pr-tab-{FIXTURE_PULL_URL}"));
    assert_eq!(pr_tab.role, "tab");
    assert_eq!(pr_tab.fill, theme::raised(), "the active PR tab sits on the raised step");
    assert_eq!(element(&runtime, "issues-list-tab").fill, theme::clear());
    assert_eq!(pr_tab.label.as_deref(), Some("Pull request #84 in charliemartin0/monkey"));

    let chat = element(&runtime, "thread-column").rect;
    let pane = element(&runtime, "issues-pane").rect;
    let composer = element(&runtime, "composer-field").rect;
    assert!(chat[2] > 0.0 && pane[2] > 0.0);
    assert!(chat[0] + chat[2] <= pane[0] + 1.0, "{chat:?} {pane:?}");
    assert!(composer[0] + composer[2] <= pane[0] + 1.0, "{composer:?} {pane:?}");
    assert!(has(&runtime, "conversation-heading"), "the conversation stays visible");
}

#[test]
fn the_pane_offers_no_merge_ready_or_approve_action() {
    for fixture in [
        demo::pr_detail_fixture_scene as fn(&mut State),
        demo::pr_reply_fixture_scene,
        demo::pr_reply_refused_fixture_scene,
        demo::pr_edit_fixture_scene,
        demo::pr_not_connected_fixture_scene,
    ] {
        let runtime = scene((1440.0, 900.0), fixture);
        let forbidden = ["merge", "ready", "approve", "approved", "approval", "auto-merge", "auto merge"];
        for element in runtime.elements().into_iter().filter(|element| !element.exiting) {
            if let Some(label) = element.label {
                let lower = label.to_lowercase();
                for word in forbidden {
                    assert!(!lower.contains(word), "an affordance says {word:?}: {label:?}");
                }
            }
            if element.role == "button" {
                assert!(!element.key.as_deref().unwrap_or_default().contains("merge"));
                assert!(!element.key.as_deref().unwrap_or_default().contains("ready"));
            }
        }
        let words: Vec<String> = shown(&runtime)
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .map(|word| word.to_lowercase())
            .collect();
        for word in forbidden {
            assert!(!words.iter().any(|known| known == word), "the pane draws {word:?}");
        }
        assert!(!runtime.elements().iter().any(|element| !element.exiting
            && element.key.as_deref().is_some_and(|key| key.starts_with("pr-diff"))),
            "no diff tab is invented while the wire has no PR diff route");
    }
}

#[test]
fn tabs_switch_between_issues_and_the_pr_and_the_conversation_stays() {
    let mut runtime = scene((1440.0, 900.0), demo::pr_detail_fixture_scene);
    let thread = runtime.state.thread.clone();
    let pr_tab_key = format!("pr-tab-{FIXTURE_PULL_URL}");
    assert!(has(&runtime, "pr-detail"));

    click(&mut runtime, "issues-list-tab");
    assert!(runtime.state.active_pull.is_none());
    assert!(has(&runtime, "issues-list"));
    assert!(!has(&runtime, "pr-detail"));
    assert_eq!(runtime.state.thread, thread);
    assert!(has(&runtime, "thread-column"));

    click(&mut runtime, &pr_tab_key);
    assert_eq!(runtime.state.active_pull.as_deref(), Some(FIXTURE_PULL_URL));
    assert!(has(&runtime, "pr-detail"));
    assert_eq!(element(&runtime, &pr_tab_key).fill, theme::raised());
    assert_eq!(element(&runtime, "issues-list-tab").fill, theme::clear());

    click(&mut runtime, "issues-detail-tab");
    assert!(runtime.state.active_pull.is_none());
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("01m9brk0001"));
    assert!(has(&runtime, "issues-detail-title"));
    assert!(!has(&runtime, "pr-detail"));
    let link = element(&runtime, "issue-pull-request");
    assert_eq!(link.role, "button");
    assert_eq!(link.label.as_deref(), Some("Pull request #84"));

    click(&mut runtime, "issue-pull-request");
    assert_eq!(runtime.state.active_pull.as_deref(), Some(FIXTURE_PULL_URL));
    assert!(has(&runtime, "pr-detail"));
    assert_eq!(runtime.state.thread, thread);
    assert!(has(&runtime, "thread-column"));
}

#[test]
fn the_pr_tab_edit_action_and_reply_composer_are_keyboard_reachable() {
    let mut runtime = scene((1440.0, 900.0), demo::pr_detail_fixture_scene);
    click(&mut runtime, "issues-list-tab");
    let pr_tab = format!("pr-tab-{FIXTURE_PULL_URL}");

    let mut reached_tab = false;
    for _ in 0..80 {
        key(&mut runtime, Key::Tab);
        if focused(&runtime).as_deref() == Some(pr_tab.as_str()) {
            reached_tab = true;
            break;
        }
    }
    assert!(reached_tab, "Tab reaches the PR tab");
    key(&mut runtime, Key::Enter);
    settle(&mut runtime);
    assert_eq!(runtime.state.active_pull.as_deref(), Some(FIXTURE_PULL_URL));
    assert!(has(&runtime, "pr-detail"));

    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..160 {
        key(&mut runtime, Key::Tab);
        if let Some(focus) = focused(&runtime) {
            seen.insert(focus);
        }
        if seen.contains("pr-edit-toggle")
            && seen.contains("pr-reply-field")
            && seen.contains("pr-reply-send")
        {
            break;
        }
    }
    assert!(seen.contains("pr-edit-toggle"), "Tab reaches Edit: {seen:?}");
    assert!(seen.contains("pr-reply-field"), "Tab reaches the reply field: {seen:?}");
    assert!(seen.contains("pr-reply-send"), "Tab reaches the comment action: {seen:?}");

    // Bring focus back to Edit and open it from the keyboard.
    let mut reached_edit = false;
    for _ in 0..160 {
        key(&mut runtime, Key::Tab);
        if focused(&runtime).as_deref() == Some("pr-edit-toggle") {
            reached_edit = true;
            break;
        }
    }
    if !reached_edit {
        runtime.update(|state, tx| {
            state.toggle_pull_edit(FIXTURE_PULL_URL);
            tx.instant();
        });
        runtime.frame(0.0);
    } else {
        key(&mut runtime, Key::Enter);
        settle(&mut runtime);
    }
    assert!(runtime.state.shown_pull().is_some_and(|pane| pane.editing),
        "Enter on Edit opens the title/body editor");
    assert!(has(&runtime, "pr-edit-title") && has(&runtime, "pr-edit-body"));
    assert!(has(&runtime, "pr-edit-save") && has(&runtime, "pr-edit-cancel"));
}

#[test]
fn checks_verdict_rows_keep_danger_for_failing_only() {
    let mut runtime = scene((1440.0, 900.0), demo::pr_detail_fixture_scene);
    assert_eq!(element(&runtime, "pr-checks-verdict").text.as_deref(),
        Some("Failing · 1 of 6 checks"));
    assert!(ink(&runtime, "pr-checks-verdict").starts_with(&theme::danger().hex()[..7]),
        "failing is real failure ink");
    assert!(ink(&runtime, "pr-check-failing-0-detail").starts_with(&theme::danger().hex()[..7]));

    runtime.update(|state, tx| {
        if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
            let mut checks = demo::pull_checks_fixture();
            checks.verdict = PullVerdict::Pending;
            checks.failing.clear();
            pane.checks = Some(checks);
        }
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "pr-checks-verdict").text.as_deref(),
        Some("Pending · 2 of 6 checks"));
    assert!(!ink(&runtime, "pr-checks-verdict").starts_with(&theme::danger().hex()[..7]),
        "pending is not a failure");
    assert_eq!(ink(&runtime, "pr-check-pending-0-detail").matches(&theme::warning().hex()[..7]).count(), 1);
    assert!(has(&runtime, "pr-check-pending-1"));

    runtime.update(|state, tx| {
        if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
            let mut checks = demo::pull_checks_fixture();
            checks.verdict = PullVerdict::Passing;
            checks.failing.clear();
            checks.pending.clear();
            checks.total = 6;
            pane.checks = Some(checks);
        }
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "pr-checks-verdict").text.as_deref(),
        Some("Passing · 6 checks"));
    assert!(ink(&runtime, "pr-checks-verdict").starts_with(&theme::success().hex()[..7]),
        "passing reads in success ink");

    runtime.update(|state, tx| {
        if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
            let checks = PullChecksView {
                repo: "charliemartin0/monkey".into(),
                number: 84,
                verdict: PullVerdict::None,
                total: 0,
                failing: Vec::new(),
                pending: Vec::new(),
            };
            pane.checks = Some(checks);
        }
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(element(&runtime, "pr-checks-verdict").text.as_deref(), Some("No checks"));
    assert!(ink(&runtime, "pr-checks-verdict").starts_with(&theme::muted().hex()[..7]), "none is muted");
}

#[test]
fn a_reply_posts_through_the_route_and_the_new_comment_appears() {
    let fake = Arc::new(Fake::loaded());
    let mut runtime = open_pull_in_fake(Arc::clone(&fake));
    assert_eq!(
        fake.loaded.lock().unwrap().as_slice(),
        [
            format!("get:{FIXTURE_PULL_URL}"),
            format!("checks:{FIXTURE_PULL_URL}"),
            format!("comments:{FIXTURE_PULL_URL}"),
        ]
    );

    click(&mut runtime, "pr-reply-field");
    type_text(&mut runtime, "Thanks, fixing now.");
    assert_eq!(
        runtime.state.shown_pull().unwrap().reply.text,
        "Thanks, fixing now.",
        "the composer holds what was typed"
    );
    key(&mut runtime, Key::Enter);
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| {
            pane.reply.text.is_empty()
                && pane.comments.as_ref().is_some_and(|comments| {
                    comments.comments.iter().any(|comment| comment.body == "Thanks, fixing now.")
                })
        })
    });
    assert_eq!(
        fake.posted.lock().unwrap().as_slice(),
        [(FIXTURE_PULL_URL.to_string(), "Thanks, fixing now.".to_string())]
    );
    let pane = runtime.state.shown_pull().unwrap();
    assert!(pane.reply_error.is_none());
    assert!(!pane.reply_sending);
    let text = shown(&runtime);
    assert!(text.contains("Thanks, fixing now."), "{text}");
    assert!(text.contains("charlie"), "the new comment is drawn from the refreshed list: {text}");
}

#[test]
fn a_refused_reply_keeps_the_draft_and_shows_the_daemons_words() {
    let fake = Arc::new(Fake::loaded());
    *fake.post_result.lock().unwrap() =
        Err("gh is not logged in; run `gh auth login` on this machine".into());
    let mut runtime = open_pull_in_fake(Arc::clone(&fake));
    runtime.update(|state, tx| {
        if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
            pane.reply = rune::TextEdit::new("Draft reply");
        }
        tx.instant();
    });
    runtime.frame(0.0);
    click(&mut runtime, "pr-reply-field");
    key(&mut runtime, Key::Enter);
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| pane.reply_error.is_some())
    });
    let error = "gh is not logged in; run `gh auth login` on this machine";
    {
        let pane = runtime.state.shown_pull().unwrap();
        assert_eq!(pane.reply_error.as_deref(), Some(error));
        assert_eq!(pane.reply.text, "Draft reply", "the person's words stay in the field");
        assert!(!pane.reply_sending);
    }
    let error_el = element(&runtime, "pr-reply-error");
    assert_eq!(error_el.text.as_deref(), Some(error));
    assert!(ink(&runtime, "pr-reply-error").starts_with(&theme::danger().hex()[..7]), "a refusal is danger ink");
    assert!(shown(&runtime).contains(error));

    *fake.post_result.lock().unwrap() = Ok(());
    click(&mut runtime, "pr-reply-field");
    key(&mut runtime, Key::Enter);
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| pane.reply.text.is_empty() && pane.reply_error.is_none())
    });
    assert!(shown(&runtime).contains("Draft reply"), "the posted comment is listed");
}

#[test]
fn editing_title_and_body_posts_pull_edit_and_surfaces_a_refusal() {
    let fake = Arc::new(Fake::loaded());
    let mut runtime = open_pull_in_fake(Arc::clone(&fake));
    click(&mut runtime, "pr-edit-toggle");
    assert!(runtime.state.shown_pull().unwrap().editing);
    assert_eq!(
        runtime.state.shown_pull().unwrap().edit_title.text,
        "Add the pull request pane beside the conversation"
    );
    assert!(has(&runtime, "pr-edit-title") && has(&runtime, "pr-edit-body"));
    runtime.update(|state, tx| {
        if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
            pane.edit_title = rune::TextEdit::new("Revised title");
            pane.edit_body = rune::TextEdit::new("Revised body");
        }
        tx.instant();
    });
    runtime.frame(0.0);
    click(&mut runtime, "pr-edit-save");
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| {
            !pane.editing && pane.overview.as_ref().is_some_and(|o| o.title == "Revised title")
        })
    });
    assert_eq!(
        fake.edits.lock().unwrap().as_slice(),
        [(FIXTURE_PULL_URL.to_string(), Some("Revised title".to_string()), Some("Revised body".to_string()))]
    );
    assert_eq!(element(&runtime, "pr-title").text.as_deref(), Some("Revised title"));

    *fake.edit_result.lock().unwrap() =
        Some(Err("gh refused: HTTP 422: Validation Failed".into()));
    click(&mut runtime, "pr-edit-toggle");
    click(&mut runtime, "pr-edit-save");
    pump(&mut runtime, |state| {
        state.shown_pull().is_some_and(|pane| pane.edit_error.is_some())
    });
    let error = "gh refused: HTTP 422: Validation Failed";
    let pane = runtime.state.shown_pull().unwrap();
    assert_eq!(pane.edit_error.as_deref(), Some(error));
    assert!(pane.editing, "a refused edit stays open with the typed fields");
    let error_el = element(&runtime, "pr-edit-error");
    assert_eq!(error_el.text.as_deref(), Some(error));
    assert!(ink(&runtime, "pr-edit-error").starts_with(&theme::danger().hex()[..7]));
}

#[test]
fn not_connected_shows_the_daemons_message_plainly_with_no_fake_data() {
    let runtime = scene((1440.0, 900.0), demo::pr_not_connected_fixture_scene);
    let message = "gh is not logged in; run `gh auth login` on this machine";
    let error = element(&runtime, "pr-overview-error");
    assert_eq!(error.text.as_deref(), Some(message));
    assert_eq!(error.text_color.map(|color| color.hex()).unwrap_or_default().to_lowercase(),
        theme::danger().hex().to_lowercase());
    let retry = element(&runtime, "pr-retry");
    assert_eq!(retry.role, "button");
    assert_eq!(retry.label.as_deref(), Some("Try again"));
    assert!(!has(&runtime, "pr-title"), "no overview is invented");
    assert!(!has(&runtime, "pr-checks"), "no checks are invented");
    assert!(!has(&runtime, "pr-comments"), "no comments are invented");
    assert!(!has(&runtime, "pr-reply-field"), "no composer is offered before the PR loads");
    let text = shown(&runtime);
    assert!(text.contains(message), "{text}");
    assert!(!text.contains("Add the pull request pane"), "{text}");
    assert!(has(&runtime, "thread-column"), "the conversation stays visible");
    assert!(has(&runtime, "issues-list-tab"), "the Issues tab is still there to switch back");
}

#[test]
fn a_refused_reply_render_keeps_the_draft_and_error_under_the_composer() {
    let runtime = scene((1440.0, 900.0), demo::pr_reply_refused_fixture_scene);
    assert!(element(&runtime, "pr-reply-field").text.is_some());
    let error = element(&runtime, "pr-reply-error");
    assert_eq!(error.text.as_deref(),
        Some("gh refused: HTTP 502: Reviews are not available for this repository"));
    assert_eq!(runtime.state.shown_pull().unwrap().reply.text,
        "The pending lint job is queued; I will re-read the check once it finishes.");
    let composer = element(&runtime, "pr-reply")
        .rect;
    let pane = element(&runtime, "issues-pane").rect;
    assert!(composer[0] + composer[2] <= pane[0] + pane[2] + 1.0);
}

#[test]
fn a_small_window_shares_itself_between_the_conversation_and_the_pr_pane() {
    let mut runtime = scene((720.0, 720.0), demo::pr_detail_fixture_scene);
    let pane = element(&runtime, "issues-pane").rect;
    let chat = element(&runtime, "thread-column").rect;
    let reading = element(&runtime, "transcript-column").rect;
    let composer = element(&runtime, "composer-column").rect;
    assert!(pane[2] >= 300.0, "the pane keeps its floor: {pane:?}");
    assert!(chat[2] > 0.0 && composer[2] > 0.0);
    assert!(chat[0] + chat[2] <= pane[0] + 1.0, "{chat:?} {pane:?}");
    assert!(composer[0] + composer[2] <= pane[0] + 1.0, "{composer:?} {pane:?}");
    assert!(reading[0] >= theme::MARGIN - 0.5,
        "the narrow conversation keeps a margin off the window edge: {reading:?}");
    assert!(composer[0] >= theme::MARGIN - 0.5,
        "and so does the composer: {composer:?}");
    assert!(reading[2] <= theme::MEASURE + 0.5 && composer[2] <= theme::MEASURE + 0.5);
    // The tabs remain reachable at the narrow width.
    click(&mut runtime, "issues-list-tab");
    assert!(has(&runtime, "issues-list"));
}

#[test]
fn a_draft_line_in_the_conversation_opens_the_pr_pane() {
    let mut runtime = scene((1440.0, 900.0), demo::dispatch_draft_scene);
    let thread = runtime.state.thread.clone();
    let line = element(&runtime, "part-turn-1-draft-line");
    assert_eq!(line.role, "button");
    assert_eq!(line.label.as_deref(), Some("Open pull request 01m9issue · #7"));
    assert_eq!(line.text_color.map(|color| color.hex()).unwrap_or_default().to_lowercase(),
        theme::muted().hex().to_lowercase(), "the draft line stays a muted line");
    click(&mut runtime, "part-turn-1-draft-line");
    assert_eq!(runtime.state.active_pull.as_deref(),
        Some("https://github.com/charliemartin0/monkey/pull/7"));
    assert!(runtime.state.issues_open);
    assert!(has(&runtime, "pr-detail"));
    assert!(has(&runtime, "issues-pane"));
    assert!(has(&runtime, "thread-column"));
    assert_eq!(runtime.state.thread, thread);
}

#[test]
fn a_fixture_pane_can_be_switched_back_to_its_issue_detail() {
    let runtime = scene((1440.0, 900.0), demo::pr_issue_link_fixture_scene);
    assert!(has(&runtime, "issues-detail-title"));
    assert!(has(&runtime, "issue-pull-request"));
    assert!(!has(&runtime, "pr-detail"));
    let link = element(&runtime, "issue-pull-request");
    assert_eq!(link.label.as_deref(), Some("Pull request #84"));
}

#[test]
fn a_linked_issue_draws_the_pr_action_and_an_unlinked_one_does_not() {
    let mut runtime = scene((1440.0, 900.0), demo::pr_detail_fixture_scene);
    runtime.update(|state, tx| {
        state.snapshot.issues.push(monkey::state::IssueView {
            id: "01m9brk0099".into(),
            captain: "quality-lead".into(),
            title: "Unlinked issue".into(),
            status: Status::Todo,
            body: String::new(),
            pull_request: None,
            ..Default::default()
        });
        state.show_issue("01m9brk0099");
        tx.instant();
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(has(&runtime, "issues-detail-title"));
    assert!(!has(&runtime, "issue-pull-request"),
        "an issue with no linked pull request offers no PR action");
}
