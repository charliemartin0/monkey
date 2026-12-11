//! The use cases against in-memory ports: the order of writes, the rules in the
//! prompt, and the plan gate.

use std::sync::Mutex;

use monkey_app::ports::{Clock, Model, ModelError, ProjectRules, ProjectStore, Prompt, Root};
use monkey_app::{StoreError, use_cases};
use monkey_domain::{
    AnnotationKind, DomainError, Gate, Id, Issue, IssueStatus, Plan, Project, Routine, Thread,
    Timestamp,
};

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(1_700_000_000_000)
    }
}

#[derive(Default)]
struct MemoryStore {
    projects: Mutex<Vec<Project>>,
    plans: Mutex<Vec<(String, Plan)>>,
    routines: Mutex<Vec<(String, Routine)>>,
    issues: Mutex<Vec<(String, Issue)>>,
    rules: Mutex<ProjectRules>,
}

impl MemoryStore {
    fn with_rules(rules: ProjectRules) -> MemoryStore {
        MemoryStore {
            rules: Mutex::new(rules),
            ..MemoryStore::default()
        }
    }
}

impl ProjectStore for MemoryStore {
    fn resolve_root(&self, folder: &str) -> Result<Root, StoreError> {
        Ok(Root {
            path: folder.to_string(),
            name: folder.rsplit('/').next().unwrap_or("project").to_string(),
        })
    }

    fn projects(&self) -> Result<Vec<Project>, StoreError> {
        Ok(self.projects.lock().unwrap().clone())
    }

    fn project(&self, id: &Id) -> Result<Project, StoreError> {
        self.projects
            .lock()
            .unwrap()
            .iter()
            .find(|project| project.id() == id)
            .cloned()
            .ok_or_else(|| StoreError::NotFound {
                kind: "project",
                id: id.to_string(),
            })
    }

    fn append_entry(
        &self,
        project: &Id,
        thread: &Id,
        entry: &monkey_domain::Entry,
    ) -> Result<(), StoreError> {
        let mut projects = self.projects.lock().unwrap();
        let stored = projects
            .iter_mut()
            .find(|known| known.id() == project)
            .ok_or_else(|| StoreError::NotFound {
                kind: "project",
                id: project.to_string(),
            })?;
        stored
            .record_on(thread.clone(), entry.clone())
            .map_err(|error| StoreError::Invalid {
                what: "thread",
                why: error.to_string(),
            })
    }

    fn save_project(&self, project: &Project) -> Result<(), StoreError> {
        let mut projects = self.projects.lock().unwrap();
        projects.retain(|known| known.id() != project.id());
        projects.push(project.clone());
        Ok(())
    }

    fn rules(&self, _project: &Project) -> Result<ProjectRules, StoreError> {
        Ok(self.rules.lock().unwrap().clone())
    }

    fn plans(&self, project: &Id) -> Result<Vec<Plan>, StoreError> {
        Ok(self
            .plans
            .lock()
            .unwrap()
            .iter()
            .filter(|(owner, _)| owner == project.as_str())
            .map(|(_, plan)| plan.clone())
            .collect())
    }

    fn plan(&self, project: &Id, plan: &Id) -> Result<Plan, StoreError> {
        self.plans
            .lock()
            .unwrap()
            .iter()
            .find(|(owner, known)| owner == project.as_str() && known.id() == plan)
            .map(|(_, plan)| plan.clone())
            .ok_or_else(|| StoreError::NotFound {
                kind: "plan",
                id: plan.to_string(),
            })
    }

    fn save_plan(&self, project: &Id, plan: &Plan) -> Result<(), StoreError> {
        let mut plans = self.plans.lock().unwrap();
        plans.retain(|(owner, known)| !(owner == project.as_str() && known.id() == plan.id()));
        plans.push((project.to_string(), plan.clone()));
        Ok(())
    }

    fn issues(&self, project: &Id) -> Result<Vec<Issue>, StoreError> {
        Ok(self
            .issues
            .lock()
            .unwrap()
            .iter()
            .filter(|(owner, _)| owner == project.as_str())
            .map(|(_, issue)| issue.clone())
            .collect())
    }

    fn issue(&self, project: &Id, issue: &Id) -> Result<Issue, StoreError> {
        self.issues
            .lock()
            .unwrap()
            .iter()
            .find(|(owner, known)| owner == project.as_str() && known.id() == issue)
            .map(|(_, issue)| issue.clone())
            .ok_or_else(|| StoreError::NotFound {
                kind: "issue",
                id: issue.to_string(),
            })
    }

    fn save_issue(&self, project: &Id, issue: &Issue) -> Result<(), StoreError> {
        let mut issues = self.issues.lock().unwrap();
        issues.retain(|(owner, known)| !(owner == project.as_str() && known.id() == issue.id()));
        issues.push((project.to_string(), issue.clone()));
        Ok(())
    }

    fn routines(&self, project: &Id) -> Result<Vec<Routine>, StoreError> {
        Ok(self
            .routines
            .lock()
            .unwrap()
            .iter()
            .filter(|(owner, _)| owner == project.as_str())
            .map(|(_, routine)| routine.clone())
            .collect())
    }

    fn save_routine(&self, project: &Id, routine: &Routine) -> Result<(), StoreError> {
        let mut routines = self.routines.lock().unwrap();
        routines.retain(|(owner, known)| {
            !(owner == project.as_str() && known.name() == routine.name())
        });
        routines.push((project.to_string(), routine.clone()));
        Ok(())
    }
}

/// Records the prompt it was handed and answers with a fixed line.
struct RecordingModel {
    seen: Mutex<Vec<Prompt>>,
    answer: String,
}

impl RecordingModel {
    fn new(answer: &str) -> RecordingModel {
        RecordingModel {
            seen: Mutex::new(Vec::new()),
            answer: answer.to_string(),
        }
    }

    fn prompts(&self) -> Vec<Prompt> {
        self.seen.lock().unwrap().clone()
    }
}

impl Model for RecordingModel {
    fn reply(&self, prompt: &Prompt) -> Result<String, ModelError> {
        self.seen.lock().unwrap().push(prompt.clone());
        Ok(self.answer.clone())
    }
}

fn rules() -> ProjectRules {
    ProjectRules {
        captain: "Answer in one line.".into(),
        crew: "Stay inside the roots.".into(),
        notes: "The person prefers short answers.".into(),
        agents: vec![("/tmp/demo/AGENTS.md".into(), "Run the tests.".into())],
    }
}

#[test]
fn creating_a_project_makes_its_captain_with_it() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    assert_eq!(project.name(), "demo");
    assert_eq!(project.roots(), ["/home/otter/demo"]);
    assert_eq!(store.projects().unwrap(), vec![project.clone()]);
    assert!(!project.first_thread().id().as_str().is_empty());
}

#[test]
fn a_second_project_for_the_same_folder_is_refused() {
    let store = MemoryStore::default();
    let first = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let error = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap_err();
    assert!(error.to_string().contains(first.id().as_str()), "{error}");
}

#[test]
fn a_turn_sends_the_rules_and_stores_both_halves() {
    let store = MemoryStore::with_rules(rules());
    let model = RecordingModel::new("done");
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let (message, answer) = use_cases::take_turn(
        &store,
        &model,
        &FixedClock,
        project.id().as_str(),
        project.first_thread().id().as_str(),
        "hello",
    )
    .unwrap();

    assert_eq!(message.text(), "hello");
    assert_eq!(answer.text(), "done");

    let prompt = &model.prompts()[0];
    assert!(prompt.system.contains("Answer in one line."));
    assert!(prompt.system.contains("Run the tests."));
    assert!(prompt.system.contains("The person prefers short answers."));
    assert_eq!(prompt.history.len(), 1);
    assert_eq!(prompt.history[0].text, "hello");

    let stored = store.project(project.id()).unwrap();
    assert_eq!(stored.first_thread().entries().len(), 2);
    assert_eq!(stored.first_thread().entries()[1].text(), "done");
}

#[test]
fn the_model_reads_a_table_and_a_graph_as_named_parts() {
    use monkey_domain::{Part, Point, Series};

    struct TableBackend;
    impl Model for TableBackend {
        fn reply(&self, prompt: &Prompt) -> Result<String, ModelError> {
            assert_eq!(
                prompt.history[0].text,
                "The week.\n[table: 2 columns, 1 rows]\n[graph: Requests, 1 series]"
            );
            Ok("read it".into())
        }
    }

    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let parts = vec![
        Part::text("The week."),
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
    ];
    let entry = monkey_domain::Entry::from_parts(
        Id::parse("e1").unwrap(),
        FixedClock.now(),
        monkey_domain::Role::Person,
        parts,
    )
    .unwrap();
    store
        .append_entry(project.id(), project.first_thread().id(), &entry)
        .unwrap();

    use_cases::take_turn(
        &store,
        &TableBackend,
        &FixedClock,
        project.id().as_str(),
        project.first_thread().id().as_str(),
        "and now?",
    )
    .unwrap();
}

#[test]
fn a_failed_model_call_leaves_the_persons_message_stored() {
    struct Broken;
    impl Model for Broken {
        fn reply(&self, _: &Prompt) -> Result<String, ModelError> {
            Err(ModelError::Unconfigured("no key".into()))
        }
    }
    let store = MemoryStore::with_rules(rules());
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();

    let error = use_cases::take_turn(
        &store,
        &Broken,
        &FixedClock,
        project.id().as_str(),
        project.first_thread().id().as_str(),
        "are you there?",
    )
    .unwrap_err();
    assert!(error.to_string().contains("no key"), "{error}");

    let stored = store.project(project.id()).unwrap();
    assert_eq!(stored.first_thread().entries().len(), 1, "the person's words survive");
    assert_eq!(stored.first_thread().entries()[0].text(), "are you there?");
}

#[test]
fn a_turn_on_a_thread_that_is_not_the_captains_is_refused() {
    let store = MemoryStore::with_rules(rules());
    let model = RecordingModel::new("hi");
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let error = use_cases::take_turn(
        &store,
        &model,
        &FixedClock,
        project.id().as_str(),
        "someone-else",
        "hello",
    )
    .unwrap_err();
    assert!(error.to_string().contains("thread"), "{error}");
    assert!(model.prompts().is_empty(), "the model was never called");
}

#[test]
fn a_plan_is_stored_and_markup_blocks_approval_until_revised() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let plan = use_cases::save_plan(
        &store,
        &FixedClock,
        project.id().as_str(),
        "Ship the loop",
        "# Plan\n\nDo the thing.\n",
    )
    .unwrap();
    assert_eq!(plan.gate(), Gate::Open);

    use_cases::annotate_plan(
        &store,
        &FixedClock,
        project.id().as_str(),
        plan.id().as_str(),
        "Do the thing.",
        AnnotationKind::Comment,
        "which thing?",
        None,
    )
    .unwrap();

    let error = use_cases::approve_plan(&store, project.id().as_str(), plan.id().as_str())
        .unwrap_err();
    assert!(error.to_string().contains("cannot approve"), "{error}");

    use_cases::revise_plan(
        &store,
        project.id().as_str(),
        plan.id().as_str(),
        "# Plan\n\nThe thing.\n",
    )
    .unwrap();
    let approved = use_cases::approve_plan(&store, project.id().as_str(), plan.id().as_str()).unwrap();
    assert_eq!(approved.gate(), Gate::Approved);
    assert!(use_cases::may_implement(&approved));
}

#[test]
fn ids_are_unique_and_sortable_across_one_millisecond() {
    let store = MemoryStore::default();
    let first = use_cases::create_project(&store, &FixedClock, "/a").unwrap();
    let second = use_cases::create_project(&store, &FixedClock, "/b").unwrap();
    assert_ne!(first.id(), second.id(), "the same millisecond still makes two ids");
    assert!(!first.id().as_str().is_empty());
}

#[test]
fn a_domain_error_carries_no_status_of_its_own() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let error = use_cases::save_plan(
        &store,
        &FixedClock,
        project.id().as_str(),
        "",
        "no title",
    )
    .unwrap_err();
    assert!(matches!(
        error,
        monkey_app::UseCaseError::Domain(DomainError::Invalid(_))
    ));
}

#[test]
fn a_due_routine_wakes_the_captain_once_and_records_when_it_ran() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    use_cases::add_routine(
        &store,
        project.id().as_str(),
        "morning",
        60,
        "read the notes and say what changed",
    )
    .unwrap();

    let fired = use_cases::fire_due_routines(&store, &FixedClock).unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].entry.role(), monkey_domain::Role::Routine);
    assert_eq!(fired[0].entry.text(), "read the notes and say what changed");

    let stored = store.project(project.id()).unwrap();
    assert_eq!(stored.first_thread().entries().len(), 1, "a wake-up is a transcript entry");
    assert_eq!(stored.first_thread().entries()[0].role(), monkey_domain::Role::Routine);

    let again = use_cases::fire_due_routines(&store, &FixedClock).unwrap();
    assert!(again.is_empty(), "the interval has not passed");
}

#[test]
fn a_routine_that_is_not_due_is_left_alone() {
    struct Later;
    impl Clock for Later {
        fn now(&self) -> Timestamp {
            Timestamp::from_millis(1_700_000_120_000)
        }
    }
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    use_cases::add_routine(&store, project.id().as_str(), "hourly", 3_600, "check").unwrap();
    use_cases::fire_due_routines(&store, &FixedClock).unwrap();
    assert!(use_cases::fire_due_routines(&store, &Later).unwrap().is_empty());
}

#[test]
fn a_restored_project_keeps_the_entries_of_its_thread() {
    let project = Project::restore(
        Id::parse("p1").unwrap(),
        "demo",
        vec!["/tmp/demo".into()],
        Timestamp::from_millis(1),
        vec![
            monkey_domain::Captain::restore(
                Id::parse("c1").unwrap(),
                "demo",
                vec![Thread::restore(Id::parse("t1").unwrap(), vec![])],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    assert!(project.first_thread().entries().is_empty());
}

#[test]
fn an_issue_is_created_in_todo_and_moves_to_done() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let id = project.id().to_string();

    let captain = project.first_captain().id().to_string();
    let issue =
        use_cases::create_issue(&store, &FixedClock, &id, &captain, "  Draw the parts  ", "")
            .unwrap();
    assert_eq!(issue.title(), "Draw the parts");
    assert_eq!(issue.captain().as_str(), captain, "the captain that filed it");
    assert_eq!(issue.status(), IssueStatus::Todo);
    assert_eq!(use_cases::issues(&store, &id).unwrap(), vec![issue.clone()]);

    let moved = use_cases::set_issue_status(
        &store,
        &id,
        issue.id().as_str(),
        IssueStatus::Done,
    )
    .unwrap();
    assert_eq!(moved.status(), IssueStatus::Done);
    assert_eq!(
        use_cases::issue(&store, &id, issue.id().as_str()).unwrap().status(),
        IssueStatus::Done
    );
}

#[test]
fn an_issue_without_a_title_is_refused_and_nothing_is_stored() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let id = project.id().to_string();
    let captain = project.first_captain().id().to_string();
    assert!(use_cases::create_issue(&store, &FixedClock, &id, &captain, "   ", "body").is_err());
    assert!(
        use_cases::create_issue(&store, &FixedClock, &id, "nobody", "a title", "body").is_err(),
        "only a captain of the project files an issue"
    );
    assert!(use_cases::issues(&store, &id).unwrap().is_empty());
}
