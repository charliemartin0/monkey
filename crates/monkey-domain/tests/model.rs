//! The invariants a project, a plan and a routine hold, tested through the
//! public model only.

use std::time::Duration;

use monkey_domain::{
    Annotation, AnnotationKind, DomainError, Entry, Gate, Id, Part, Plan, Point, Project, Role,
    Routine, Series, SessionId, Timestamp,
};

fn id(value: &str) -> Id {
    Id::parse(value).unwrap()
}

/// A distinct, valid session id per thread in these tests.
fn session(tail: char) -> SessionId {
    SessionId::parse(format!("23557197-b940-4ce3-9c74-aa101cb9e43{tail}")).unwrap()
}

fn project() -> Project {
    Project::start(
        id("p1"),
        "monkey",
        vec!["/home/otter/Projects/monkey".into()],
        Timestamp::from_millis(1),
        id("c1"),
        id("t1"),
        session('1'),
    )
    .unwrap()
}

#[test]
fn a_project_starts_with_its_captain_and_that_captains_thread() {
    let project = project();
    let captain = project.captain(&id("c1")).expect("one captain");
    assert_eq!(captain.name(), "monkey");
    assert_eq!(captain.first_thread().id(), &id("t1"));
    assert_eq!(project.first_thread().id(), &id("t1"));
    assert!(project.thread(&id("t1")).unwrap().entries().is_empty());
    assert!(project.thread(&id("nope")).is_none());
    assert_eq!(project.name(), "monkey");
}

#[test]
fn a_captain_owns_its_threads_and_a_project_can_hold_more_than_one() {
    let mut project = project();
    project
        .start_captain(id("c2"), "Reviewer", id("t2"), session('2'))
        .unwrap();
    project
        .start_thread(&id("c1"), id("t3"), session('3'))
        .unwrap();

    let captains: Vec<&str> = project.captains().iter().map(|c| c.name()).collect();
    assert_eq!(captains, ["monkey", "Reviewer"], "in the order they arrived");

    let first = project.captain(&id("c1")).unwrap();
    let threads: Vec<&str> = first.threads().iter().map(|t| t.id().as_str()).collect();
    assert_eq!(threads, ["t1", "t3"], "a captain's oldest thread first");
    assert_eq!(project.thread(&id("t2")).unwrap().id(), &id("t2"));

    assert!(
        project
            .start_captain(id("c2"), "again", id("t9"), session('9'))
            .is_err()
    );
    assert!(
        project
            .start_thread(&id("c1"), id("t1"), session('8'))
            .is_err(),
        "a thread id is used once"
    );
    assert!(
        project
            .start_thread(&id("nope"), id("t9"), session('7'))
            .is_err()
    );

    let entry = Entry::new(id("e1"), Timestamp::from_millis(2), Role::Person, "hi").unwrap();
    project.record_on(id("t2"), entry.clone()).unwrap();
    assert_eq!(
        project.thread(&id("t2")).unwrap().entries(),
        std::slice::from_ref(&entry)
    );
    assert!(project.record_on(id("nope"), entry).is_err());
}

#[test]
fn a_project_without_a_name_or_a_folder_is_refused() {
    let error = Project::start(
        id("p1"),
        "  ",
        vec!["/tmp".into()],
        Timestamp::from_millis(1),
        id("c1"),
        id("t1"),
        session('1'),
    )
    .unwrap_err();
    assert!(matches!(error, DomainError::Invalid(_)));
    assert!(error.to_string().contains("name"), "{error}");

    let error = Project::start(
        id("p1"),
        "x",
        vec![],
        Timestamp::from_millis(1),
        id("c1"),
        id("t1"),
        session('1'),
    )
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
    assert_eq!(project.thread(&id("t1")).unwrap().entries(), [entry]);
}

#[test]
fn an_entry_can_carry_a_table_a_graph_and_a_report_beside_its_text() {
    let series = Series::new(
        "requests",
        vec![Point::new(0.0, 3.0), Point::new(1.0, 9.0)],
    )
    .unwrap();
    let parts = vec![
        Part::text("The week in numbers."),
        Part::table(
            vec!["day".into(), "requests".into()],
            vec![
                vec!["mon".into(), "3".into()],
                vec!["tue".into(), "9".into()],
            ],
        )
        .unwrap(),
        Part::graph("Requests", vec![series]).unwrap(),
        Part::report("Write-up", "Three on Monday, nine on Tuesday.").unwrap(),
    ];
    let entry = Entry::from_parts(
        id("e1"),
        Timestamp::from_millis(2),
        Role::Captain,
        parts.clone(),
    )
    .unwrap();

    assert_eq!(entry.parts(), parts.as_slice());
    assert_eq!(entry.text(), "The week in numbers.");
    assert_eq!(
        entry.parts()[1].summary(),
        "[table: 2 columns, 2 rows]",
        "a part the reader cannot see is still named"
    );
    assert_eq!(entry.parts()[2].summary(), "[graph: Requests, 1 series]");
    assert_eq!(entry.parts()[3].summary(), "[report: Write-up]");
}

#[test]
fn a_tool_part_is_a_row_of_its_own_with_every_line_it_printed() {
    // A call that printed nothing is still a call: an empty output does not make
    // the entry blank.
    let part = Part::Tool {
        call: "call_1".into(),
        name: "bash".into(),
        command: "true".into(),
        output: Vec::new(),
    };
    let entry = Entry::from_parts(id("e1"), Timestamp::from_millis(2), Role::Captain, vec![part])
        .expect("a finished call is never a blank part");
    assert_eq!(entry.text(), "", "a tool prints no prose");
    assert_eq!(entry.parts()[0].summary(), "[tool: bash, 0 lines]");
}

#[test]
fn a_table_row_that_does_not_fit_its_columns_is_refused() {
    let error = Part::table(
        vec!["a".into(), "b".into()],
        vec![vec!["only one".into()]],
    )
    .unwrap_err();
    assert!(error.to_string().contains("2 values"), "{error}");
    assert!(Part::table(vec![], vec![]).is_err());
}

#[test]
fn a_graph_needs_a_title_a_series_and_a_point() {
    assert!(Part::graph("", vec![Series::new("s", vec![Point::new(0.0, 1.0)]).unwrap()]).is_err());
    assert!(Part::graph("throughput", vec![]).is_err());
    assert!(Series::new("s", vec![]).is_err());
    assert!(Series::new("", vec![Point::new(0.0, 1.0)]).is_err());
}

#[test]
fn an_entry_needs_at_least_one_part_and_not_only_blank_ones() {
    let at = Timestamp::from_millis(1);
    assert!(Entry::from_parts(id("e1"), at, Role::Person, vec![]).is_err());
    assert!(
        Entry::from_parts(id("e1"), at, Role::Person, vec![Part::text("   ")]).is_err()
    );
    assert!(Part::report("", "body").is_err());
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
