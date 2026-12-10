//! The window headless: the chrome, the thread, and what a keystroke sends.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::state::{
    Backend, EntryView, Link, Page, PartView, PlanView, ProjectView, SeriesView, Snapshot, State,
};
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

struct Fake {
    snapshot: Mutex<Result<Snapshot, String>>,
    sent: Mutex<Vec<String>>,
}

impl Fake {
    fn filled() -> Fake {
        Fake {
            snapshot: Mutex::new(Ok(Snapshot {
                project: Some(ProjectView {
                    id: "p1".into(),
                    name: "demo".into(),
                    roots: vec!["/home/otter/demo".into()],
                }),
                entries: vec![
                    EntryView {
                        id: "e1".into(),
                        role: "person".into(),
                        parts: vec![PartView::Text("hello captain".into())],
                    },
                    EntryView {
                        id: "e2".into(),
                        role: "captain".into(),
                        parts: vec![
                            PartView::Text("the answer".into()),
                            PartView::Table {
                                columns: vec!["day".into(), "requests".into()],
                                rows: vec![
                                    vec!["mon".into(), "3".into()],
                                    vec!["tue".into(), "5".into()],
                                ],
                            },
                            PartView::Graph {
                                title: "Requests".into(),
                                series: vec![SeriesView {
                                    label: "requests".into(),
                                    points: vec![(1.0, 3.0), (2.0, 5.0), (3.0, 2.0), (4.0, 6.0)],
                                }],
                            },
                            PartView::Report {
                                title: "Write-up".into(),
                                body: "# Summary\n\nQuiet Monday.\n- three deploys\n\n```mermaid\ngraph TD\n  A[Ask] --> B[Plan]\n```\n".into(),
                            },
                        ],
                    },
                    EntryView {
                        id: "e3".into(),
                        role: "routine".into(),
                        parts: vec![PartView::Text("read the notes".into())],
                    },
                ],
                plan: Some(PlanView {
                    id: "pl1".into(),
                    title: "Ship it".into(),
                    gate: "open".into(),
                    markdown: "# Plan\n\nDo the thing.\n- and this\n".into(),
                }),
            })),
            sent: Mutex::new(Vec::new()),
        }
    }

    fn broken(message: &str) -> Fake {
        Fake {
            snapshot: Mutex::new(Err(message.to_string())),
            sent: Mutex::new(Vec::new()),
        }
    }
}

impl Backend for Fake {
    fn snapshot(&self) -> Result<Snapshot, String> {
        self.snapshot.lock().unwrap().clone()
    }

    fn send(&self, text: &str) -> Result<(), String> {
        self.sent.lock().unwrap().push(text.to_string());
        if let Ok(snapshot) = self.snapshot.lock().unwrap().as_mut() {
            snapshot.entries.push(EntryView {
                id: format!("sent-{}", snapshot.entries.len()),
                role: "person".into(),
                parts: vec![PartView::Text(text.to_string())],
            });
        }
        Ok(())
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

fn runtime_with(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    wait_for(&mut state, |state| {
        state.snapshot.project.is_some() || state.error.is_some()
    });
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn texts(runtime: &Runtime<State>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect()
}

fn shown(runtime: &Runtime<State>) -> String {
    texts(runtime).join("\n")
}

fn key(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
}

#[test]
fn the_rail_lists_the_project_and_its_two_views() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let shown = shown(&runtime);

    assert!(shown.contains("demo"), "the project: {shown}");
    assert!(
        !shown.contains("/home/otter/demo"),
        "the rail names the project, never the folder on disk: {shown}"
    );
    assert!(shown.contains("Issues"), "the front door: {shown}");
    assert!(shown.contains("Thread"), "the thread beside it: {shown}");
    assert_eq!(runtime.state.page, Page::Issues, "the list is the front door");
}

#[test]
fn the_issue_list_is_empty_until_the_store_lands() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let shown = shown(&runtime);
    assert!(shown.contains("No issues yet."), "{shown}");
    assert!(!shown.contains("hello captain"), "the transcript is not on this page: {shown}");
}

#[test]
fn the_rail_opens_the_thread() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    click(&mut runtime, "nav-thread");

    assert_eq!(runtime.state.page, Page::Thread);
    assert!(shown(&runtime).contains("hello captain"));
}

#[test]
fn the_thread_shows_the_parts_the_plan_and_the_composer() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    click(&mut runtime, "nav-thread");
    let shown = shown(&runtime);

    assert!(shown.contains("hello captain"), "what the person said: {shown}");
    assert!(shown.contains("the answer"), "what the captain said: {shown}");
    assert!(shown.contains("read the notes"), "the routine's wake-up: {shown}");
    assert!(shown.contains("Ship it"), "the stored plan's title: {shown}");
    assert!(shown.contains("Do the thing."), "the plan's markdown: {shown}");
    assert!(shown.contains("day") && shown.contains("requests"), "a table's header: {shown}");
    assert!(shown.contains("mon") && shown.contains("tue"), "a table's rows: {shown}");
    assert!(shown.contains("Requests"), "a graph's title: {shown}");
    assert!(shown.contains("6") && shown.contains("3"), "a graph's tick labels: {shown}");
    assert!(shown.contains("Write-up"), "a report's title: {shown}");
    assert!(shown.contains("Summary"), "a report's heading: {shown}");
    assert!(shown.contains("three deploys"), "a report's list: {shown}");
    assert!(shown.contains("Ask") && shown.contains("Plan"), "a mermaid fence drawn: {shown}");
    for label in ["[table:", "[graph:", "[report:"] {
        assert!(!shown.contains(label), "{label} is a part nobody drew: {shown}");
    }

    for label in ["You", "Captain", "Routine"] {
        assert!(
            !texts(&runtime).iter().any(|line| line == label),
            "{label} is a role label, and a message is not a card: {shown}"
        );
    }
}

#[test]
fn every_page_fills_its_surface_with_no_empty_half() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    let boxed = |runtime: &Runtime<State>, key: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key))
            .map(|element| element.rect)
            .unwrap_or_else(|| panic!("{key} is drawn"))
    };
    let [rail_x, _, rail_w, rail_h] = boxed(&runtime, "rail");
    let [main_x, _, main_w, main_h] = boxed(&runtime, "main");
    assert_eq!(rail_x, 0.0);
    assert!((180.0..260.0).contains(&rail_w), "the rail is narrow: {rail_w}");
    assert!(rail_h > 700.0, "the rail runs the full height: {rail_h}");
    assert!(main_x >= rail_w - 1.0, "the page sits beside the rail");
    assert!(main_w > rail_w, "the page takes the rest: {main_w}");
    assert!(main_h > 700.0, "the page runs the full height: {main_h}");

    click(&mut runtime, "nav-thread");
    let [_, _, thread_w, thread_h] = boxed(&runtime, "thread");
    assert!(thread_w > 600.0 && thread_h > 600.0, "the thread fills it: {thread_w}x{thread_h}");
}

#[test]
fn a_missing_daemon_is_shown_not_crashed() {
    let message = "monkeyd is not running at /tmp/monkey.sock: start it with `monkeyd serve`";
    let runtime = runtime_with(Arc::new(Fake::broken(message)));
    let shown = shown(&runtime);
    assert!(shown.contains("monkeyd is not running"), "{shown}");
    assert!(shown.contains("/tmp/monkey.sock"), "{shown}");
}

#[test]
fn typing_a_message_and_pressing_return_sends_it() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    click(&mut runtime, "nav-thread");

    runtime.click("draft");
    runtime.frame(0.0);
    for letter in "hello".chars() {
        runtime.key(key(Key::Text(letter.to_string())));
    }
    runtime.frame(0.0);
    assert_eq!(runtime.state.draft.text, "hello", "the field holds what was typed");

    runtime.key(key(Key::Enter));
    runtime.frame(0.0);

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && fake.sent.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["hello"]);
    assert_eq!(runtime.state.draft.text, "", "the box empties on send");
    assert!(shown(&runtime).contains("hello"));
}

#[test]
fn the_send_control_sends_too() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    click(&mut runtime, "nav-thread");
    runtime.update(|state, _| {
        state.draft = rune::TextEdit::new("from the button");
    });
    runtime.frame(0.0);

    click(&mut runtime, "send");

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && fake.sent.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["from the button"]);
}

#[test]
fn the_window_offers_no_account_no_cloud_and_no_upgrade() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let shown = shown(&runtime).to_lowercase();
    for banned in ["upgrade", "subscribe", "cloud", "sign in", "sign up", "account", "pro plan"] {
        assert!(!shown.contains(banned), "{banned:?} has no place in this window: {shown}");
    }
}
