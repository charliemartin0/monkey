//! The invariants a project, a plan and a routine hold, tested through the
//! public model only.

use std::time::Duration;

use monkey_domain::{
    Annotation, AnnotationKind, AVATAR_FILE, Avatar, AvatarSource, Bot, BotKind, Dispatch,
    DispatchEngine, DispatchResult, DispatchState, DomainError, Entry, Evidence, EvidenceSource, Gate,
    Id, Part, Plan, Project, Proposal, ProposalState, Role, Routine, SessionId, Thread, Timestamp,
    ToolStatus,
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
        vec![id("b1")],
    )
    .unwrap()
}

#[test]
fn a_project_carries_the_bots_that_may_act_in_it_default_first() {
    let project = project();
    assert_eq!(project.bots(), [id("b1")]);
    assert_eq!(project.default_bot(), &id("b1"));
    assert!(project.allows(&id("b1")));
    assert!(!project.allows(&id("nope")));
    assert_eq!(project.name(), "monkey");
    assert!(project.bots().len() == 1, "a project starts with one bot");
}

#[test]
fn a_project_can_take_more_bots_but_never_the_same_one_twice() {
    let mut project = project();
    project.add_bot(id("b2")).unwrap();
    assert_eq!(project.bots(), [id("b1"), id("b2")], "in the order they arrived");
    assert_eq!(project.default_bot(), &id("b1"), "the default stays first");

    let error = project.add_bot(id("b2")).unwrap_err();
    assert!(error.to_string().contains("already acts"), "{error}");
}

#[test]
fn a_thread_belongs_to_exactly_one_bot_and_may_name_a_project() {
    let thread = Thread::start(id("t1"), id("b1"), Some(id("p1")), session('1'));
    assert_eq!(thread.bot(), &id("b1"));
    assert_eq!(thread.project(), Some(&id("p1")));
    assert!(thread.entries().is_empty());

    let restored = Thread::restore(
        id("t1"),
        id("b1"),
        Some(id("p1")),
        session('1'),
        Vec::new(),
    );
    assert_eq!(restored.seen(), None, "a thread file without a cursor reads none");
    assert_eq!(
        restored.with_seen(Some(0)),
        thread,
        "a thread read back with its cursor is the thread written"
    );

    let rootless = Thread::start(id("t2"), id("b9"), None, session('2'));
    assert_eq!(rootless.project(), None, "the root bot's thread has no folder");
    assert_eq!(rootless.bot(), &id("b9"));
}

#[test]
fn the_root_bot_acts_everywhere_and_another_bot_only_where_listed() {
    let project = project();
    let root = Bot::start(id("b0"), "Monkey", BotKind::Root, "Routes work.").unwrap();
    let resident = Bot::start(id("b1"), "monkey", BotKind::Project, "Keeps this folder.").unwrap();
    let stranger = Bot::start(id("b2"), "Reviewer", BotKind::Specialist, "Reviews.").unwrap();

    assert!(root.may_act_in(&project), "the root bot is implicitly allowed");
    assert!(resident.may_act_in(&project));
    assert!(!stranger.may_act_in(&project), "a specialist is not implied");
}

#[test]
fn a_bot_sees_only_the_level_below_it_in_its_roster() {
    let root = Bot::start(id("b0"), "Monkey", BotKind::Root, "Routes work.").unwrap();
    let resident = Bot::start(id("b1"), "monkey", BotKind::Project, "Keeps this folder.").unwrap();
    let other = Bot::start(id("b2"), "other", BotKind::Project, "Keeps another folder.").unwrap();
    let reviewer = Bot::start(id("b3"), "Reviewer", BotKind::Specialist, "Reviews.").unwrap();

    assert!(root.sees_in_roster(&resident));
    assert!(root.sees_in_roster(&other));
    assert!(!root.sees_in_roster(&reviewer));
    assert!(!root.sees_in_roster(&root));

    assert!(resident.sees_in_roster(&reviewer));
    assert!(!resident.sees_in_roster(&root), "no expanding upward");
    assert!(!resident.sees_in_roster(&other), "a project bot sees specialists only");

    assert!(!reviewer.sees_in_roster(&root));
    assert!(!reviewer.sees_in_roster(&resident));
    assert!(!reviewer.sees_in_roster(&reviewer));
}

#[test]
fn a_bot_needs_a_name_a_kind_and_a_charter_of_at_most_two_thousand_characters() {
    assert!(
        Bot::start(id("b1"), "  ", BotKind::Project, "charter").is_err(),
        "a name cannot be blank"
    );
    assert!(
        Bot::start(id("b1"), "monkey", BotKind::Project, "   ").is_err(),
        "a charter cannot be blank"
    );
    let long = "x".repeat(monkey_domain::CHARTER_LIMIT + 1);
    let error = Bot::start(id("b1"), "monkey", BotKind::Project, long).unwrap_err();
    assert!(error.to_string().contains("2000"), "{error}");

    let exact = "x".repeat(monkey_domain::CHARTER_LIMIT);
    assert!(Bot::start(id("b1"), "monkey", BotKind::Project, exact).is_ok());

    for (kind, text) in [
        (BotKind::Root, "root"),
        (BotKind::Project, "project"),
        (BotKind::Specialist, "specialist"),
    ] {
        assert_eq!(BotKind::parse(text), Some(kind));
        assert_eq!(kind.as_str(), text);
    }
    assert_eq!(BotKind::parse("captain"), None);
}

#[test]
fn a_project_without_a_name_a_folder_or_a_bot_is_refused() {
    let error = Project::start(
        id("p1"),
        "  ",
        vec!["/tmp".into()],
        Timestamp::from_millis(1),
        vec![id("b1")],
    )
    .unwrap_err();
    assert!(matches!(error, DomainError::Invalid(_)));
    assert!(error.to_string().contains("name"), "{error}");

    let error = Project::start(
        id("p1"),
        "x",
        vec![],
        Timestamp::from_millis(1),
        vec![id("b1")],
    )
    .unwrap_err();
    assert!(error.to_string().contains("folder"), "{error}");

    let error = Project::start(id("p1"), "x", vec!["/tmp".into()], Timestamp::from_millis(1), vec![])
        .unwrap_err();
    assert!(error.to_string().contains("bot"), "{error}");

    let error = Project::start(
        id("p1"),
        "x",
        vec!["/tmp".into()],
        Timestamp::from_millis(1),
        vec![id("b1"), id("b1")],
    )
    .unwrap_err();
    assert!(error.to_string().contains("twice"), "{error}");
}

#[test]
fn an_entry_cannot_be_empty_and_a_person_can_talk_to_their_bot() {
    let mut thread = Thread::start(id("t1"), id("b1"), Some(id("p1")), session('1'));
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
    thread.record(entry.clone());
    assert_eq!(thread.entries(), [entry]);
}

#[test]
fn an_entry_can_name_the_work_it_belongs_to_and_the_state_it_reached() {
    let at = Timestamp::from_millis(3);
    let plain = Entry::new(id("e1"), at, Role::Captain, "hello").unwrap();
    assert_eq!(plain.work(), None, "an entry is outside any work by default");
    assert_eq!(plain.work_state(), None, "and has no state to journal");

    let worked = plain.clone().with_work(Some(id("w1")));
    assert_eq!(worked.work(), Some(&id("w1")));
    assert_eq!(worked.work_state(), None, "a work has no state until one is written");
    assert_eq!(worked.id(), plain.id());
    assert_eq!(worked.at(), plain.at());
    assert_eq!(worked.role(), plain.role());
    assert_eq!(worked.parts(), plain.parts());

    let journaled = worked
        .clone()
        .with_work_state(Some(" running ".to_string()));
    assert_eq!(journaled.work_state(), Some("running"), "the state is trimmed");
    let blank = worked.clone().with_work_state(Some("   ".to_string()));
    assert_eq!(blank.work_state(), None, "an empty state is the same as none");

    let cleared = journaled.with_work(None).with_work_state(None);
    assert_eq!(cleared, plain, "clearing the work leaves the entry as it was");
}

#[test]
fn tool_status_and_entry_duration_are_optional_and_additive() {
    assert_eq!(ToolStatus::Ok.as_str(), "ok");
    assert_eq!(ToolStatus::Failed.as_str(), "failed");
    assert_eq!(ToolStatus::parse(" ok "), Some(ToolStatus::Ok));
    assert_eq!(ToolStatus::parse("failed"), Some(ToolStatus::Failed));
    assert_eq!(ToolStatus::parse("other"), None);

    let part = Part::Tool {
        call: "c1".into(),
        name: "bash".into(),
        command: "false".into(),
        output: vec!["boom".into()],
        duration_ms: Some(700),
        exit_code: Some(3),
        status: Some(ToolStatus::Failed),
    };
    assert_eq!(part.summary(), "[tool: bash, 1 lines]");
    let legacy = Part::Tool {
        call: "c2".into(),
        name: "read".into(),
        command: "src/main.rs".into(),
        output: vec![],
        duration_ms: None,
        exit_code: None,
        status: None,
    };
    assert_eq!(legacy.summary(), "[tool: read, 0 lines]");

    let plain = Entry::new(id("e1"), Timestamp::from_millis(3), Role::Captain, "done").unwrap();
    assert_eq!(plain.duration_ms(), None, "an ordinary entry carries no duration");
    let timed = plain.clone().with_duration_ms(Some(1200));
    assert_eq!(timed.duration_ms(), Some(1200));
    assert_eq!(timed.with_duration_ms(None), plain);
}

#[test]
fn an_entry_can_carry_the_typed_result_the_work_yielded() {
    let result = DispatchResult::new(
        "Applied the change",
        vec!["src/lib.rs".to_string()],
        vec!["the tests were already green".to_string()],
        vec!["Which branch should land?".to_string()],
        Some("reports/MONK-44.md".to_string()),
    )
    .unwrap();
    let plain = Entry::new(id("e1"), Timestamp::from_millis(3), Role::Captain, "done").unwrap();
    assert_eq!(
        plain.dispatch_result(),
        None,
        "an entry carries no result by default"
    );

    let terminal = plain
        .clone()
        .with_work(Some(id("w1")))
        .with_dispatch_result(Some(result.clone()));
    assert_eq!(terminal.dispatch_result(), Some(&result));
    assert_eq!(terminal.work(), Some(&id("w1")));
    assert_eq!(terminal.text(), "done");

    let cleared = terminal.with_dispatch_result(None);
    assert_eq!(cleared.dispatch_result(), None);
    assert_eq!(cleared.work(), Some(&id("w1")), "clearing the result keeps the work");
    assert_eq!(cleared.text(), "done");
}

#[test]
fn a_dispatch_runs_to_one_terminal_state_and_never_comes_back() {
    let mut dispatch = Dispatch::start(
        id("d1"),
        id("b1"),
        Some(id("t1")),
        Some(id("p1")),
        "review #1",
        Timestamp::from_millis(1),
    )
    .unwrap();
    assert_eq!(dispatch.state(), DispatchState::Queued);

    dispatch
        .begin(DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap())
        .unwrap();
    assert_eq!(dispatch.state(), DispatchState::Running);
    dispatch
        .bind("d1", Some("/tmp/d1.jsonl".to_string()))
        .unwrap();
    assert_eq!(dispatch.engine().unwrap().agent(), Some("d1"));

    dispatch
        .settle(
            DispatchResult::new(
                "counted the crates\nand their modules",
                vec!["Cargo.toml".to_string()],
                vec!["monkey-domain has no serde".to_string()],
                vec!["Which crate first?".to_string()],
                Some("reports/dispatch.md".to_string()),
            )
            .unwrap(),
            Some(0.02),
            Some("omp/task/d1".to_string()),
            Some("/tmp/agents/d1.md".to_string()),
        )
        .unwrap();
    assert_eq!(dispatch.state(), DispatchState::Settled);
    assert_eq!(dispatch.cost(), Some(0.02));
    assert_eq!(dispatch.branch(), Some("omp/task/d1"));
    let result = dispatch.result().unwrap();
    assert_eq!(result.summary_line(), "counted the crates");
    assert_eq!(result.changed(), ["Cargo.toml"]);
    assert_eq!(result.questions(), ["Which crate first?"]);
    assert_eq!(result.report(), Some("reports/dispatch.md"));

    let error = dispatch.cancel("too late").unwrap_err();
    assert!(error.to_string().contains("already settled"), "{error}");
    assert!(dispatch.fail("no", None).is_err(), "a terminal dispatch stays put");

    assert!(
        Dispatch::start(id("d2"), id("b1"), None, None, "  ", Timestamp::from_millis(1)).is_err()
    );
    assert!(!dispatch.applied());
    assert_eq!(dispatch.pull(), None);
    assert_eq!(dispatch.issue(), None);
}

#[test]
fn a_settled_dispatch_can_be_applied_once_and_can_record_one_draft() {
    let mut dispatch = Dispatch::start(
        id("d1"),
        id("b1"),
        None,
        Some(id("p1")),
        "list the crates",
        Timestamp::from_millis(1),
    )
    .unwrap();
    let engine = DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap();
    dispatch.begin(engine).unwrap();
    let error = dispatch.mark_applied().unwrap_err();
    assert!(error.to_string().contains("is running"), "{error}");
    dispatch
        .settle(
            DispatchResult::new("did it", vec![], vec![], vec![], None).unwrap(),
            None,
            Some("omp/task/d1".to_string()),
            None,
        )
        .unwrap();
    dispatch.tie(id("i1")).unwrap();
    dispatch.tie(id("i1")).unwrap();
    let error = dispatch.tie(id("i2")).unwrap_err();
    assert!(error.to_string().contains("already tied"), "{error}");
    dispatch.mark_applied().unwrap();
    let error = dispatch.mark_applied().unwrap_err();
    assert!(error.to_string().contains("already applied"), "{error}");
    dispatch
        .record_pull("https://github.com/example/repo/pull/7", 7)
        .unwrap();
    dispatch
        .record_pull("https://github.com/example/repo/pull/7", 7)
        .unwrap();
    let error = dispatch
        .record_pull("https://github.com/example/repo/pull/8", 8)
        .unwrap_err();
    assert!(error.to_string().contains("already has pull request"), "{error}");
    assert!(dispatch.applied());
    assert_eq!(dispatch.pull().unwrap().number(), 7);
    assert_eq!(dispatch.issue(), Some(&id("i1")));
}

#[test]
fn a_failed_dispatch_cannot_carry_a_landing() {
    let mut dispatch = Dispatch::start(
        id("d1"),
        id("b1"),
        None,
        Some(id("p1")),
        "list the crates",
        Timestamp::from_millis(1),
    )
    .unwrap();
    dispatch.fail("the engine stopped", None).unwrap();
    let error = dispatch.mark_applied().unwrap_err();
    assert!(error.to_string().contains("is failed"), "{error}");
    let error = dispatch
        .record_pull("https://github.com/example/repo/pull/7", 7)
        .unwrap_err();
    assert!(error.to_string().contains("is failed"), "{error}");
    let error = dispatch
        .with_landing(true, None)
        .unwrap_err();
    assert!(error.to_string().contains("cannot carry a landing"), "{error}");
}

#[test]
fn a_dispatch_moves_only_along_the_states_it_has() {
    let filed = |name: &str| {
        Dispatch::start(
            id(name),
            id("b1"),
            None,
            Some(id("p1")),
            "list the crates",
            Timestamp::from_millis(1),
        )
        .unwrap()
    };
    let engine = || DispatchEngine::new("5f0c8f1e-4a6e-4b7a-9f4b-8f1c0a3c1d22").unwrap();

    let mut dispatch = filed("d1");
    let error = dispatch
        .settle(
            DispatchResult::new("did it", vec![], vec![], vec![], None).unwrap(),
            None,
            None,
            None,
        )
        .unwrap_err();
    assert!(error.to_string().contains("cannot go from queued"), "{error}");

    let mut dispatch = filed("d2");
    dispatch.cancel("the person stopped it").unwrap();
    assert_eq!(dispatch.state(), DispatchState::Cancelled);
    assert_eq!(dispatch.reason(), Some("the person stopped it"));
    assert!(dispatch.begin(engine()).is_err(), "a cancel is final");

    let mut dispatch = filed("d3");
    dispatch.begin(engine()).unwrap();
    dispatch.fail("the engine exited", Some(0.001)).unwrap();
    assert_eq!(dispatch.state(), DispatchState::Failed);
    assert_eq!(dispatch.reason(), Some("the engine exited"));
    assert_eq!(dispatch.cost(), Some(0.001));
    assert!(dispatch.fail("again", None).is_err());

    let mut dispatch = filed("d4");
    assert!(dispatch.fail("  ", None).is_err(), "a failure says why");
    assert!(dispatch.bind("d4", None).is_err(), "nothing spawned yet");
}

#[test]
fn dispatch_evidence_is_typed_and_stays_relative() {
    use monkey_domain::{DispatchEvidence, EvidenceContent, EvidenceKind};

    assert_eq!(EvidenceKind::parse("image_before"), Some(EvidenceKind::ImageBefore));
    assert_eq!(EvidenceKind::parse("proof_after"), Some(EvidenceKind::ProofAfter));
    assert_eq!(EvidenceKind::parse("note"), Some(EvidenceKind::Note));
    assert_eq!(EvidenceKind::parse("selfie"), None);
    assert_eq!(EvidenceKind::ImageAfter.as_str(), "image_after");

    let image = DispatchEvidence::file(
        EvidenceKind::ImageBefore,
        "Before the change",
        "dispatches/d1/evidence/monkey-evidence/before.png",
    )
    .unwrap();
    assert_eq!(image.kind(), EvidenceKind::ImageBefore);
    assert_eq!(image.label(), "Before the change");
    assert_eq!(
        image.content(),
        &EvidenceContent::File(
            "dispatches/d1/evidence/monkey-evidence/before.png".to_string()
        )
    );

    let diagram = DispatchEvidence::text(
        EvidenceKind::DiagramAfter,
        "After",
        "flowchart LR\n  a --> b",
    )
    .unwrap();
    assert!(matches!(diagram.content(), EvidenceContent::Text(_)));

    // Traversal and absolute paths are refused outright.
    for bad in ["../secret.png", "monkey-evidence/../../secret.png", "/etc/passwd", "", "a\\b"] {
        assert!(
            DispatchEvidence::file(EvidenceKind::ImageBefore, "bad", bad).is_err(),
            "refused {bad:?}"
        );
    }
    // A kind takes the content shape it promises.
    assert!(DispatchEvidence::file(EvidenceKind::DiagramBefore, "x", "a.png").is_err());
    assert!(DispatchEvidence::text(EvidenceKind::ImageBefore, "x", "diagram").is_err());
    assert!(DispatchEvidence::text(EvidenceKind::ProofAfter, "  ", "text").is_err());
    assert!(DispatchEvidence::text(EvidenceKind::ProofAfter, "label", "   ").is_err());

    let result = DispatchResult::new("did it", vec![], vec![], vec![], None)
        .unwrap()
        .with_evidence(vec![image.clone(), diagram.clone()]);
    assert_eq!(result.evidence(), [image, diagram]);
    assert!(DispatchResult::new("plain", vec![], vec![], vec![], None).unwrap().evidence().is_empty());
}

#[test]
fn a_result_is_a_record_not_prose() {
    assert!(DispatchResult::new("  ", vec![], vec![], vec![], None).is_err());

    let result = DispatchResult::new(
        "  did the thing  ",
        vec![" src/a.rs ".into(), "   ".into()],
        vec!["nothing broke".into()],
        vec![],
        Some("   ".into()),
    )
    .unwrap();
    assert_eq!(result.summary(), "did the thing");
    assert_eq!(result.changed(), ["src/a.rs"]);
    assert_eq!(result.report(), None, "a blank report path is no report");

    let long = result_with_summary(&"x".repeat(400));
    assert_eq!(long.summary_line().chars().count(), 161);

    assert!(DispatchEngine::new("").is_err());
    let restored = DispatchEngine::restore("session-1", Some("  ".into()), None).unwrap();
    assert_eq!(restored.agent(), None);
}

fn result_with_summary(summary: &str) -> DispatchResult {
    DispatchResult::new(summary, vec![], vec![], vec![], None).unwrap()
}

#[test]
fn a_proposal_needs_a_pattern_a_charter_and_two_rows_of_evidence() {
    let row = |at: u64| {
        Evidence::new(
            EvidenceSource::Thread {
                thread: id("t1"),
                entry: id(&format!("e{at}")),
            },
            Timestamp::from_millis(at),
            "ran the release checklist",
        )
        .unwrap()
    };

    let error = Proposal::start(id("pr1"), "release", vec![row(1)], "Ship it.", id("a1")).unwrap_err();
    assert!(error.to_string().contains("evidence"), "{error}");

    let mut proposal =
        Proposal::start(id("pr1"), "release", vec![row(1), row(2)], "Ship it.", id("a1")).unwrap();
    assert_eq!(proposal.pattern(), "release");
    assert_eq!(proposal.state(), ProposalState::Open);
    assert_eq!(proposal.ask(), &id("a1"));

    proposal.resolve(ProposalState::Dismissed).unwrap();
    assert!(proposal.resolve(ProposalState::Accepted).is_err(), "one decision");
    assert!(Evidence::new(EvidenceSource::Dispatch(id("d1")), Timestamp::from_millis(1), " ").is_err());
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
fn a_generated_avatar_names_its_prompt_and_its_model() {
    let avatar = Avatar::generated(
        id("av1"),
        AVATAR_FILE,
        "One square app icon.",
        "an-image-model",
        Timestamp::from_millis(1_000),
    )
    .unwrap();
    assert_eq!(avatar.source(), AvatarSource::Generated);
    assert_eq!(avatar.file(), "avatar.png");
    assert_eq!(avatar.prompt(), Some("One square app icon."));
    assert_eq!(avatar.model(), Some("an-image-model"));
    assert_eq!(avatar.at(), Timestamp::from_millis(1_000));
}

#[test]
fn a_generated_avatar_without_a_prompt_or_a_model_is_refused() {
    let error = Avatar::generated(
        id("av1"),
        AVATAR_FILE,
        "   ",
        "a-model",
        Timestamp::from_millis(1_000),
    )
    .unwrap_err();
    assert!(error.to_string().contains("prompt"), "{error}");
    let error = Avatar::generated(
        id("av1"),
        AVATAR_FILE,
        "a prompt",
        "",
        Timestamp::from_millis(1_000),
    )
    .unwrap_err();
    assert!(error.to_string().contains("model"), "{error}");
}

#[test]
fn a_custom_avatar_claims_nothing_about_a_prompt() {
    let avatar = Avatar::custom(id("av1"), "mine.png", Timestamp::from_millis(1_000)).unwrap();
    assert_eq!(avatar.source(), AvatarSource::Custom);
    assert_eq!(avatar.prompt(), None);
    assert_eq!(avatar.model(), None);
    let error = Avatar::restore(
        id("av1"),
        AvatarSource::Custom,
        "mine.png",
        Some("a prompt".into()),
        None,
        Timestamp::from_millis(1_000),
    )
    .unwrap_err();
    assert!(error.to_string().contains("custom"), "{error}");
}

#[test]
fn an_avatar_file_is_a_bare_name_inside_the_bots_folder() {
    for file in ["", "  ", "../avatar.png", "threads/avatar.png", "a\\b.png"] {
        assert!(
            Avatar::custom(id("av1"), file, Timestamp::from_millis(1)).is_err(),
            "{file:?} should be refused"
        );
    }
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
