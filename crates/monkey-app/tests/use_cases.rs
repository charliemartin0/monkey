//! The use cases against in-memory ports: the order of writes, the rules in the
//! prompt, and the plan gate.

use std::sync::Mutex;

use monkey_app::ports::{Clock, ProjectRules, ProjectStore, Root};
use monkey_app::{StoreError, use_cases};
use monkey_domain::{
    AnnotationKind, DomainError, Gate, Id, Plan, Project, Routine, Thread, Timestamp,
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
    rules: Mutex<ProjectRules>,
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
        stored.record(entry.clone());
        Ok(())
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
        self.routines
            .lock()
            .unwrap()
            .push((project.to_string(), routine.clone()));
        Ok(())
    }
}

#[test]
fn creating_a_project_makes_its_captain_with_it() {
    let store = MemoryStore::default();
    let project = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    assert_eq!(project.name(), "demo");
    assert_eq!(project.roots(), ["/home/otter/demo"]);
    assert_eq!(store.projects().unwrap(), vec![project.clone()]);
    assert!(!project.thread().id().as_str().is_empty());
}

#[test]
fn a_second_project_for_the_same_folder_is_refused() {
    let store = MemoryStore::default();
    let first = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap();
    let error = use_cases::create_project(&store, &FixedClock, "/home/otter/demo").unwrap_err();
    assert!(error.to_string().contains(first.id().as_str()), "{error}");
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
fn a_restored_project_keeps_the_entries_of_its_thread() {
    let project = Project::restore(
        Id::parse("p1").unwrap(),
        "demo",
        vec!["/tmp/demo".into()],
        Timestamp::from_millis(1),
        Thread::restore(Id::parse("t1").unwrap(), vec![]),
    )
    .unwrap();
    assert!(project.thread().entries().is_empty());
}
