//! The state layer: what a project and its captain are on disk, and what
//! survives reopening the store.

use std::fs;
use std::path::Path;

use monkey_core::{AnnotationKind, Role, Store};
use tempfile::TempDir;

fn project_folder(root: &Path, name: &str) -> std::path::PathBuf {
    let folder = root.join(name);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("lib.rs"), "fn main() {}\n").unwrap();
    folder
}

#[test]
fn creating_a_project_creates_its_captain_and_keeps_agents_md_out_of_kit_state() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "demo");
    fs::write(folder.join("AGENTS.md"), "Use two spaces.\n").unwrap();
    let store = Store::open(tmp.path().join("state")).unwrap();

    let project = store.create_project(&folder).unwrap();

    let dir = store.project_dir(&project.id);
    for file in ["project.toml", "captain.md", "notes.md", "crew.md"] {
        assert!(dir.join(file).is_file(), "{file} should exist");
    }
    assert!(
        !dir.join("AGENTS.md").exists(),
        "AGENTS.md belongs in the project folder, not kit state"
    );
    assert!(dir.join("threads").join(&project.thread).join("transcript.jsonl").is_file());
    assert!(dir.join("routines").is_dir());
    assert!(dir.join("plans").is_dir());

    let captain = fs::read_to_string(dir.join("captain.md")).unwrap();
    assert!(captain.contains("Captain for demo"), "{captain}");
    assert!(
        captain.contains(&project.roots[0]),
        "the captain's rules name the project's folder"
    );

    let on_disk: toml::Value =
        toml::from_str(&fs::read_to_string(dir.join("project.toml")).unwrap()).unwrap();
    assert_eq!(on_disk["name"].as_str(), Some("demo"));
    assert_eq!(on_disk["thread"].as_str(), Some(project.thread.as_str()));
    assert_eq!(
        on_disk["roots"][0].as_str(),
        Some(fs::canonicalize(&folder).unwrap().to_string_lossy().as_ref())
    );
}

#[test]
fn a_project_and_its_captain_survive_reopening_the_store() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "kept");
    let root = tmp.path().join("state");

    let created = {
        let store = Store::open(&root).unwrap();
        store.create_project(&folder).unwrap()
    };

    let store = Store::open(&root).unwrap();
    let listed = store.list_projects().unwrap();
    assert_eq!(listed, vec![created.clone()], "the project is still there after reopening");
    assert_eq!(store.project(&created.id).unwrap(), created);
}

#[test]
fn a_transcript_survives_reopening_the_store() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "talk");
    let root = tmp.path().join("state");
    let project = {
        let store = Store::open(&root).unwrap();
        let project = store.create_project(&folder).unwrap();
        store.append(&project.id, &project.thread, Role::User, "hello").unwrap();
        store
            .append(&project.id, &project.thread, Role::Captain, "hi there")
            .unwrap();
        project
    };

    let store = Store::open(&root).unwrap();
    let transcript = store.transcript(&project.id, &project.thread).unwrap();
    assert_eq!(
        transcript.iter().map(|e| (e.role, e.text.as_str())).collect::<Vec<_>>(),
        vec![(Role::User, "hello"), (Role::Captain, "hi there")]
    );
    assert!(transcript.iter().all(|e| !e.id.is_empty()));
}

#[test]
fn a_second_project_on_the_same_folder_is_refused() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "twice");
    let store = Store::open(tmp.path().join("state")).unwrap();
    let first = store.create_project(&folder).unwrap();

    let error = store.create_project(&folder).unwrap_err().to_string();
    assert!(error.contains(&first.id), "{error}");
    assert_eq!(store.list_projects().unwrap().len(), 1);
}

#[test]
fn a_project_needs_a_real_folder() {
    let tmp = TempDir::new().unwrap();
    let store = Store::open(tmp.path().join("state")).unwrap();
    let error = store.create_project(&tmp.path().join("missing")).unwrap_err();
    assert!(error.to_string().contains("io error"), "{error}");
    let file = tmp.path().join("file.txt");
    fs::write(&file, "x").unwrap();
    let error = store.create_project(&file).unwrap_err();
    assert!(error.to_string().contains("not a folder"), "{error}");
}

#[test]
fn plan_versions_pile_up_and_latest_reads_the_newest() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "plans");
    let store = Store::open(tmp.path().join("state")).unwrap();
    let project = store.create_project(&folder).unwrap();

    let plan = store
        .create_plan(&project.id, "Ship the slice", "# Plan\n\nStep one.\n")
        .unwrap();
    assert_eq!(store.plan_versions(&project.id, &plan.id).unwrap(), vec![1]);

    let second = store
        .add_version(&project.id, &plan.id, "# Plan\n\nStep one.\n\nStep two.\n")
        .unwrap();
    assert_eq!(second.version, 2);
    assert_eq!(store.plan_versions(&project.id, &plan.id).unwrap(), vec![1, 2]);

    let latest = store.latest_version(&project.id, &plan.id).unwrap();
    assert_eq!(latest.version, 2);
    assert!(latest.markdown.contains("Step two."));
    assert_eq!(store.list_plans(&project.id).unwrap(), vec![plan]);
}

#[test]
fn an_annotation_round_trips_for_every_kind() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "markup");
    let root = tmp.path().join("state");
    let (project, plan, written) = {
        let store = Store::open(&root).unwrap();
        let project = store.create_project(&folder).unwrap();
        let plan = store.create_plan(&project.id, "Plan", "one\ntwo\nthree\n").unwrap();
        let written = vec![
            store
                .annotate(&project.id, &plan.id, 1, "one", AnnotationKind::Comment, "why?", None)
                .unwrap(),
            store
                .annotate(&project.id, &plan.id, 1, "two", AnnotationKind::Delete, "gone", None)
                .unwrap(),
            store
                .annotate(
                    &project.id,
                    &plan.id,
                    1,
                    "three",
                    AnnotationKind::Replace,
                    "better",
                    Some("three, but clearer"),
                )
                .unwrap(),
        ];
        (project, plan, written)
    };

    let store = Store::open(&root).unwrap();
    let read = store.annotations(&project.id, &plan.id).unwrap();
    assert_eq!(read, written);
    assert_eq!(read[0].kind, AnnotationKind::Comment);
    assert_eq!(read[1].kind, AnnotationKind::Delete);
    assert_eq!(read[2].kind, AnnotationKind::Replace);
    assert_eq!(read[2].replacement.as_deref(), Some("three, but clearer"));
    assert!(read.iter().all(|a| a.version == 1 && !a.id.is_empty()));
}

#[test]
fn a_replace_annotation_needs_replacement_text() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "bad");
    let store = Store::open(tmp.path().join("state")).unwrap();
    let project = store.create_project(&folder).unwrap();
    let plan = store.create_plan(&project.id, "Plan", "text\n").unwrap();

    let error = store
        .annotate(&project.id, &plan.id, 1, "text", AnnotationKind::Replace, "why", None)
        .unwrap_err();
    assert!(error.to_string().contains("replacement"), "{error}");
    assert!(store.annotations(&project.id, &plan.id).unwrap().is_empty());
}

#[test]
fn rules_are_read_fresh_from_disk_and_agents_md_comes_from_the_folder() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "rules");
    fs::write(folder.join("AGENTS.md"), "Write tests first.\n").unwrap();
    let store = Store::open(tmp.path().join("state")).unwrap();
    let project = store.create_project(&folder).unwrap();

    let rules = store.rules(&project).unwrap();
    assert!(rules.captain.contains("Captain for rules"), "{}", rules.captain);
    assert!(rules.crew.contains("Crew"), "{}", rules.crew);
    assert_eq!(rules.agents.len(), 1);
    assert_eq!(rules.agents[0].1, "Write tests first.\n");

    fs::write(store.project_dir(&project.id).join("captain.md"), "Answer in one line.\n").unwrap();
    assert_eq!(store.rules(&project).unwrap().captain, "Answer in one line.\n");

    fs::write(folder.join("AGENTS.md"), "Match the surrounding style.\n").unwrap();
    assert_eq!(
        store.rules(&project).unwrap().agents[0].1,
        "Match the surrounding style.\n"
    );
}

#[test]
fn a_thread_that_is_not_the_captains_is_not_found() {
    let tmp = TempDir::new().unwrap();
    let folder = project_folder(tmp.path(), "threads");
    let store = Store::open(tmp.path().join("state")).unwrap();
    let project = store.create_project(&folder).unwrap();

    let error = store.append(&project.id, "someone-else", Role::User, "hi").unwrap_err();
    assert!(error.to_string().contains("thread"), "{error}");
}
