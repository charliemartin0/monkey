//! The invariants a project, a plan and a routine hold, tested through the
//! public model only.

use std::time::Duration;

use monkey_domain::{
    Annotation, AnnotationKind, DomainError, Entry, Gate, Id, Plan, Project, Role, Routine,
    Timestamp,
};

fn id(value: &str) -> Id {
    Id::parse(value).unwrap()
}

fn project() -> Project {
    Project::start(
        id("p1"),
        "monkey",
        vec!["/home/otter/Projects/monkey".into()],
        Timestamp::from_millis(1),
        id("t1"),
    )
    .unwrap()
}

#[test]
fn a_project_starts_with_its_captain_and_that_captains_thread() {
    let project = project();
    assert_eq!(project.captain().thread().id(), &id("t1"));
    assert_eq!(project.thread().id(), &id("t1"));
    assert!(project.thread().entries().is_empty());
    assert_eq!(project.name(), "monkey");
}

#[test]
fn a_project_without_a_name_or_a_folder_is_refused() {
    let error = Project::start(
        id("p1"),
        "  ",
        vec!["/tmp".into()],
        Timestamp::from_millis(1),
        id("t1"),
    )
    .unwrap_err();
    assert!(matches!(error, DomainError::Invalid(_)));
    assert!(error.to_string().contains("name"), "{error}");

    let error = Project::start(id("p1"), "x", vec![], Timestamp::from_millis(1), id("t1"))
        .unwrap_err();
    assert!(error.to_string().contains("folder"), "{error}");
}

#[test]
fn an_entry_cannot_be_empty_and_a_person_can_talk_to_the_captain() {
    let mut project = project();
    let empty = Entry::new(
        id("e0"),
        Timestamp::from_millis(2),
        Role::Person,
        "   ",
    )
    .unwrap_err();
    assert!(matches!(empty, DomainError::Invalid(_)));

    let entry = Entry::new(
        id("e1"),
        Timestamp::from_millis(2),
        Role::Person,
        "hello",
    )
    .unwrap();
    project.record(entry.clone());
    assert_eq!(project.thread().entries(), [entry]);
}

#[test]
fn a_plan_starts_open_at_revision_one() {
    let plan = Plan::start(id("pl1"), "Ship it", "# Plan\n\nOne step.\n").unwrap();
    assert_eq!(plan.gate(), Gate::Open);
    assert_eq!(plan.latest().number(), 1);
    assert_eq!(plan.latest().markdown(), "# Plan\n\nOne step.\n");
    assert!(plan.annotations().is_empty());
}

#[test]
fn markup_blocks_approval_until_a_revision_answers_it() {
    let mut plan = Plan::start(id("pl1"), "Plan", "one\ntwo\n").unwrap();
    let annotation = Annotation::new(
        id("an1"),
        plan.latest().number(),
        "two",
        AnnotationKind::Comment,
        "why two?",
        None,
    )
    .unwrap();
    plan.annotate(annotation).unwrap();

    let error = plan.approve().unwrap_err();
    assert!(error.to_string().contains("cannot approve"), "{error}");
    assert_eq!(plan.gate(), Gate::Open);
    assert!(!plan.annotations()[0].addressed());

    assert_eq!(plan.revise("one\ntwo, because\n"), 2);
    assert!(plan.annotations()[0].addressed(), "the revision answered the markup");
    plan.approve().unwrap();
    assert_eq!(plan.gate(), Gate::Approved);
}

#[test]
fn markup_on_an_old_revision_is_refused() {
    let mut plan = Plan::start(id("pl1"), "Plan", "one\n").unwrap();
    plan.revise("one\ntwo\n");
    let stale = Annotation::new(
        id("an1"),
        1,
        "one",
        AnnotationKind::Delete,
        "gone",
        None,
    )
    .unwrap();
    let error = plan.annotate(stale).unwrap_err();
    assert!(error.to_string().contains("revision 1"), "{error}");
}

#[test]
fn a_replace_without_replacement_text_is_not_markup() {
    let error = Annotation::new(
        id("an1"),
        1,
        "text",
        AnnotationKind::Replace,
        "clearer",
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("replacement"), "{error}");

    let replacement = Annotation::new(
        id("an1"),
        1,
        "text",
        AnnotationKind::Replace,
        "clearer",
        Some("other text".into()),
    )
    .unwrap();
    assert_eq!(replacement.replacement(), Some("other text"));
    assert!(!replacement.addressed());
}

#[test]
fn an_annotation_needs_an_anchor() {
    let error = Annotation::new(id("an1"), 1, "  ", AnnotationKind::Comment, "hm", None).unwrap_err();
    assert!(error.to_string().contains("anchor"), "{error}");
}

#[test]
fn a_routine_is_due_on_its_interval_and_not_right_after_it_fires() {
    let mut routine = Routine::new("morning", "read the notes", Duration::from_secs(60)).unwrap();
    let start = Timestamp::from_millis(1_000);
    assert!(routine.is_due(start));
    routine.fired(start);
    assert!(!routine.is_due(Timestamp::from_millis(50_000)));
    assert!(routine.is_due(Timestamp::from_millis(61_000)));
}

#[test]
fn a_routine_needs_a_name_a_prompt_and_a_positive_interval() {
    assert!(Routine::new("", "prompt", Duration::from_secs(1)).is_err());
    assert!(Routine::new("name", "", Duration::from_secs(1)).is_err());
    assert!(Routine::new("name", "prompt", Duration::from_secs(0)).is_err());
    assert!(Routine::new("with space", "prompt", Duration::from_secs(1)).is_err());
}
