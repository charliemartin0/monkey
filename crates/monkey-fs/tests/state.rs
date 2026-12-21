//! The filesystem adapter: what lands on disk, and what reads back after the
//! store is reopened. Includes the in-place upgrade of a version 1 project.

use std::fs;
use std::path::Path;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use monkey_app::ports::{
    Clock, Cost, Engine, EngineError, EngineEvent, Model, ModelError, Prompt, ProjectStore,
    Session, SessionRequest,
};
use monkey_app::use_cases;
use monkey_domain::{
    AVATAR_FILE, AnnotationKind, Ask, Avatar, BotKind, Dispatch, DispatchEngine, DispatchResult,
    Entry, Gate, Id, IssuePriority, IssueStatus, Part, Point, Role, Routine, Series, SessionId,
    Timestamp, ToolStatus,
};
use monkey_fs::FsStore;
use tempfile::TempDir;

struct FixedClock;

#[test]
fn concurrent_issue_dispatches_reuse_one_persisted_execution_thread() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let folder = tmp.path().join("project");
    fs::create_dir(&folder).unwrap();
    let project = use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
    let bot = project.default_bot();
    let issue = use_cases::create_issue(&store, &FixedClock, project.id().as_str(), bot.as_str(), "Issue", "Goal").unwrap();
    let first = use_cases::file_dispatch_linked(&store, &FixedClock, bot.as_str(), project.id().as_str(), "First", None, Some(issue.id().as_str())).unwrap();
    let second = use_cases::file_dispatch_linked(&store, &FixedClock, bot.as_str(), project.id().as_str(), "Second", None, Some(issue.id().as_str())).unwrap();
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| use_cases::dispatch_execution_start(&store, &FixedClock, &first).unwrap());
        let b = scope.spawn(|| use_cases::dispatch_execution_start(&store, &FixedClock, &second).unwrap());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(a, b);
    let before = store.thread(bot, &a).unwrap();
    assert_eq!(before.entries().len(), 4);
    let session = before.session_id().clone();
    store.save_thread_seen(bot, &a, 4).unwrap();
    let retry = use_cases::file_dispatch_linked(&store, &FixedClock, bot.as_str(), project.id().as_str(), "Retry", None, Some(issue.id().as_str())).unwrap();
    assert_eq!(use_cases::dispatch_execution_start(&store, &FixedClock, &retry).unwrap(), a);
    let reopened = FsStore::open(&root).unwrap();
    let after = reopened.thread(bot, &a).unwrap();
    assert_eq!(after.session_id(), &session);
    assert_eq!(after.seen(), Some(4));
    assert_eq!(after.entries().len(), 6);
}

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(1_700_000_000_000)
    }
}

struct Echo;

impl Model for Echo {
    fn reply(&self, prompt: &Prompt) -> Result<String, ModelError> {
        Ok(format!("you said: {}", prompt.history.last().unwrap().text))
    }
}

/// The model endpoint behind the engine port, so a stored turn has an answer.
struct EchoEngine;

impl Engine for EchoEngine {
    fn open(&self, request: &SessionRequest<'_>) -> Result<std::sync::Arc<dyn Session>, EngineError> {
        Ok(std::sync::Arc::new(EchoTurn {
            prompt: request.prompt.clone(),
            events: Mutex::new(VecDeque::new()),
        }))
    }
}

struct EchoTurn {
    prompt: Prompt,
    events: Mutex<VecDeque<EngineEvent>>,
}

impl Session for EchoTurn {
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        let reply = Echo.reply(&self.prompt).map_err(|error| match error {
            ModelError::Unconfigured(message) => EngineError::Unconfigured(message),
            other => EngineError::Failed(other.to_string()),
        })?;
        let mut events = self.events.lock().unwrap();
        events.push_back(EngineEvent::Text {
            id: String::new(),
            text: reply,
        });
        events.push_back(EngineEvent::Settled);
        Ok(())
    }

    fn next(&self, _wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        Ok(self.events.lock().unwrap().pop_front())
    }

    fn answer(&self, _ask: &Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured("no dialogs here".into()))
    }

    fn decline(&self, _ask: &Id) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured("no dialogs here".into()))
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(None)
    }

    fn state(&self) -> Result<monkey_app::EngineState, EngineError> {
        Ok(monkey_app::EngineState {
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
        })
    }

    fn park(&self) {}
}

#[derive(Default)]
struct CapturingEngine {
    prompts: Mutex<Vec<String>>,
}

impl CapturingEngine {
    fn last(&self) -> String {
        self.prompts
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }
}

impl Engine for CapturingEngine {
    fn open(&self, request: &SessionRequest<'_>) -> Result<std::sync::Arc<dyn Session>, EngineError> {
        self.prompts
            .lock()
            .unwrap()
            .push(request.prompt.system.clone());
        Ok(std::sync::Arc::new(CapturingTurn {
            events: Mutex::new(VecDeque::new()),
        }))
    }
}

struct CapturingTurn {
    events: Mutex<VecDeque<EngineEvent>>,
}

impl Session for CapturingTurn {
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        let mut events = self.events.lock().unwrap();
        events.push_back(EngineEvent::Text {
            id: String::new(),
            text: "ok".into(),
        });
        events.push_back(EngineEvent::Settled);
        Ok(())
    }

    fn next(&self, _wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        Ok(self.events.lock().unwrap().pop_front())
    }

    fn answer(&self, _ask: &Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured("no dialogs here".into()))
    }

    fn decline(&self, _ask: &Id) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured("no dialogs here".into()))
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(None)
    }

    fn state(&self) -> Result<monkey_app::EngineState, EngineError> {
        Ok(monkey_app::EngineState {
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
        })
    }

    fn park(&self) {}
}

fn session(tail: char) -> SessionId {
    SessionId::parse(format!("23557197-b940-4ce3-9c74-aa101cb9e43{tail}")).unwrap()
}

fn id(value: &str) -> Id {
    Id::parse(value).unwrap()
}

fn folder(root: &Path, name: &str) -> std::path::PathBuf {
    let folder = root.join(name);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// A project with its own bot, and that bot's thread.
struct Made {
    project: Id,
    bot: Id,
    thread: Id,
}

fn created(store: &FsStore, tmp: &TempDir, name: &str) -> Made {
    let folder = folder(tmp.path(), name);
    let project = use_cases::create_project(store, &FixedClock, folder.to_str().unwrap()).unwrap();
    let roster = store.roster(project.id()).unwrap();
    let first = roster.first().expect("a project starts with a thread");
    Made {
        project: project.id().clone(),
        bot: first.bot.clone(),
        thread: first.thread.clone(),
    }
}

#[test]
fn creating_a_project_writes_its_bot_and_keeps_agents_md_out_of_kit_state() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "demo");
    fs::write(folder.join("AGENTS.md"), "Run the tests first.\n").unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();

    let made = created(&store, &tmp, "demo");

    let dir = store.root().join("projects").join(made.project.as_str());
    assert!(dir.join("project.toml").is_file());
    assert!(dir.join("crew.md").is_file());
    assert!(!dir.join("AGENTS.md").exists(), "AGENTS.md stays with the code");
    assert!(
        dir.join("threads")
            .join(made.thread.as_str())
            .join("thread.toml")
            .is_file(),
        "a thread has its own file"
    );
    assert!(
        dir.join("threads")
            .join(made.thread.as_str())
            .join("transcript.jsonl")
            .is_file()
    );
    assert!(dir.join("routines").is_dir());
    assert!(dir.join("plans").is_dir());

    let bot_dir = store.root().join("bots").join(made.bot.as_str());
    for file in ["bot.toml", "rules.md", "notes.md", "catch-up.md", "AGENTS.md"] {
        assert!(bot_dir.join(file).is_file(), "{file} should exist");
    }
    assert_eq!(
        fs::read_to_string(bot_dir.join("AGENTS.md")).unwrap(),
        "",
        "a new bot starts with an empty AGENTS.md"
    );
    let record = fs::read_to_string(bot_dir.join("bot.toml")).unwrap();
    assert!(record.contains("kind = \"project\""), "{record}");
    assert!(record.contains("You are demo, the bot for the demo project"), "{record}");

    let manifest = fs::read_to_string(dir.join("project.toml")).unwrap();
    assert!(manifest.contains("version = 2"), "{manifest}");
    assert!(manifest.contains(&format!("bots = [\"{}\"]", made.bot)), "{manifest}");
    assert!(!manifest.contains("[[captains]]"), "{manifest}");
    assert!(manifest.contains("demo"), "{manifest}");
}

#[test]
fn a_project_and_its_conversation_read_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        let made = created(&store, &tmp, "talk");
        use_cases::take_turn(
            &store,
            &EchoEngine,
            &FixedClock,
            made.bot.as_str(),
            made.thread.as_str(),
            "hello",
        )
        .unwrap();
        made
    };

    let store = FsStore::open(&root).unwrap();
    let listed = store.projects().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id(), &made.project);
    let thread = store.thread(&made.bot, &made.thread).unwrap();
    let transcript = thread.entries();
    assert_eq!(transcript.len(), 2);
    assert_eq!(transcript[0].text(), "hello");
    assert_eq!(transcript[1].text(), "you said: hello");
    assert_eq!(transcript[1].role(), Role::Captain);
    assert_eq!(thread.project(), Some(&made.project), "the folder is where it lives");
    assert_eq!(thread.bot(), &made.bot);
}

#[test]
fn concurrent_idempotent_appends_write_one_entry() {
    let tmp = TempDir::new().unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let made = created(&store, &tmp, "once");
    let entry = Entry::new(id("same-report"), FixedClock.now(), Role::Routine, "report").unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                store.append_entry_once(&made.bot, &made.thread, &entry).unwrap();
            });
        }
    });
    let stored = store.thread(&made.bot, &made.thread).unwrap();
    assert_eq!(stored.entries().iter().filter(|item| item.id() == entry.id()).count(), 1);
}

#[test]
fn a_multi_part_entry_round_trips_through_the_store() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "parts");

    let parts = vec![
        Part::text("Numbers for the week."),
        Part::Tool {
            call: "call_1".into(),
            name: "bash".into(),
            command: "seq 1 2".into(),
            output: vec!["1".into(), "2".into()],
            duration_ms: Some(700),
            exit_code: Some(0),
            status: Some(ToolStatus::Ok),
        },
        Part::table(
            vec!["day".into(), "requests".into()],
            vec![vec!["mon".into(), "3".into()]],
        )
        .unwrap(),
        Part::graph(
            "Requests",
            vec![Series::new("requests", vec![Point::new(0.0, 3.0)]).unwrap()],
        )
        .unwrap(),
        Part::report("Write-up", "Quiet Monday.").unwrap(),
    ];
    let entry = Entry::from_parts(id("e1"), FixedClock.now(), Role::Captain, parts.clone())
        .unwrap()
        .with_duration_ms(Some(1200));
    store.append_entry(&made.bot, &made.thread, &entry).unwrap();

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.thread(&made.bot, &made.thread).unwrap();
    let read = &stored.entries()[0];
    assert_eq!(read.parts(), parts.as_slice());
    assert_eq!(read.role(), Role::Captain);
    assert_eq!(read.duration_ms(), Some(1200));
}

#[test]
fn legacy_tool_and_turn_rows_read_as_unset_durations() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "legacy-trace");
    let transcript = root
        .join("projects")
        .join(made.project.as_str())
        .join("threads")
        .join(made.thread.as_str())
        .join("transcript.jsonl");

    // A row written before tool metrics and turn durations existed has none of
    // the new keys.
    fs::write(
        &transcript,
        "{\"id\":\"e0\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"captain\",\
         \"parts\":[{\"kind\":\"tool\",\"call\":\"c1\",\"name\":\"bash\",\
         \"command\":\"ls\",\"output\":[\"a\"]}]}\n",
    )
    .unwrap();

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.thread(&made.bot, &made.thread).unwrap();
    let entry = &stored.entries()[0];
    assert_eq!(entry.duration_ms(), None);
    match &entry.parts()[0] {
        Part::Tool {
            call,
            duration_ms,
            exit_code,
            status,
            ..
        } => {
            assert_eq!(call, "c1");
            assert_eq!(*duration_ms, None);
            assert_eq!(*exit_code, None);
            assert_eq!(*status, None);
        }
        other => panic!("unexpected part: {other:?}"),
    }
}

#[test]
fn an_entry_keeps_the_work_it_names_and_older_transcript_lines_still_read() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "work");
    let transcript = root
        .join("projects")
        .join(made.project.as_str())
        .join("threads")
        .join(made.thread.as_str())
        .join("transcript.jsonl");

    // A line written before entries carried work has neither key at all.
    fs::write(
        &transcript,
        "{\"id\":\"e0\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"person\",\
         \"parts\":[{\"kind\":\"text\",\"text\":\"before work ids\"}]}\n",
    )
    .unwrap();

    let worked = Entry::new(id("e1"), FixedClock.now(), Role::Captain, "on it")
        .unwrap()
        .with_work(Some(id("w1")))
        .with_work_state(Some("running".to_string()));
    store.append_entry(&made.bot, &made.thread, &worked).unwrap();

    let written = fs::read_to_string(&transcript).unwrap();
    assert!(
        written.contains("\"work\":\"w1\""),
        "the work is on disk: {written}"
    );
    assert!(
        written.contains("\"work_state\":\"running\""),
        "the state is on disk: {written}"
    );

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.thread(&made.bot, &made.thread).unwrap();
    let entries = stored.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].text(), "before work ids");
    assert_eq!(
        entries[0].work(),
        None,
        "a line from before work ids reads without one"
    );
    assert_eq!(entries[0].work_state(), None);
    assert_eq!(entries[1].text(), "on it");
    assert_eq!(entries[1].work(), Some(&id("w1")));
    assert_eq!(entries[1].work_state(), Some("running"));
}

#[test]
fn a_terminal_entry_round_trips_the_full_typed_result() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "yield");
    let transcript = root
        .join("projects")
        .join(made.project.as_str())
        .join("threads")
        .join(made.thread.as_str())
        .join("transcript.jsonl");

    let result = DispatchResult::new(
        "Applied the change",
        vec!["crates/monkey-domain/src/thread.rs".to_string()],
        vec!["the store already had a result shape".to_string()],
        vec!["Which branch should land?".to_string()],
        Some("reports/MONK-44.md".to_string()),
    )
    .unwrap();
    let entry = Entry::new(id("e1"), FixedClock.now(), Role::Captain, "Applied the change")
        .unwrap()
        .with_work(Some(id("w1")))
        .with_work_state(Some("settled".to_string()))
        .with_dispatch_result(Some(result.clone()));
    store.append_entry(&made.bot, &made.thread, &entry).unwrap();

    let written = fs::read_to_string(&transcript).unwrap();
    assert!(
        written.contains("\"dispatch_result\""),
        "the typed result is on disk: {written}"
    );

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.thread(&made.bot, &made.thread).unwrap();
    let read = &stored.entries()[0];
    assert_eq!(read.dispatch_result(), Some(&result));
    assert_eq!(read.work(), Some(&id("w1")));
    assert_eq!(read.work_state(), Some("settled"));
    assert_eq!(read.text(), "Applied the change");
}

#[test]
fn rules_are_read_fresh_every_time() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "rules");
    fs::write(folder.join("AGENTS.md"), "Old rule.\n").unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let made = created(&store, &tmp, "rules");

    let bot = store.bot(&made.bot).unwrap();
    let project = store.project(&made.project).unwrap();
    let rules = store.rules(&bot, Some(&project)).unwrap();
    assert_eq!(rules.agents[0].1, "Old rule.\n");
    assert!(rules.charter.contains("the bot for the rules project"), "{rules:?}");
    assert!(rules.crew.contains("Crew"), "the project's crew rules travel");

    fs::write(
        store.root().join("bots").join(made.bot.as_str()).join("rules.md"),
        "Answer in one line.\n",
    )
    .unwrap();
    fs::write(folder.join("AGENTS.md"), "New rule.\n").unwrap();

    let rules = store.rules(&bot, Some(&project)).unwrap();
    assert_eq!(rules.rules, "Answer in one line.\n");
    assert_eq!(rules.agents[0].1, "New rule.\n");
    assert_eq!(rules.kind, "project");
}

#[test]
fn the_roster_is_leveled_and_read_fresh_for_every_turn() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "demo");
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let made = created(&store, &tmp, "demo");
    let canonical = fs::canonicalize(&folder).unwrap().to_string_lossy().to_string();
    let root = store
        .bots()
        .unwrap()
        .into_iter()
        .find(monkey_domain::Bot::is_root)
        .expect("a store has a root bot");
    let engine = CapturingEngine::default();
    let root_thread =
        use_cases::start_thread(&store, &FixedClock, root.id().as_str(), None).unwrap();

    // The root sees the project bot with its id, name, kind, charter and scope.
    use_cases::take_turn(
        &store,
        &engine,
        &FixedClock,
        root.id().as_str(),
        root_thread.id().as_str(),
        "who is below me?",
    )
    .unwrap();
    let root_prompt = engine.last();
    assert!(root_prompt.contains("# Bots you can see"), "{root_prompt}");
    assert!(root_prompt.contains(&format!("- id: {}", made.bot)), "{root_prompt}");
    assert!(root_prompt.contains("  name: demo"), "{root_prompt}");
    assert!(root_prompt.contains("  kind: project"), "{root_prompt}");
    assert!(root_prompt.contains("the bot for the demo project"), "{root_prompt}");
    assert!(
        root_prompt.contains(&format!("demo [{}] ({canonical})", made.project)),
        "{root_prompt}"
    );
    assert!(!root_prompt.contains("  kind: specialist"), "{root_prompt}");

    // Before any specialist exists the project bot's prompt opens no roster.
    use_cases::take_turn(
        &store,
        &engine,
        &FixedClock,
        made.bot.as_str(),
        made.thread.as_str(),
        "hello",
    )
    .unwrap();
    assert!(!engine.last().contains("# Bots you can see"));

    // A specialist created and added to the project shows up in the project
    // bot's very next prompt, never in the root's roster.
    let reviewer = use_cases::create_bot(
        &store,
        &FixedClock,
        "reviewer",
        BotKind::Specialist,
        "Reviews diffs.",
    )
    .unwrap();
    let mut project = store.project(&made.project).unwrap();
    project.add_bot(reviewer.id().clone()).unwrap();
    store.save_project(&project).unwrap();

    use_cases::take_turn(
        &store,
        &engine,
        &FixedClock,
        made.bot.as_str(),
        made.thread.as_str(),
        "and now?",
    )
    .unwrap();
    let project_prompt = engine.last();
    assert!(project_prompt.contains("# Bots you can see"), "{project_prompt}");
    assert!(project_prompt.contains(&format!("- id: {}", reviewer.id())), "{project_prompt}");
    assert!(project_prompt.contains("  name: reviewer"), "{project_prompt}");
    assert!(project_prompt.contains("  kind: specialist"), "{project_prompt}");
    assert!(project_prompt.contains("  charter: Reviews diffs."), "{project_prompt}");
    assert!(
        project_prompt.contains(&format!("demo [{}] ({canonical})", made.project)),
        "{project_prompt}"
    );

    // A second project's bot joins the root's next turn, and a specialist's
    // prompt carries no roster even with every other bot visible below.
    let other = created(&store, &tmp, "other");
    use_cases::take_turn(
        &store,
        &engine,
        &FixedClock,
        root.id().as_str(),
        root_thread.id().as_str(),
        "and now?",
    )
    .unwrap();
    let root_prompt = engine.last();
    assert!(root_prompt.contains(&format!("- id: {}", made.bot)), "{root_prompt}");
    assert!(root_prompt.contains(&format!("- id: {}", other.bot)), "{root_prompt}");
    assert!(!root_prompt.contains(&format!("- id: {}", reviewer.id())), "{root_prompt}");

    let specialist_thread = use_cases::start_thread(
        &store,
        &FixedClock,
        reviewer.id().as_str(),
        Some(made.project.as_str()),
    )
    .unwrap();
    use_cases::take_turn(
        &store,
        &engine,
        &FixedClock,
        reviewer.id().as_str(),
        specialist_thread.id().as_str(),
        "take a look",
    )
    .unwrap();
    let specialist_prompt = engine.last();
    assert!(
        !specialist_prompt.contains("# Bots you can see"),
        "{specialist_prompt}"
    );
}

#[test]
fn a_bots_agents_md_is_created_empty_and_existing_text_is_kept() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        created(&store, &tmp, "kept")
    };
    let path = root.join("bots").join(made.bot.as_str()).join("AGENTS.md");
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
    fs::write(&path, "Keep this.\n").unwrap();

    let store = FsStore::open(&root).unwrap();
    let bot = store.bot(&made.bot).unwrap();
    store.save_bot(&bot).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "Keep this.\n");

    let rules = store.rules(&bot, None).unwrap();
    assert_eq!(rules.agents_md, "Keep this.\n");
    assert_eq!(rules.kind, "project");

    store.save_agents(&made.bot, "Set this.\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "Set this.\n");
    assert_eq!(store.rules(&bot, None).unwrap().agents_md, "Set this.\n");
}

#[test]
fn a_plan_and_its_markup_round_trip() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let (made, plan) = {
        let store = FsStore::open(&root).unwrap();
        let made = created(&store, &tmp, "plans");
        let project = made.project.as_str();
        let plan = use_cases::save_plan(
            &store,
            &FixedClock,
            project,
            "Ship the loop",
            "# Plan\n\nOne step.\n",
        )
        .unwrap();
        use_cases::annotate_plan(
            &store,
            &FixedClock,
            project,
            plan.id().as_str(),
            "One step.",
            AnnotationKind::Replace,
            "too vague",
            Some("One concrete step."),
        )
        .unwrap();
        use_cases::revise_plan(
            &store,
            project,
            plan.id().as_str(),
            "# Plan\n\nOne concrete step.\n",
        )
        .unwrap();
        (made, plan)
    };

    let store = FsStore::open(&root).unwrap();
    let read = store.plan(&made.project, plan.id()).unwrap();
    assert_eq!(read.title(), "Ship the loop");
    assert_eq!(read.versions().len(), 2);
    assert_eq!(read.latest().number(), 2);
    assert_eq!(read.latest().markdown(), "# Plan\n\nOne concrete step.\n");
    assert_eq!(read.annotations().len(), 1);
    let annotation = &read.annotations()[0];
    assert_eq!(annotation.kind(), AnnotationKind::Replace);
    assert_eq!(annotation.replacement(), Some("One concrete step."));
    assert_eq!(annotation.body(), "too vague");
    assert!(annotation.addressed(), "the second revision answered it");
    assert_eq!(read.gate(), Gate::Open);

    use_cases::approve_plan(&store, made.project.as_str(), plan.id().as_str()).unwrap();
    let approved = FsStore::open(&root)
        .unwrap()
        .plan(&made.project, plan.id())
        .unwrap();
    assert_eq!(approved.gate(), Gate::Approved);

    let dir = store
        .root()
        .join("projects")
        .join(made.project.as_str())
        .join("plans")
        .join(plan.id().as_str());
    assert!(dir.join("v1.md").is_file(), "revision files are plain markdown");
    assert!(dir.join("v2.md").is_file());
    assert!(dir.join("annotations.jsonl").is_file());
}

#[test]
fn a_routine_round_trips_and_keeps_its_last_run() {
    let tmp = TempDir::new().unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let made = created(&store, &tmp, "routines");
    let mut routine =
        Routine::new("morning", "read the notes", std::time::Duration::from_secs(60)).unwrap();
    routine.fired(FixedClock.now());
    store.save_routine(&made.project, &routine).unwrap();

    let read = FsStore::open(store.root())
        .unwrap()
        .routines(&made.project)
        .unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].name(), "morning");
    assert_eq!(read[0].prompt(), "read the notes");
    assert_eq!(read[0].every(), std::time::Duration::from_secs(60));
    assert!(read[0].last_run().is_some());
    assert!(read[0].enabled());
}

#[test]
fn a_project_that_is_not_there_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let error = store.project(&id("missing")).unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
}

#[test]
fn an_issue_round_trips_and_keeps_its_status_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let store = FsStore::open(&state).unwrap();
    let made = created(&store, &tmp, "demo");

    let issue = use_cases::create_issue(
        &store,
        &FixedClock,
        made.project.as_str(),
        made.bot.as_str(),
        "Draw the parts",
        "A table, a graph.",
    )
    .unwrap();
    let path = state
        .join("projects")
        .join(made.project.as_str())
        .join("issues")
        .join(format!("{}.toml", issue.id()));
    assert!(path.is_file(), "an issue is one file: {}", path.display());

    use_cases::set_issue_status(
        &store,
        &FixedClock,
        made.project.as_str(),
        issue.id().as_str(),
        IssueStatus::InProgress,
    )
    .unwrap();
    drop(store);

    let reopened = FsStore::open(&state).unwrap();
    let issues = use_cases::issues(&reopened, made.project.as_str()).unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].title(), "Draw the parts");
    assert_eq!(issues[0].body(), "A table, a graph.");
    assert_eq!(issues[0].status(), IssueStatus::InProgress);
}

#[test]
fn stale_issue_compare_and_set_does_not_overwrite_person_status() {
    let tmp = TempDir::new().unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let made = created(&store, &tmp, "demo");
    let issue = use_cases::create_issue(
        &store,
        &FixedClock,
        made.project.as_str(),
        made.bot.as_str(),
        "Review work",
        "",
    )
    .unwrap();
    let mut stale = issue.clone();
    stale.begin_review(FixedClock.now());
    let mut decided = issue.clone();
    decided.set_status(IssueStatus::Done, FixedClock.now());
    store.save_issue(&made.project, &decided).unwrap();
    assert!(!store.save_issue_if_unchanged(&made.project, &issue, &stale).unwrap());
    assert_eq!(store.issue(&made.project, issue.id()).unwrap().status(), IssueStatus::Done);
}

#[test]
fn a_completed_issue_round_trips_its_completion_time_and_legacy_files_still_load() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let store = FsStore::open(&state).unwrap();
    let made = created(&store, &tmp, "demo");

    let issue = use_cases::create_issue(
        &store,
        &FixedClock,
        made.project.as_str(),
        made.bot.as_str(),
        "Draw the parts",
        "",
    )
    .unwrap();
    use_cases::set_issue_status(
        &store,
        &FixedClock,
        made.project.as_str(),
        issue.id().as_str(),
        IssueStatus::Done,
    )
    .unwrap();

    let dir = state
        .join("projects")
        .join(made.project.as_str())
        .join("issues");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("legacy-done.toml"),
        "id = \"legacy-done\"\ntitle = \"Legacy done\"\nstatus = \"done\"\nbody = \"\"\n",
    )
    .unwrap();
    let written = fs::read_to_string(dir.join(format!("{}.toml", issue.id()))).unwrap();
    assert!(written.contains("completed_at"), "the time is stored: {written}");
    drop(store);

    let reopened = FsStore::open(&state).unwrap();
    let stored = use_cases::issue(&reopened, made.project.as_str(), issue.id().as_str()).unwrap();
    assert_eq!(stored.status(), IssueStatus::Done);
    assert_eq!(stored.completed_at(), Some(FixedClock.now()));
    let legacy = use_cases::issue(&reopened, made.project.as_str(), "legacy-done").unwrap();
    assert_eq!(legacy.status(), IssueStatus::Done);
    assert_eq!(legacy.completed_at(), None, "an old file loads without a time");
}

#[test]
fn an_issue_round_trips_priority_labels_and_links_and_legacy_rows_load_empty() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let store = FsStore::open(&state).unwrap();
    let made = created(&store, &tmp, "demo");
    let dispatch_id = Id::parse("dispatch-9").unwrap();
    let dispatch = Dispatch::start(
        dispatch_id.clone(),
        made.bot.clone(),
        Some(made.thread.clone()),
        Some(made.project.clone()),
        "draw the table",
        FixedClock.now(),
    )
    .unwrap();
    store.save_dispatch(&dispatch).unwrap();

    let mut new = use_cases::NewIssue::new("Enriched", "A body.");
    new.priority = Some(IssuePriority::High);
    new.labels = vec![" bug ".into(), "ui".into(), "bug".into()];
    new.assignee = Some(made.bot.to_string());
    new.pull_request = Some("https://github.com/acme/demo/pull/5?token=secret".into());
    new.dispatch = Some(dispatch_id.to_string());
    new.thread = Some(made.thread.to_string());
    let issue = use_cases::file_issue_with(
        &store,
        &FixedClock,
        made.project.as_str(),
        made.bot.as_str(),
        new,
    )
    .unwrap();
    drop(store);

    let reopened = FsStore::open(&state).unwrap();
    let stored = use_cases::issue(&reopened, made.project.as_str(), issue.id().as_str()).unwrap();
    assert_eq!(stored.priority(), Some(IssuePriority::High));
    assert_eq!(stored.labels(), ["bug", "ui"]);
    assert_eq!(stored.assignee(), Some(&made.bot));
    assert_eq!(
        stored.pull_request(),
        Some("https://github.com/acme/demo/pull/5")
    );
    assert_eq!(stored.dispatch(), Some(&dispatch_id));
    assert_eq!(stored.thread(), Some(&made.thread));

    let dir = state
        .join("projects")
        .join(made.project.as_str())
        .join("issues");
    fs::write(
        dir.join("legacy-row.toml"),
        "id = \"legacy-row\"\ntitle = \"Old\"\nstatus = \"todo\"\nbody = \"old body\"\n",
    )
    .unwrap();
    let legacy = use_cases::issue(&reopened, made.project.as_str(), "legacy-row").unwrap();
    assert_eq!(legacy.priority(), None);
    assert!(legacy.labels().is_empty());
    assert!(legacy.dispatch().is_none());
    assert!(legacy.thread().is_none());
    assert!(legacy.pull_request().is_none());
    assert!(legacy.assignee().is_none());
}

#[test]
fn a_bot_that_may_act_in_a_project_keeps_its_threads_across_a_restart() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let (made, reviewer, second) = {
        let store = FsStore::open(&root).unwrap();
        let made = created(&store, &tmp, "crew");
        let reviewer = use_cases::create_bot(
            &store,
            &FixedClock,
            "reviewer",
            BotKind::Specialist,
            "Reviews changes and reports findings.",
        )
        .unwrap();
        let mut project = store.project(&made.project).unwrap();
        project.add_bot(reviewer.id().clone()).unwrap();
        store.save_project(&project).unwrap();
        let second = use_cases::start_thread(
            &store,
            &FixedClock,
            reviewer.id().as_str(),
            Some(made.project.as_str()),
        )
        .unwrap();
        (made, reviewer, second)
    };

    let reopened = FsStore::open(&root).unwrap();
    let project = reopened.project(&made.project).unwrap();
    assert_eq!(project.bots(), [made.bot.clone(), reviewer.id().clone()]);
    assert_eq!(project.default_bot(), &made.bot, "the resident stays first");

    let threads = reopened.threads().unwrap();
    let mine: Vec<_> = threads
        .iter()
        .filter(|named| &named.bot == reviewer.id())
        .collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(&mine[0].thread, second.id());
    assert_eq!(mine[0].project, Some(made.project.clone()));
    assert_eq!(reopened.thread(reviewer.id(), second.id()).unwrap().bot(), reviewer.id());
}

#[test]
fn a_threads_session_is_written_in_its_own_file_and_reads_back_unchanged() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        created(&store, &tmp, "sessions")
    };

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.thread(&made.bot, &made.thread).unwrap();
    let manifest = fs::read_to_string(
        reopened
            .root()
            .join("projects")
            .join(made.project.as_str())
            .join("threads")
            .join(made.thread.as_str())
            .join("thread.toml"),
    )
    .unwrap();
    assert!(
        manifest.contains(stored.session_id().as_str()),
        "{manifest}"
    );
    assert!(manifest.contains(&format!("bot = \"{}\"", made.bot)), "{manifest}");
}

/// A version 1 project exactly as the demo state root holds one: captains with
/// plain-id threads, a transcript, an ask, kit prose, and no version key.
fn version_one(root: &Path) -> String {
    let project_dir = root.join("projects").join("01m9jp43f1000");
    let thread_dir = project_dir.join("threads").join("01m9jp43f1002");
    fs::create_dir_all(&thread_dir).unwrap();
    fs::create_dir_all(project_dir.join("asks")).unwrap();
    fs::write(
        project_dir.join("project.toml"),
        "id = \"01m9jp43f1000\"\nname = \"monkey\"\nroots = [\"/home/otter/Projects/monkey\"]\ncreated = \"2026-12-11T13:54:14.625Z\"\n\n[[captains]]\nid = \"01m9jp43f1001\"\nname = \"monkey\"\nthreads = [\"01m9jp43f1002\"]\n",
    )
    .unwrap();
    fs::write(
        project_dir.join("captain.md"),
        "# Captain for monkey\n\nYou keep this project's notes and answer the person.\n",
    )
    .unwrap();
    fs::write(project_dir.join("notes.md"), "The notes.\n").unwrap();
    fs::write(project_dir.join("crew.md"), "The crew rules.\n").unwrap();
    let transcript = "{\"id\":\"01m9jp43f1003\",\"at\":\"2026-12-11T13:54:20.000Z\",\"role\":\"person\",\"parts\":[{\"kind\":\"text\",\"text\":\"hello\"}]}\n";
    fs::write(thread_dir.join("transcript.jsonl"), transcript).unwrap();
    fs::write(
        project_dir.join("asks").join("a1.toml"),
        "id = \"a1\"\nthread = \"01m9jp43f1002\"\nat = \"2026-12-11T13:54:21.000Z\"\ntitle = \"Allow tool: bash\"\nresolution = \"answered\"\nanswer = \"Approve\"\napproval = true\noptions = [\"Approve\"]\n",
    )
    .unwrap();
    transcript.to_string()
}

#[test]
fn a_version_one_project_upgrades_in_place_and_nothing_else_moves() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let transcript = version_one(&root);
    let raw = fs::read_to_string(root.join("projects/01m9jp43f1000/project.toml")).unwrap();

    let store = FsStore::open(&root).unwrap();

    // The old file is kept, byte for byte, beside the new one.
    let backup =
        fs::read_to_string(root.join("projects/01m9jp43f1000/project.toml.v1")).unwrap();
    assert_eq!(backup, raw);
    let manifest =
        fs::read_to_string(root.join("projects/01m9jp43f1000/project.toml")).unwrap();
    assert!(manifest.contains("version = 2"), "{manifest}");
    assert!(manifest.contains("bots = [\"01m9jp43f1001\"]"), "{manifest}");
    assert!(!manifest.contains("captains"), "{manifest}");

    // The captain is a bot now, with the kit prose as its own rules.
    let project = store.project(&id("01m9jp43f1000")).unwrap();
    assert_eq!(project.bots(), [id("01m9jp43f1001")]);
    let bot = store.bot(&id("01m9jp43f1001")).unwrap();
    assert_eq!(bot.kind(), BotKind::Project);
    assert_eq!(bot.name(), "monkey");
    assert!(
        bot.charter().contains("You are monkey, the bot for the monkey project"),
        "{bot:?}"
    );
    let rules = fs::read_to_string(root.join("bots/01m9jp43f1001/rules.md")).unwrap();
    assert!(rules.contains("You keep this project's notes"), "{rules}");
    assert_eq!(
        fs::read_to_string(root.join("bots/01m9jp43f1001/notes.md")).unwrap(),
        "The notes.\n"
    );

    // The thread has its own file, the transcript is byte-identical, the ask is
    // where it was and still answers.
    let thread = store.thread(&id("01m9jp43f1001"), &id("01m9jp43f1002")).unwrap();
    assert_eq!(thread.project(), Some(&id("01m9jp43f1000")));
    assert_eq!(
        fs::read_to_string(root.join("projects/01m9jp43f1000/threads/01m9jp43f1002/transcript.jsonl"))
            .unwrap(),
        transcript
    );
    let asks = store
        .asks(&id("01m9jp43f1001"), &id("01m9jp43f1002"))
        .unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].resolution().answer(), Some("Approve"));
    let session = thread.session_id().clone();
    assert_eq!(session.as_str().len(), 36, "a session is derived for an old thread");

    // The old kit files are left for the rollback window.
    assert!(root.join("projects/01m9jp43f1000/captain.md").is_file());
    assert!(root.join("projects/01m9jp43f1000/crew.md").is_file());

    // A second open is a no-op: a version 2 file is never upgraded again.
    drop(store);
    let opened = FsStore::open(&root).unwrap();
    let again = fs::read_to_string(root.join("projects/01m9jp43f1000/project.toml")).unwrap();
    assert_eq!(again, manifest);
    assert_eq!(
        opened.thread(&id("01m9jp43f1001"), &id("01m9jp43f1002")).unwrap().session_id(),
        &session,
        "the same session on every read"
    );
}

#[test]
fn a_thread_written_before_sessions_derives_one_and_keeps_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    version_one(&root);

    let store = FsStore::open(&root).unwrap();
    let derived = store
        .thread(&id("01m9jp43f1001"), &id("01m9jp43f1002"))
        .unwrap()
        .session_id()
        .clone();
    assert_eq!(derived.as_str().len(), 36, "{}", derived.as_str());
    drop(store);

    let reopened = FsStore::open(&root).unwrap();
    assert_eq!(
        reopened
            .thread(&id("01m9jp43f1001"), &id("01m9jp43f1002"))
            .unwrap()
            .session_id(),
        &derived,
        "an old thread names the same session on every read"
    );
}

#[test]
fn the_store_makes_one_root_bot_with_a_thread_and_never_a_second() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let (bot, thread) = {
        let store = FsStore::open(&root).unwrap();
        let root_bot = store
            .bots()
            .unwrap()
            .into_iter()
            .find(|bot| bot.is_root())
            .expect("the store creates the root bot");
        assert_eq!(root_bot.name(), "Monkey");
        let named = store
            .threads()
            .unwrap()
            .into_iter()
            .find(|named| &named.bot == root_bot.id())
            .expect("the root bot has a thread of its own");
        (root_bot.id().clone(), named.thread)
    };

    let reopened = FsStore::open(&root).unwrap();
    let roots: Vec<_> = reopened
        .bots()
        .unwrap()
        .into_iter()
        .filter(|bot| bot.is_root())
        .collect();
    assert_eq!(roots.len(), 1, "exactly one root bot, on every open");
    assert_eq!(roots[0].id(), &bot);
    assert_eq!(
        reopened.threads().unwrap().iter().filter(|named| named.bot == bot).count(),
        1
    );
    assert_eq!(
        reopened.thread(&bot, &thread).unwrap().project(),
        None,
        "the root bot's thread is about no folder"
    );
    assert!(
        reopened.catch_up(&bot).unwrap().is_some(),
        "the root bot starts with a catch-up"
    );
}

#[test]
fn an_ask_and_its_answer_read_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        created(&store, &tmp, "asks")
    };

    let store = FsStore::open(&root).unwrap();
    let mut ask = Ask::new(
        id("a1"),
        FixedClock.now(),
        "Which branch?",
        Some("main or release".into()),
        vec!["main".into(), "release".into()],
    )
    .unwrap();
    ask.answer("main", FixedClock.now()).unwrap();
    store.save_ask(&made.bot, &made.thread, &ask).unwrap();
    drop(store);

    let reopened = FsStore::open(&root).unwrap();
    let asks = reopened.asks(&made.bot, &made.thread).unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].title(), "Which branch?");
    assert_eq!(asks[0].resolution().answer(), Some("main"));
    assert_eq!(asks[0].answered_at(), Some(FixedClock.now()));
    assert_eq!(asks[0].declined_at(), None);
    assert_eq!(
        reopened.ask(&made.bot, &made.thread, &id("a1")).unwrap().id(),
        &id("a1")
    );
}

#[test]
fn the_cost_the_engine_reported_reads_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        created(&store, &tmp, "cost")
    };
    let cost = monkey_app::Cost {
        usd: 0.003_850_96,
        tokens: 93_917,
        context_percent: Some(9.85),
    };
    {
        let store = FsStore::open(&root).unwrap();
        store.save_cost(&made.bot, &made.thread, &cost).unwrap();
    }

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.cost(&made.bot, &made.thread).unwrap().expect("a cost file");
    assert_eq!(stored.tokens, 93_917);
    assert!((stored.usd - cost.usd).abs() < 1e-12);
    assert_eq!(stored.context_percent, Some(9.85));
}

fn generated(id: &str, at: u64) -> Avatar {
    Avatar::generated(
        Id::parse(id).unwrap(),
        AVATAR_FILE,
        "One square app icon, flat shapes.",
        "an-image-model",
        Timestamp::from_millis(at),
    )
    .unwrap()
}

#[test]
fn an_avatar_round_trips_and_its_record_names_the_file() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "avatar");
    let avatar = generated("av1", 1_000);

    assert!(store.avatar(&made.bot).unwrap().is_none(), "no avatar is normal");

    assert!(
        store
            .save_avatar(&made.bot, None, &avatar, b"\x89PNG bytes")
            .unwrap()
    );
    let dir = root.join("bots").join(made.bot.as_str());
    assert_eq!(fs::read(dir.join("avatar.png")).unwrap(), b"\x89PNG bytes");
    assert!(dir.join("avatar.toml").is_file());

    let store = FsStore::open(&root).unwrap();
    let stored = store.avatar(&made.bot).unwrap().expect("the record survived a reopen");
    assert_eq!(stored.source(), monkey_domain::AvatarSource::Generated);
    assert_eq!(stored.prompt(), Some("One square app icon, flat shapes."));
    assert_eq!(stored.model(), Some("an-image-model"));
    assert_eq!(
        store.avatar_bytes(&made.bot, &stored).unwrap(),
        b"\x89PNG bytes"
    );
}

#[test]
fn a_generation_from_a_replaced_record_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "avatar");
    let first = generated("av1", 1_000);
    assert!(store.save_avatar(&made.bot, None, &first, b"first").unwrap());

    let second = generated("av2", 2_000);
    assert!(
        store
            .save_avatar(&made.bot, Some(first.id()), &second, b"second")
            .unwrap()
    );

    // A generation that started from the first record, finishing late.
    let late = generated("av3", 3_000);
    assert!(
        !store
            .save_avatar(&made.bot, Some(first.id()), &late, b"late")
            .unwrap(),
        "a stale generation must not overwrite a newer avatar"
    );
    let stored = store.avatar(&made.bot).unwrap().unwrap();
    assert_eq!(stored.id(), second.id());
    assert_eq!(store.avatar_bytes(&made.bot, &stored).unwrap(), b"second");
}

#[test]
fn a_generation_after_a_clear_writes_nothing_and_the_file_is_gone() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "avatar");
    let first = generated("av1", 1_000);
    assert!(store.save_avatar(&made.bot, None, &first, b"first").unwrap());

    store.clear_avatar(&made.bot).unwrap();
    assert!(store.avatar(&made.bot).unwrap().is_none());
    let dir = root.join("bots").join(made.bot.as_str());
    assert!(!dir.join("avatar.png").exists());
    assert!(!dir.join("avatar.toml").exists());

    let late = generated("av2", 2_000);
    assert!(
        !store
            .save_avatar(&made.bot, Some(first.id()), &late, b"late")
            .unwrap(),
        "a cleared avatar must stay cleared"
    );
    assert!(store.avatar(&made.bot).unwrap().is_none());
    assert!(!dir.join("avatar.png").exists());

    // Clearing twice is not an error: the bot simply has no avatar.
    store.clear_avatar(&made.bot).unwrap();
}

#[test]
fn an_avatar_record_that_names_a_missing_file_is_a_store_error() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "avatar");
    let avatar = generated("av1", 1_000);
    assert!(store.save_avatar(&made.bot, None, &avatar, b"bytes").unwrap());
    fs::remove_file(root.join("bots").join(made.bot.as_str()).join("avatar.png")).unwrap();

    let error = store.avatar_bytes(&made.bot, &avatar).unwrap_err();
    assert!(error.to_string().contains("not there"), "{error}");
}

#[test]
fn a_project_thread_is_only_reachable_through_the_bot_that_owns_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "owned");
    let other = use_cases::create_bot(
        &store,
        &FixedClock,
        "other",
        BotKind::Specialist,
        "Acts elsewhere.",
    )
    .unwrap();
    let error = store.thread(other.id(), &made.thread).unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
    assert!(session('1').as_str().len() == 36);
}

#[test]
fn a_dispatch_round_trips_with_its_typed_result_and_engine_handles() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        created(&store, &tmp, "dispatch")
    };

    let id = Id::parse("01m9tdispatch0000000000001").unwrap();
    {
        let store = FsStore::open(&root).unwrap();
        let mut dispatch = Dispatch::start(
            id.clone(),
            made.bot.clone(),
            Some(made.thread.clone()),
            Some(made.project.clone()),
            "list the repository's crates and report each one's public modules",
            Timestamp::from_millis(1_700_000_000_000),
        )
        .unwrap();
        store.save_dispatch(&dispatch).unwrap();
        let filed = store.dispatch(&id).unwrap();
        assert_eq!(filed.state(), monkey_domain::DispatchState::Queued);
        assert_eq!(filed.result(), None);

        dispatch
            .begin(
                DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22")
                    .unwrap()
                    .with_agent("dispatch-1", Some("/tmp/agents/dispatch-1.jsonl".to_string())),
            )
            .unwrap();
        dispatch
            .settle(
                DispatchResult::new(
                    "Five crates, nine public modules.",
                    vec!["README.md".to_string()],
                    vec!["monkey-domain has no serde".to_string()],
                    vec!["Where should the report live?".to_string()],
                    Some("reports/crates.md".to_string()),
                )
                .unwrap(),
                Some(0.0123),
                Some("omp/task/dispatch-1".to_string()),
                Some("/tmp/agents/dispatch-1.md".to_string()),
            )
            .unwrap();
        let dispatch = dispatch.with_duration_ms(Some(8400));
        store.save_dispatch(&dispatch).unwrap();
    }

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.dispatch(&id).unwrap();
    assert_eq!(stored.state(), monkey_domain::DispatchState::Settled);
    assert_eq!(&made.bot, stored.bot());
    assert_eq!(Some(&made.thread), stored.thread());
    let engine = stored.engine().expect("the engine handles survive");
    assert_eq!(engine.session(), "5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22");
    assert_eq!(engine.agent(), Some("dispatch-1"));
    assert_eq!(
        engine.session_file(),
        Some("/tmp/agents/dispatch-1.jsonl")
    );
    let result = stored.result().expect("the typed result survives");
    assert_eq!(result.summary(), "Five crates, nine public modules.");
    assert_eq!(result.changed(), ["README.md"]);
    assert_eq!(result.findings(), ["monkey-domain has no serde"]);
    assert_eq!(result.questions(), ["Where should the report live?"]);
    assert_eq!(result.report(), Some("reports/crates.md"));
    assert!(
        result.evidence().is_empty(),
        "an old dispatch file without evidence loads unchanged"
    );
    assert_eq!(stored.branch(), Some("omp/task/dispatch-1"));
    assert!(!stored.applied(), "an old file has not been applied");
    assert_eq!(stored.pull(), None);
    assert_eq!(stored.issue(), None);
    assert_eq!(stored.artifact(), Some("/tmp/agents/dispatch-1.md"));
    assert_eq!(stored.cost(), Some(0.0123));
    assert_eq!(stored.duration_ms(), Some(8400));

    let text = fs::read_to_string(
        reopened
            .root()
            .join("dispatches")
            .join(format!("{id}.toml")),
    )
    .unwrap();
    assert!(text.contains("state = \"settled\""), "{text}");
    assert!(text.contains("branch = \"omp/task/dispatch-1\""), "{text}");
    assert!(text.contains("summary = \"Five crates"), "{text}");
    assert!(text.contains("agent = \"dispatch-1\""), "{text}");
    assert!(!text.contains("applied"), "an unapplied dispatch omits the flag: {text}");
    assert!(reopened.dispatches().unwrap().len() == 1);

    let mut landed = stored;
    landed
        .tie(Id::parse("01m9tissue00000000000001").unwrap())
        .unwrap();
    landed.mark_applied().unwrap();
    landed
        .record_pull("https://github.com/example/repo/pull/7", 7)
        .unwrap();
    reopened.save_dispatch(&landed).unwrap();
    let again = FsStore::open(&root).unwrap().dispatch(&id).unwrap();
    assert!(again.applied());
    assert_eq!(
        again.issue().map(|issue| issue.as_str()),
        Some("01m9tissue00000000000001")
    );
    assert_eq!(again.pull().unwrap().url(), "https://github.com/example/repo/pull/7");
    assert_eq!(again.pull().unwrap().number(), 7);
}

#[test]
fn a_dispatch_round_trips_its_evidence_and_an_old_file_has_none() {
    use monkey_domain::{DispatchEvidence, EvidenceContent, EvidenceKind};

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let made = {
        let store = FsStore::open(&root).unwrap();
        created(&store, &tmp, "evidence")
    };
    let id = Id::parse("01m9tevidence000000000001").unwrap();
    let image = DispatchEvidence::file(
        EvidenceKind::ImageBefore,
        "Before",
        format!("dispatches/{id}/evidence/monkey-evidence/before.png"),
    )
    .unwrap();
    let diagram = DispatchEvidence::text(
        EvidenceKind::DiagramAfter,
        "After",
        "flowchart LR\n  a --> b",
    )
    .unwrap();
    let note = DispatchEvidence::text(
        EvidenceKind::Note,
        "After screenshot",
        "missing: monkey-evidence/after.png was not found",
    )
    .unwrap();
    {
        let store = FsStore::open(&root).unwrap();
        let mut dispatch = Dispatch::start(
            id.clone(),
            made.bot.clone(),
            None,
            Some(made.project.clone()),
            "change the flow",
            Timestamp::from_millis(1_700_000_000_000),
        )
        .unwrap();
        dispatch
            .begin(DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap())
            .unwrap();
        dispatch
            .settle(
                DispatchResult::new("did it", vec![], vec![], vec![], None)
                    .unwrap()
                    .with_evidence(vec![image.clone(), diagram.clone(), note.clone()]),
                None,
                Some("omp/task/d1".to_string()),
                None,
            )
            .unwrap();
        store.save_dispatch(&dispatch).unwrap();
    }
    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.dispatch(&id).unwrap();
    let result = stored.result().unwrap();
    assert_eq!(result.evidence(), [image.clone(), diagram.clone(), note.clone()]);
    assert_eq!(
        result.evidence()[0].content(),
        &EvidenceContent::File(format!(
            "dispatches/{id}/evidence/monkey-evidence/before.png"
        ))
    );
    let text = fs::read_to_string(reopened.root().join("dispatches").join(format!("{id}.toml")))
        .unwrap();
    assert!(text.contains("kind = \"image_before\""), "{text}");
    assert!(text.contains("kind = \"diagram_after\""), "{text}");

    // A result with no evidence writes no evidence key; an old file like it
    // loads with an empty list.
    let old_id = Id::parse("01m9tevidence000000000002").unwrap();
    {
        let store = FsStore::open(&root).unwrap();
        let mut dispatch = Dispatch::start(
            old_id.clone(),
            made.bot.clone(),
            None,
            Some(made.project.clone()),
            "old work",
            Timestamp::from_millis(1_700_000_000_000),
        )
        .unwrap();
        dispatch
            .begin(DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap())
            .unwrap();
        dispatch
            .settle(
                DispatchResult::new("old", vec![], vec![], vec![], None).unwrap(),
                None,
                Some("omp/task/d2".to_string()),
                None,
            )
            .unwrap();
        store.save_dispatch(&dispatch).unwrap();
    }
    let old_text =
        fs::read_to_string(reopened.root().join("dispatches").join(format!("{old_id}.toml")))
            .unwrap();
    assert!(!old_text.contains("[result.evidence]"), "{old_text}");
    assert!(!old_text.contains("kind ="), "{old_text}");
    let old = FsStore::open(&root).unwrap().dispatch(&old_id).unwrap();
    assert!(old.result().unwrap().evidence().is_empty());
}

#[test]
fn a_late_frame_cannot_walk_back_a_cancel() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "cancel");

    let id = Id::parse("01m9tcancel00000000000001").unwrap();
    let mut dispatch = Dispatch::start(
        id.clone(),
        made.bot.clone(),
        None,
        Some(made.project.clone()),
        "write a very long report",
        Timestamp::from_millis(1_700_000_000_000),
    )
    .unwrap();
    store.save_dispatch(&dispatch).unwrap();
    dispatch
        .begin(DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap())
        .unwrap();
    store.save_dispatch(&dispatch).unwrap();

    // The person cancels: that write wins the record.
    let mut cancelled = store.dispatch(&id).unwrap();
    cancelled.cancel("the person stopped it").unwrap();
    store.save_dispatch(&cancelled).unwrap();

    // A driver still holding the running copy (a spawn frame, then the abort the
    // cancel caused) writes through the guarded path and must read the truth.
    let mut late = dispatch.clone();
    late.bind("dispatch-1", None).unwrap();
    assert_eq!(
        store.save_live_dispatch(&late).unwrap().state(),
        monkey_domain::DispatchState::Cancelled
    );
    let mut aborted = dispatch.clone();
    aborted
        .fail("Cancelled by caller", None)
        .unwrap();
    assert_eq!(
        store.save_live_dispatch(&aborted).unwrap().state(),
        monkey_domain::DispatchState::Cancelled
    );
    let kept = store.dispatch(&id).unwrap();
    assert_eq!(kept.state(), monkey_domain::DispatchState::Cancelled);
    assert_eq!(kept.reason(), Some("the person stopped it"));
}

#[test]
fn unread_state_survives_reopening_and_a_legacy_thread_reads_quiet() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "unread");

    let first = Entry::new(id("e1"), FixedClock.now(), Role::Captain, "first answer").unwrap();
    store.append_entry(&made.bot, &made.thread, &first).unwrap();
    let unread = store.thread_unread(&made.bot, &made.thread).unwrap();
    assert_eq!(unread.seen, Some(0));
    assert_eq!(unread.unread_count, 1);
    assert!(unread.is_unread());

    use_cases::mark_thread_seen(
        &store,
        made.bot.as_str(),
        made.thread.as_str(),
        Some(first.id().as_str()),
    )
    .unwrap();
    drop(store);

    let reopened = FsStore::open(&root).unwrap();
    let thread = reopened.thread(&made.bot, &made.thread).unwrap();
    assert_eq!(thread.seen(), Some(1));
    assert_eq!(thread.unread_count(), 0);
    let second = Entry::new(id("e2"), FixedClock.now(), Role::Captain, "second answer").unwrap();
    reopened.append_entry(&made.bot, &made.thread, &second).unwrap();
    let unread = reopened.thread_unread(&made.bot, &made.thread).unwrap();
    assert_eq!(unread.seen, Some(1));
    assert_eq!(unread.unread_count, 1);

    // A thread file written before seen state existed has no cursor at all.
    let manifest = root
        .join("projects")
        .join(made.project.as_str())
        .join("threads")
        .join(made.thread.as_str())
        .join("thread.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let stripped: String = text
        .lines()
        .filter(|line| !line.starts_with("seen ="))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&manifest, format!("{stripped}\n")).unwrap();
    drop(reopened);

    let legacy = FsStore::open(&root).unwrap();
    let old = legacy.thread(&made.bot, &made.thread).unwrap();
    assert_eq!(old.seen(), None);
    assert_eq!(old.unread_count(), 0, "existing entries count as seen");
    let third = Entry::new(id("e3"), FixedClock.now(), Role::Captain, "after upgrade").unwrap();
    legacy.append_entry(&made.bot, &made.thread, &third).unwrap();
    let unread = legacy.thread_unread(&made.bot, &made.thread).unwrap();
    assert_eq!(unread.seen, Some(2), "the old history is the baseline");
    assert_eq!(unread.unread_count, 1);
}

#[test]
fn old_ask_files_without_decision_times_load_with_nulls() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "old-ask");
    let asks = root
        .join("projects")
        .join(made.project.as_str())
        .join("asks");
    fs::create_dir_all(&asks).unwrap();
    fs::write(
        asks.join("old-ask.toml"),
        format!(
            "id = \"old-ask\"\nthread = \"{}\"\nat = \"2026-12-15T16:42:15.064Z\"\n\
             title = \"Which branch?\"\noptions = [\"main\"]\nresolution = \"answered\"\n\
             answer = \"main\"\n",
            made.thread
        ),
    )
    .unwrap();
    let ask = store
        .ask(&made.bot, &made.thread, &id("old-ask"))
        .unwrap();
    assert_eq!(ask.resolution().answer(), Some("main"));
    assert_eq!(ask.answered_at(), None);
    assert_eq!(ask.declined_at(), None);
}

#[test]
fn a_proposal_keeps_its_bot_and_time_and_old_files_backfill_the_bot() {
    use monkey_domain::{Evidence, EvidenceSource, Proposal};

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "proposal");
    let evidence = |n: u64| {
        Evidence::new(
            EvidenceSource::Dispatch(id(&format!("d{n}"))),
            Timestamp::from_millis(1_700_000_000_000 + n),
            format!("row {n}"),
        )
        .unwrap()
    };
    let proposal = Proposal::start(
        id("p1"),
        "release",
        vec![evidence(1), evidence(2)],
        "Prepare releases.",
        id("a1"),
    )
    .unwrap()
    .with_name("Release helper")
    .unwrap()
    .with_proposer(made.bot.clone())
    .with_created(Timestamp::from_millis(1_700_000_001_000));
    store.save_proposal(&made.bot, &proposal).unwrap();
    drop(store);

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.proposals(&made.bot).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].proposer(), Some(&made.bot));
    assert_eq!(
        stored[0].created(),
        Some(Timestamp::from_millis(1_700_000_001_000))
    );

    let path = root
        .join("bots")
        .join(made.bot.as_str())
        .join("proposals")
        .join("p1.toml");
    let text = fs::read_to_string(&path).unwrap();
    let old: String = text
        .lines()
        .filter(|line| !line.starts_with("bot =") && !line.starts_with("created ="))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, format!("{old}\n")).unwrap();
    drop(reopened);

    let legacy = FsStore::open(&root).unwrap();
    let stored = legacy.proposals(&made.bot).unwrap();
    assert_eq!(stored[0].proposer(), Some(&made.bot), "backfilled from its folder");
    assert_eq!(stored[0].created(), None);
}

#[test]
fn attachment_parts_and_reply_refs_round_trip_and_legacy_rows_read_none() {
    use monkey_app::ports::AttachmentRequest;

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "composer");
    let transcript = root
        .join("projects")
        .join(made.project.as_str())
        .join("threads")
        .join(made.thread.as_str())
        .join("transcript.jsonl");

    fs::write(
        &transcript,
        "{\"id\":\"e0\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"person\",\
         \"parts\":[{\"kind\":\"text\",\"text\":\"legacy line\"}]}\n",
    )
    .unwrap();

    let source = tmp.path().join("source.txt");
    fs::write(&source, "attached bytes").unwrap();
    let roots = store.project(&made.project).unwrap().roots().to_vec();
    let stored = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e1"),
            0,
            &AttachmentRequest {
                path: source.to_string_lossy().to_string(),
                name: Some("Notes.txt".into()),
            },
            &roots,
            0,
        )
        .unwrap();
    assert_eq!(stored.name, "Notes.txt");
    assert_eq!(stored.size, 14);
    assert!(Path::new(&stored.path).is_absolute(), "{}", stored.path);
    assert_ne!(stored.path, source.to_string_lossy());
    assert_eq!(fs::read(&stored.path).unwrap(), b"attached bytes");

    let file_part = Part::file(stored.name.clone(), stored.size, stored.path.clone()).unwrap();
    let entry = Entry::from_parts(
        id("e1"),
        FixedClock.now(),
        Role::Person,
        vec![Part::text("see attached"), file_part.clone()],
    )
    .unwrap()
    .with_reply_to(Some(id("e0")));
    store.append_entry(&made.bot, &made.thread, &entry).unwrap();

    let reopened = FsStore::open(&root).unwrap();
    let stored_thread = reopened.thread(&made.bot, &made.thread).unwrap();
    let entries = stored_thread.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].text(), "legacy line");
    assert_eq!(entries[0].reply_to(), None, "a legacy row replies to nothing");
    assert!(
        !entries[0]
            .parts()
            .iter()
            .any(|part| matches!(part, Part::File { .. })),
        "a legacy row has no file part"
    );
    assert_eq!(entries[1].parts(), &[Part::text("see attached"), file_part]);
    assert_eq!(entries[1].reply_to(), Some(&id("e0")));
    let written = fs::read_to_string(&transcript).unwrap();
    assert!(written.contains("\"reply_to\":\"e0\""), "{written}");
    assert!(written.contains("\"kind\":\"file\""), "{written}");
}

#[test]
fn attachments_resolve_copy_cap_and_clean_up() {
    use monkey_app::ports::{
        AttachmentError, AttachmentRequest, MAX_ATTACHMENT_FILE_BYTES, MAX_ATTACHMENT_TOTAL_BYTES,
    };

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "files");
    let project = store.project(&made.project).unwrap();
    let roots = project.roots().to_vec();
    let project_root = Path::new(&roots[0]);
    fs::create_dir_all(project_root.join("docs")).unwrap();
    fs::write(project_root.join("docs/report.csv"), "a,b\n1,2\n").unwrap();

    let relative = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e1"),
            0,
            &AttachmentRequest {
                path: "docs/report.csv".into(),
                name: Some("Q4 report.csv".into()),
            },
            &roots,
            0,
        )
        .unwrap();
    assert_eq!(relative.name, "Q4 report.csv");
    assert_eq!(relative.size, 8);
    assert!(
        relative.path.ends_with("attachments/e1/0-Q4-report.csv"),
        "{}",
        relative.path
    );
    assert_eq!(fs::read(&relative.path).unwrap(), b"a,b\n1,2\n");

    let missing = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e1"),
            1,
            &AttachmentRequest {
                path: "docs/nope.txt".into(),
                name: None,
            },
            &roots,
            0,
        )
        .unwrap_err();
    assert_eq!(
        missing,
        AttachmentError::Missing {
            path: "docs/nope.txt".into()
        }
    );
    let no_project = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e1"),
            1,
            &AttachmentRequest {
                path: "notes.txt".into(),
                name: None,
            },
            &[],
            0,
        )
        .unwrap_err();
    assert!(matches!(no_project, AttachmentError::Unresolvable { .. }));

    let dir = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e1"),
            1,
            &AttachmentRequest {
                path: project_root.join("docs").to_string_lossy().to_string(),
                name: None,
            },
            &roots,
            0,
        )
        .unwrap_err();
    assert!(matches!(dir, AttachmentError::NotAFile { .. }));

    let big = tmp.path().join("big.bin");
    let file = fs::File::create(&big).unwrap();
    file.set_len(MAX_ATTACHMENT_FILE_BYTES + 1).unwrap();
    let too_large = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e2"),
            0,
            &AttachmentRequest {
                path: big.to_string_lossy().to_string(),
                name: None,
            },
            &roots,
            0,
        )
        .unwrap_err();
    assert!(
        matches!(too_large, AttachmentError::FileTooLarge { size, limit, .. } if size == MAX_ATTACHMENT_FILE_BYTES + 1 && limit == MAX_ATTACHMENT_FILE_BYTES),
        "{too_large:?}"
    );

    let small = tmp.path().join("small.txt");
    fs::write(&small, "1234567890").unwrap();
    let over_total = store
        .store_attachment(
            &made.bot,
            &made.thread,
            &id("e2"),
            0,
            &AttachmentRequest {
                path: small.to_string_lossy().to_string(),
                name: None,
            },
            &roots,
            MAX_ATTACHMENT_TOTAL_BYTES - 5,
        )
        .unwrap_err();
    assert!(
        matches!(over_total, AttachmentError::TotalTooLarge { limit, .. } if limit == MAX_ATTACHMENT_TOTAL_BYTES),
        "{over_total:?}"
    );

    store
        .discard_attachments(&made.bot, &made.thread, &id("e1"))
        .unwrap();
    assert!(!Path::new(&relative.path).exists());
    store
        .discard_attachments(&made.bot, &made.thread, &id("e1"))
        .unwrap();
}


#[test]
fn inbox_change_cursors_advance_only_on_relevant_durable_writes() {
    use monkey_app::{InboxWaitReason, StoreChanges};
    use monkey_domain::{DispatchAcknowledgement, Proposal};

    let tmp = TempDir::new().unwrap();
    let root_path = tmp.path().join("state");
    let store = FsStore::open(&root_path).unwrap();
    let root = store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .unwrap();
    let root_thread = store
        .threads()
        .unwrap()
        .into_iter()
        .find(|named| &named.bot == root.id() && named.project.is_none())
        .unwrap()
        .thread;
    let made = created(&store, &tmp, "inbox-marks");

    let cursor = |bot: &str| {
        store
            .changes()
            .wait(bot, None, 0, &|| false)
            .unwrap()
            .cursor
    };
    let wait = |bot: &str, since: &str| {
        store
            .changes()
            .wait(bot, Some(since), 0, &|| false)
            .unwrap()
    };
    let root_cursor = cursor(root.id().as_str());
    let worker_cursor = cursor(made.bot.as_str());

    let ask = Ask::new(
        id("inbox-mark-ask"),
        Timestamp::from_millis(1_700_000_000_001),
        "Which branch?",
        None,
        vec!["main".into(), "release".into()],
    )
    .unwrap();
    store.save_ask(root.id(), &root_thread, &ask).unwrap();
    let root_changed = wait(root.id().as_str(), &root_cursor);
    assert_eq!(root_changed.reason, InboxWaitReason::Changed);
    assert_eq!(
        wait(made.bot.as_str(), &worker_cursor).reason,
        InboxWaitReason::Timeout,
        "another bot's ask is not a change for this bot"
    );

    let proposed = Proposal::start(
        id("inbox-mark-proposal"),
        "release notes",
        vec![
            monkey_domain::Evidence::new(
                monkey_domain::EvidenceSource::Dispatch(id("evidence-a")),
                Timestamp::from_millis(1_700_000_000_002),
                "first",
            )
            .unwrap(),
            monkey_domain::Evidence::new(
                monkey_domain::EvidenceSource::Dispatch(id("evidence-b")),
                Timestamp::from_millis(1_700_000_000_003),
                "second",
            )
            .unwrap(),
        ],
        "Draft release notes.",
        id("inbox-mark-proposal-ask"),
    )
    .unwrap();
    let proposal_cursor = cursor(root.id().as_str());
    store.save_proposal(root.id(), &proposed).unwrap();
    assert_eq!(
        wait(root.id().as_str(), &proposal_cursor).reason,
        InboxWaitReason::Changed
    );

    let thread = monkey_domain::Thread::start(
        id("inbox-mark-thread"),
        made.bot.clone(),
        None,
        session('9'),
    );
    let thread_cursor = cursor(made.bot.as_str());
    store.create_thread_if_missing(&thread).unwrap();
    assert_eq!(
        wait(made.bot.as_str(), &thread_cursor).reason,
        InboxWaitReason::Changed
    );
    let untouched_cursor = cursor(root.id().as_str());
    assert_eq!(
        wait(root.id().as_str(), &untouched_cursor).reason,
        InboxWaitReason::Timeout,
        "creating a child thread does not wake the root inbox"
    );

    let dispatch_id = id("inbox-mark-dispatch");
    let mut dispatch = Dispatch::start(
        dispatch_id.clone(),
        made.bot.clone(),
        Some(made.thread.clone()),
        Some(made.project.clone()),
        "check the inbox",
        Timestamp::from_millis(1_700_000_000_004),
    )
    .unwrap();
    let dispatch_cursor = cursor(made.bot.as_str());
    store.save_dispatch(&dispatch).unwrap();
    assert_eq!(
        wait(made.bot.as_str(), &dispatch_cursor).reason,
        InboxWaitReason::Timeout,
        "queued work is not a completion"
    );
    dispatch
        .begin(DispatchEngine::new("6f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d23").unwrap())
        .unwrap();
    store.save_dispatch(&dispatch).unwrap();
    assert_eq!(
        wait(made.bot.as_str(), &dispatch_cursor).reason,
        InboxWaitReason::Timeout,
        "running work is not a completion"
    );
    dispatch
        .settle(
            DispatchResult::new("Done", Vec::new(), Vec::new(), Vec::new(), None).unwrap(),
            None,
            Some("omp/task/inbox-mark".to_string()),
            None,
        )
        .unwrap();
    let settled = store.save_dispatch(&dispatch).unwrap();
    let completion_cursor = cursor(made.bot.as_str());
    assert_ne!(completion_cursor, dispatch_cursor);
    let ack = DispatchAcknowledgement::new(
        made.bot.clone(),
        dispatch_id.clone(),
        settled.revision(),
        Timestamp::from_millis(1_700_000_000_005),
    );
    let recorded = store.acknowledge_dispatch(&ack).unwrap();
    assert!(matches!(
        recorded,
        monkey_app::AcknowledgeOutcome::Recorded(_)
    ));
    let acked_cursor = cursor(made.bot.as_str());
    assert_ne!(acked_cursor, completion_cursor);
    let again = store.acknowledge_dispatch(&ack).unwrap();
    assert!(matches!(
        again,
        monkey_app::AcknowledgeOutcome::AlreadyAcknowledged(_)
    ));
    assert_eq!(
        wait(made.bot.as_str(), &acked_cursor).reason,
        InboxWaitReason::Timeout,
        "an idempotent acknowledgement replay writes nothing"
    );

    let before_irrelevant = cursor(made.bot.as_str());
    let mut transcript = store.thread(&made.bot, &made.thread).unwrap();
    let entry = Entry::new(
        id("inbox-mark-entry"),
        Timestamp::from_millis(1_700_000_000_006),
        Role::Captain,
        "streaming updates",
    )
    .unwrap();
    transcript.record(entry.clone());
    store.save_thread(&transcript).unwrap();
    let after_thread = cursor(made.bot.as_str());
    assert_ne!(
        after_thread, before_irrelevant,
        "save_thread writes the thread manifest"
    );
    store.append_entry(&made.bot, &made.thread, &entry).unwrap();
    store.save_thread_seen(&made.bot, &made.thread, 99).unwrap();
    assert_eq!(
        cursor(made.bot.as_str()),
        after_thread,
        "transcript and seen writes do not wake inbox waits"
    );

    let reopened = FsStore::open(&root_path).unwrap();
    let old = reopened
        .changes()
        .wait(made.bot.as_str(), Some(&after_thread), 0, &|| false)
        .unwrap();
    assert_eq!(
        old.reason,
        InboxWaitReason::Reset,
        "a new daemon epoch resets old cursors"
    );
    let _: &StoreChanges = reopened.changes();
}

#[test]
fn digest_record_round_trips_replaces_and_reads_missing_as_none() {
    use monkey_domain::{
        BotKind, Digest, DigestCoverage, DigestDropped, DigestGitHubCoverage, DigestKind,
        DigestLine, DigestScope, DigestSuggestion, DigestTarget, SuggestionKind,
    };

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let root_bot = store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .unwrap();
    assert_eq!(store.digest(root_bot.id()).unwrap(), None);

    let coverage = DigestCoverage::new(
        Timestamp::from_millis(1_700_000_000_000),
        "mock-model",
        42,
        DigestGitHubCoverage::new(1, 2),
        DigestDropped::new(0, 1, 1, vec!["answer_ask".into()]),
        vec!["limitation".into()],
    )
    .unwrap();
    let first = Digest::new(
        root_bot.id().clone(),
        BotKind::Root,
        DigestScope::Root,
        Timestamp::from_millis(1_700_000_000_900),
        Timestamp::from_millis(1_700_000_000_100),
        "a".repeat(64),
        vec![DigestLine::new(DigestKind::Attention, "One ask waits", vec!["ask:ask-1".into()]).unwrap()],
        vec![DigestSuggestion::new(
            SuggestionKind::AnswerAsk,
            DigestTarget::Ask(Id::parse("ask-1").unwrap()),
            "Answer it",
            Some("Pick yes or no".into()),
            vec!["ask:ask-1".into()],
        )
        .unwrap()],
        coverage.clone(),
    )
    .unwrap();
    store.save_digest(&first).unwrap();
    let path = root
        .join("digests")
        .join(root_bot.id().as_str())
        .join("current.toml");
    assert!(path.exists(), "digest lands at digests/<bot>/current.toml");
    assert!(
        !root
            .join("digests")
            .join(root_bot.id().as_str())
            .join("current.tmp")
            .exists(),
        "write-then-rename leaves no temporary file"
    );
    assert_eq!(store.digest(root_bot.id()).unwrap(), Some(first.clone()));

    let reopened = FsStore::open(&root).unwrap();
    assert_eq!(
        reopened.digest(root_bot.id()).unwrap(),
        Some(first),
        "the record survives reopening the store"
    );

    let second = Digest::new(
        root_bot.id().clone(),
        BotKind::Root,
        DigestScope::Root,
        Timestamp::from_millis(1_700_000_000_999),
        Timestamp::from_millis(1_700_000_000_200),
        "b".repeat(64),
        vec![DigestLine::new(DigestKind::Fact, "Two facts", vec!["project:p1".into()]).unwrap()],
        vec![],
        coverage,
    )
    .unwrap();
    reopened.save_digest(&second).unwrap();
    assert_eq!(
        reopened.digest(root_bot.id()).unwrap(),
        Some(second),
        "a second generation replaces the single current record"
    );

    let unknown = Id::parse("unknown-bot").unwrap();
    assert_eq!(reopened.digest(&unknown).unwrap(), None);
    let child = Id::parse("unknown-bot").unwrap();
    let orphan = Digest::new(
        child,
        BotKind::Project,
        DigestScope::Bot,
        Timestamp::from_millis(1_700_000_000_999),
        Timestamp::from_millis(1_700_000_000_200),
        "c".repeat(64),
        vec![DigestLine::new(DigestKind::Fact, "orphan", vec!["ask:a".into()]).unwrap()],
        vec![],
        DigestCoverage::new(
            Timestamp::from_millis(1_700_000_000_200),
            "mock-model",
            1,
            DigestGitHubCoverage::default(),
            DigestDropped::default(),
            vec![],
        )
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        reopened.save_digest(&orphan),
        Err(monkey_app::StoreError::NotFound { .. })
    ));
}

#[test]
fn a_malformed_digest_file_is_a_store_error_not_an_empty_digest() {
    use monkey_domain::{BotKind, Digest, DigestCoverage, DigestDropped, DigestGitHubCoverage, DigestKind, DigestLine, DigestScope};

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let root_bot = store
        .bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_root())
        .unwrap();
    let dir = root.join("digests").join(root_bot.id().as_str());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("current.toml"), "digest_version = 1\nbot = [\n").unwrap();
    assert!(matches!(
        store.digest(root_bot.id()),
        Err(monkey_app::StoreError::Invalid { .. })
    ));

    let valid = Digest::new(
        root_bot.id().clone(),
        BotKind::Root,
        DigestScope::Root,
        Timestamp::from_millis(2),
        Timestamp::from_millis(1),
        "a".repeat(64),
        vec![DigestLine::new(DigestKind::Fact, "fact", vec!["bot:x".into()]).unwrap()],
        vec![],
        DigestCoverage::new(
            Timestamp::from_millis(1),
            "m",
            1,
            DigestGitHubCoverage::default(),
            DigestDropped::default(),
            vec![],
        )
        .unwrap(),
    )
    .unwrap();
    let mut text = toml::to_string(&monkey_fs::dto::DigestDto::from_domain(&valid)).unwrap();
    text = text.replace("kind = \"root\"", "kind = \"project\"");
    fs::write(dir.join("current.toml"), text).unwrap();
    assert!(
        matches!(
            store.digest(root_bot.id()),
            Err(monkey_app::StoreError::Invalid { .. })
        ),
        "scope/kind mismatch and bot mismatch are invalid records"
    );
}

#[test]
fn root_answer_round_trips_restarts_and_legacy_or_unknown_rows_keep_text_fallback() {
    use monkey_domain::{
        RootAnswer, RootAnswerAction, RootAnswerActionKind, RootAnswerItem, RootAnswerSection,
        RootAnswerSectionKind, RootAnswerSource, RootAnswerSourceKind, RootAnswerStatus,
        RootAnswerTarget,
    };
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct OldEntryDto {
        id: String,
        at: String,
        role: String,
        parts: Vec<monkey_fs::dto::PartDto>,
    }

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let made = created(&store, &tmp, "typed-answer");
    let transcript = root
        .join("projects")
        .join(made.project.as_str())
        .join("threads")
        .join(made.thread.as_str())
        .join("transcript.jsonl");
    let issue_ref = "issue:p1:i1";
    let target = RootAnswerTarget::Issue {
        project: id("p1"),
        issue: id("i1"),
    };
    let answer = RootAnswer::new(
        id("person-1"),
        RootAnswerStatus::Partial,
        FixedClock.now(),
        vec!["Projects were omitted from this snapshot.".into()],
        vec![RootAnswerSection::new(
            RootAnswerSectionKind::Status,
            "Needs attention",
            vec![RootAnswerItem::new(
                "A recorded issue is in review.",
                vec![issue_ref.to_string()],
            )
            .unwrap()],
        )
        .unwrap()],
        vec![RootAnswerSource::new(
            issue_ref,
            RootAnswerSourceKind::Issue,
            RootAnswerSourceKind::Issue.default_label(),
            FixedClock.now(),
            target.clone(),
        )
        .unwrap()],
        vec![RootAnswerAction::new(
            RootAnswerActionKind::OpenIssue,
            RootAnswerActionKind::OpenIssue.default_label(),
            target,
            vec![issue_ref.to_string()],
        )
        .unwrap()],
    )
    .unwrap();
    let entry = Entry::new(
        id("typed-entry"),
        FixedClock.now(),
        Role::Captain,
        "Two issues need attention.",
    )
    .unwrap()
    .with_root_answer(Some(answer.clone()));
    store.append_entry(&made.bot, &made.thread, &entry).unwrap();

    let line = fs::read_to_string(&transcript).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(line.lines().next().unwrap()).unwrap();
    assert_eq!(parsed["root_answer"]["version"], 1);
    assert_eq!(parsed["root_answer"]["person_entry_id"], "person-1");
    assert_eq!(parsed["root_answer"]["status"], "partial");
    assert_eq!(parsed["root_answer"]["observed_at"], "2023-11-14T22:13:20.000Z");
    assert_eq!(parsed["root_answer"]["sections"][0]["kind"], "status");
    assert_eq!(parsed["root_answer"]["sources"][0]["ref"], issue_ref);
    assert_eq!(parsed["root_answer"]["sources"][0]["kind"], "issue");
    assert_eq!(parsed["root_answer"]["sources"][0]["target"]["kind"], "issue");
    assert_eq!(parsed["root_answer"]["actions"][0]["kind"], "open_issue");
    assert_eq!(parsed["parts"][0]["kind"], "text");
    assert_eq!(parsed["parts"][0]["text"], "Two issues need attention.");
    assert!(
        parsed["parts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|part| part["kind"] != "root_answer"),
        "the annotation is a top-level field, not an unknown Part variant: {line}"
    );
    let old: OldEntryDto = serde_json::from_str(line.lines().next().unwrap())
        .expect("an old top-level entry reader ignores unknown root_answer fields");
    assert_eq!(old.id, "typed-entry");
    assert_eq!(old.role, "captain");
    assert_eq!(old.at, "2023-11-14T22:13:20.000Z");
    assert_eq!(old.parts.len(), 1);
    let rejected_part: Result<monkey_fs::dto::PartDto, _> = serde_json::from_value(serde_json::json!({
        "kind": "root_answer",
        "answer": parsed["root_answer"]
    }));
    assert!(
        rejected_part.is_err(),
        "an old tagged PartDto decoder would reject an unknown variant, so v1 keeps it top-level"
    );

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.thread(&made.bot, &made.thread).unwrap();
    assert_eq!(stored.entries().len(), 1);
    assert_eq!(stored.entries()[0].text(), "Two issues need attention.");
    assert_eq!(stored.entries()[0].root_answer(), Some(&answer));
    assert_eq!(stored.entries()[0].root_answer().unwrap().sources()[0].reference(), issue_ref);
    assert_eq!(
        stored.entries()[0].root_answer().unwrap().actions()[0].target(),
        &RootAnswerTarget::Issue {
            project: id("p1"),
            issue: id("i1")
        }
    );
    assert!(stored.entries()[0].root_answer().unwrap().sources()[0].fields().is_empty());

    let retry = Entry::new(
        id("typed-entry"),
        FixedClock.now(),
        Role::Captain,
        "Two issues need attention.",
    )
    .unwrap()
    .with_root_answer(Some(answer.clone()));
    assert!(
        !reopened
            .append_entry_once(&made.bot, &made.thread, &retry)
            .unwrap(),
        "retry after reopen sees the committed entry id"
    );
    assert_eq!(
        reopened.thread(&made.bot, &made.thread).unwrap().entries().len(),
        1
    );

    let mut lines = fs::read_to_string(&transcript).unwrap();
    lines.push_str("{\"id\":\"legacy-1\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"captain\",\"parts\":[{\"kind\":\"text\",\"text\":\"legacy fallback\"}]}\n");
    lines.push_str("{\"id\":\"future-1\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"captain\",\"parts\":[{\"kind\":\"text\",\"text\":\"future fallback\"}],\"root_answer\":{\"version\":99,\"person_entry_id\":\"p\",\"status\":\"complete\",\"observed_at\":\"2023-11-14T22:13:20.000Z\",\"sections\":[]}}\n");
    lines.push_str("{\"id\":\"missing-1\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"captain\",\"parts\":[{\"kind\":\"text\",\"text\":\"missing fallback\"}],\"root_answer\":{\"version\":1}}\n");
    lines.push_str("{\"id\":\"badkind-1\",\"at\":\"2023-11-14T22:13:20.000Z\",\"role\":\"captain\",\"parts\":[{\"kind\":\"text\",\"text\":\"bad kind fallback\"}],\"root_answer\":{\"version\":1,\"person_entry_id\":\"person-1\",\"status\":\"complete\",\"observed_at\":\"2023-11-14T22:13:20.000Z\",\"sections\":[{\"kind\":\"mystery\",\"title\":\"Mystery\",\"items\":[{\"text\":\"x\",\"refs\":[\"issue:p1:i1\"]}]}],\"sources\":[{\"ref\":\"issue:p1:i1\",\"kind\":\"issue\",\"label\":\"Recorded issue\",\"observed_at\":\"2023-11-14T22:13:20.000Z\",\"target\":{\"kind\":\"issue\",\"project\":\"p1\",\"issue\":\"i1\"}}],\"actions\":[]}}\n");
    fs::write(&transcript, lines).unwrap();
    let read = FsStore::open(&root)
        .unwrap()
        .thread(&made.bot, &made.thread)
        .unwrap();
    let entries = read.entries();
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[0].root_answer(), Some(&answer));
    assert_eq!(entries[1].text(), "legacy fallback");
    assert_eq!(entries[1].root_answer(), None);
    assert_eq!(entries[2].text(), "future fallback");
    assert_eq!(entries[2].root_answer(), None);
    assert_eq!(entries[3].text(), "missing fallback");
    assert_eq!(entries[3].root_answer(), None);
    assert_eq!(entries[4].text(), "bad kind fallback");
    assert_eq!(entries[4].root_answer(), None);
}
