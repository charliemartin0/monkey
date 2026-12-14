//! The filesystem adapter: what lands on disk, and what reads back after the
//! store is reopened.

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
    AnnotationKind, Ask, Entry, Gate, IssueStatus, Part, Point, Role, Routine, Series, SessionId,
    Timestamp,
};
use monkey_fs::FsStore;
use tempfile::TempDir;

struct FixedClock;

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

    fn answer(&self, _ask: &monkey_domain::Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured("no dialogs here".into()))
    }

    fn decline(&self, _ask: &monkey_domain::Id) -> Result<(), EngineError> {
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

fn folder(root: &Path, name: &str) -> std::path::PathBuf {
    let folder = root.join(name);
    fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn creating_a_project_writes_its_captain_and_keeps_agents_md_out_of_kit_state() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "demo");
    fs::write(folder.join("AGENTS.md"), "Run the tests first.\n").unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();

    let project = use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();

    let dir = store.root().join("projects").join(project.id().as_str());
    for file in ["project.toml", "captain.md", "notes.md", "crew.md"] {
        assert!(dir.join(file).is_file(), "{file} should exist");
    }
    assert!(!dir.join("AGENTS.md").exists(), "AGENTS.md stays with the code");
    assert!(
        dir.join("threads")
            .join(project.first_thread().id().as_str())
            .join("transcript.jsonl")
            .is_file()
    );
    assert!(dir.join("routines").is_dir());
    assert!(dir.join("plans").is_dir());

    let captain = fs::read_to_string(dir.join("captain.md")).unwrap();
    assert!(captain.contains("Captain for demo"), "{captain}");
    let manifest = fs::read_to_string(dir.join("project.toml")).unwrap();
    assert!(manifest.contains("[[captains]]"), "{manifest}");
    assert!(manifest.contains(project.first_thread().id().as_str()), "{manifest}");
    assert!(manifest.contains("demo"), "{manifest}");
}

#[test]
fn a_project_and_its_conversation_read_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "talk");
    let root = tmp.path().join("state");
    let project = {
        let store = FsStore::open(&root).unwrap();
        let project =
            use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
        use_cases::take_turn(
            &store,
            &EchoEngine,
            &FixedClock,
            project.id().as_str(),
            project.first_thread().id().as_str(),
            "hello",
        )
        .unwrap();
        project
    };

    let store = FsStore::open(&root).unwrap();
    let listed = store.projects().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id(), project.id());
    let transcript = &listed[0].first_thread().entries();
    assert_eq!(transcript.len(), 2);
    assert_eq!(transcript[0].text(), "hello");
    assert_eq!(transcript[1].text(), "you said: hello");
    assert_eq!(transcript[1].role(), monkey_domain::Role::Captain);
}

#[test]
fn a_multi_part_entry_round_trips_through_the_store() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "parts");
    let root = tmp.path().join("state");
    let store = FsStore::open(&root).unwrap();
    let project =
        use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();

    let parts = vec![
        Part::text("Numbers for the week."),
        Part::Tool {
            call: "call_1".into(),
            name: "bash".into(),
            command: "seq 1 2".into(),
            output: vec!["1".into(), "2".into()],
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
    let entry = Entry::from_parts(
        monkey_domain::Id::parse("e1").unwrap(),
        FixedClock.now(),
        Role::Captain,
        parts.clone(),
    )
    .unwrap();
    store
        .append_entry(project.id(), project.first_thread().id(), &entry)
        .unwrap();

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.project(project.id()).unwrap();
    let read = &stored.first_thread().entries()[0];
    assert_eq!(read.parts(), parts.as_slice());
    assert_eq!(read.role(), Role::Captain);
}

#[test]
fn rules_are_read_fresh_every_time() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "rules");
    fs::write(folder.join("AGENTS.md"), "Old rule.\n").unwrap();
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let project = use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();

    let rules = store.rules(&project).unwrap();
    assert_eq!(rules.agents[0].1, "Old rule.\n");
    assert!(rules.captain.contains("Captain for rules"));

    fs::write(
        store.root().join("projects").join(project.id().as_str()).join("captain.md"),
        "Answer in one line.\n",
    )
    .unwrap();
    fs::write(folder.join("AGENTS.md"), "New rule.\n").unwrap();

    let rules = store.rules(&store.project(project.id()).unwrap()).unwrap();
    assert_eq!(rules.captain, "Answer in one line.\n");
    assert_eq!(rules.agents[0].1, "New rule.\n");
}

#[test]
fn a_plan_and_its_markup_round_trip() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "plans");
    let root = tmp.path().join("state");
    let (project, plan) = {
        let store = FsStore::open(&root).unwrap();
        let project =
            use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
        let plan = use_cases::save_plan(
            &store,
            &FixedClock,
            project.id().as_str(),
            "Ship the loop",
            "# Plan\n\nOne step.\n",
        )
        .unwrap();
        use_cases::annotate_plan(
            &store,
            &FixedClock,
            project.id().as_str(),
            plan.id().as_str(),
            "One step.",
            AnnotationKind::Replace,
            "too vague",
            Some("One concrete step."),
        )
        .unwrap();
        use_cases::revise_plan(
            &store,
            project.id().as_str(),
            plan.id().as_str(),
            "# Plan\n\nOne concrete step.\n",
        )
        .unwrap();
        (project, plan)
    };

    let store = FsStore::open(&root).unwrap();
    let read = store.plan(project.id(), plan.id()).unwrap();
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

    use_cases::approve_plan(&store, project.id().as_str(), plan.id().as_str()).unwrap();
    let approved = FsStore::open(&root)
        .unwrap()
        .plan(project.id(), plan.id())
        .unwrap();
    assert_eq!(approved.gate(), Gate::Approved);

    let dir = store.root().join("projects").join(project.id().as_str()).join("plans").join(plan.id().as_str());
    assert!(dir.join("v1.md").is_file(), "revision files are plain markdown");
    assert!(dir.join("v2.md").is_file());
    assert!(dir.join("annotations.jsonl").is_file());
}

#[test]
fn a_routine_round_trips_and_keeps_its_last_run() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "routines");
    let store = FsStore::open(tmp.path().join("state")).unwrap();
    let project = use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
    let mut routine =
        Routine::new("morning", "read the notes", std::time::Duration::from_secs(60)).unwrap();
    routine.fired(FixedClock.now());
    store.save_routine(project.id(), &routine).unwrap();

    let read = FsStore::open(store.root())
        .unwrap()
        .routines(project.id())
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
    let error = store
        .project(&monkey_domain::Id::parse("missing").unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
}

#[test]
fn an_issue_round_trips_and_keeps_its_status_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "demo");
    let state = tmp.path().join("state");
    let store = FsStore::open(&state).unwrap();
    let project = use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
    let id = project.id().to_string();

    let captain = project.first_captain().id().to_string();
    let issue = use_cases::create_issue(
        &store,
        &FixedClock,
        &id,
        &captain,
        "Draw the parts",
        "A table, a graph.",
    )
    .unwrap();
    let path = state
        .join("projects")
        .join(&id)
        .join("issues")
        .join(format!("{}.toml", issue.id()));
    assert!(path.is_file(), "an issue is one file: {}", path.display());

    use_cases::set_issue_status(&store, &id, issue.id().as_str(), IssueStatus::InProgress).unwrap();
    drop(store);

    let reopened = FsStore::open(&state).unwrap();
    let issues = use_cases::issues(&reopened, &id).unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].title(), "Draw the parts");
    assert_eq!(issues[0].body(), "A table, a graph.");
    assert_eq!(issues[0].status(), IssueStatus::InProgress);
}

#[test]
fn a_captain_and_its_threads_read_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "crew");
    let root = tmp.path().join("state");
    let id = {
        let store = FsStore::open(&root).unwrap();
        let created =
            use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
        let mut project = store.project(created.id()).unwrap();
        project
            .start_captain(
                monkey_domain::Id::parse("c2").unwrap(),
                "reviewer",
                monkey_domain::Id::parse("t2").unwrap(),
                session('2'),
            )
            .unwrap();
        project
            .start_thread(
                &monkey_domain::Id::parse("c2").unwrap(),
                monkey_domain::Id::parse("t3").unwrap(),
                session('3'),
            )
            .unwrap();
        store.save_project(&project).unwrap();
        created.id().clone()
    };

    let reopened = FsStore::open(&root).unwrap();
    let project = reopened.project(&id).unwrap();
    let names: Vec<&str> = project.captains().iter().map(|c| c.name()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[1], "reviewer");
    let threads: Vec<&str> = project
        .captain(&monkey_domain::Id::parse("c2").unwrap())
        .unwrap()
        .threads()
        .iter()
        .map(|thread| thread.id().as_str())
        .collect();
    assert_eq!(threads, ["t2", "t3"]);
}

#[test]
fn a_threads_session_is_written_and_reads_back_unchanged() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "sessions");
    let root = tmp.path().join("state");
    let (id, thread, minted) = {
        let store = FsStore::open(&root).unwrap();
        let project =
            use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
        (
            project.id().clone(),
            project.first_thread().id().clone(),
            project.first_thread().session_id().clone(),
        )
    };

    let reopened = FsStore::open(&root).unwrap();
    let project = reopened.project(&id).unwrap();
    let stored = project.thread(&thread).unwrap();
    assert_eq!(stored.session_id(), &minted, "the session is immutable");
    let manifest = fs::read_to_string(
        reopened
            .root()
            .join("projects")
            .join(id.as_str())
            .join("project.toml"),
    )
    .unwrap();
    assert!(manifest.contains(minted.as_str()), "{manifest}");
}

#[test]
fn a_thread_written_before_sessions_derives_one_and_keeps_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("state");
    let project_dir = root.join("projects").join("old");
    fs::create_dir_all(project_dir.join("threads").join("t1")).unwrap();
    fs::write(
        project_dir.join("project.toml"),
        "id = \"old\"\nname = \"old\"\nroots = [\"/tmp/old\"]\ncreated = \"2026-01-01T00:00:00.000Z\"\nthread = \"t1\"\n",
    )
    .unwrap();

    let store = FsStore::open(&root).unwrap();
    let project = store.project(&monkey_domain::Id::parse("old").unwrap()).unwrap();
    let derived = project.first_thread().session_id().clone();
    assert_eq!(derived.as_str().len(), 36, "{}", derived.as_str());
    drop(store);

    let reopened = FsStore::open(&root).unwrap();
    let project = reopened
        .project(&monkey_domain::Id::parse("old").unwrap())
        .unwrap();
    assert_eq!(
        project.first_thread().session_id(),
        &derived,
        "an old thread names the same session on every read"
    );
}

#[test]
fn an_ask_and_its_answer_read_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "asks");
    let root = tmp.path().join("state");
    let (id, thread) = {
        let store = FsStore::open(&root).unwrap();
        let project =
            use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
        (project.id().clone(), project.first_thread().id().clone())
    };

    let store = FsStore::open(&root).unwrap();
    let mut ask = Ask::new(
        monkey_domain::Id::parse("a1").unwrap(),
        FixedClock.now(),
        "Allow tool: bash",
        Some("Command: echo hi".into()),
        vec!["Approve".into(), "Deny".into()],
        true,
    )
    .unwrap();
    ask.answer("Approve").unwrap();
    store.save_ask(&id, &thread, &ask).unwrap();
    drop(store);

    let reopened = FsStore::open(&root).unwrap();
    let asks = reopened.asks(&id, &thread).unwrap();
    assert_eq!(asks.len(), 1);
    assert!(asks[0].is_approval());
    assert_eq!(asks[0].title(), "Allow tool: bash");
    assert_eq!(asks[0].resolution().answer(), Some("Approve"));
}

#[test]
fn the_cost_the_engine_reported_reads_back_after_reopening() {
    let tmp = TempDir::new().unwrap();
    let folder = folder(tmp.path(), "cost");
    let root = tmp.path().join("state");
    let (id, thread) = {
        let store = FsStore::open(&root).unwrap();
        let project =
            use_cases::create_project(&store, &FixedClock, folder.to_str().unwrap()).unwrap();
        (project.id().clone(), project.first_thread().id().clone())
    };
    let cost = monkey_app::Cost {
        usd: 0.003_850_96,
        tokens: 93_917,
        context_percent: Some(9.85),
    };
    {
        let store = FsStore::open(&root).unwrap();
        store.save_cost(&id, &thread, &cost).unwrap();
    }

    let reopened = FsStore::open(&root).unwrap();
    let stored = reopened.cost(&id, &thread).unwrap().expect("a cost file");
    assert_eq!(stored.tokens, 93_917);
    assert!((stored.usd - cost.usd).abs() < 1e-12);
    assert_eq!(stored.context_percent, Some(9.85));
}
