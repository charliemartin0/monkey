use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::state::{
    AskResolution, AskView, Backend, BotDigestGenerateError, BotDigestGenerateOutcome,
    BotDigestReadError, BotDigestSlot, BotDigestView, BotInboxCompletion, BotInboxRow,
    BotInboxView, CaptainView, ConversationDispatch, ConversationPull, ConversationResult,
    DigestCoverage, DigestDropped, DigestGeneration, DigestLine, DigestLineKind,
    DigestModelCoverage, DigestRecord, DigestStaleness, DigestSuggestion, DigestSuggestionKind,
    DigestSuggestionTarget, GroundedBriefing, Link, LiveReply, LiveView, Page, Snapshot, State,
    ThreadView, ToolOutput, TurnState,
};
use monkey::{demo, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

struct Fake {
    snapshot: Snapshot,
    digest_bot: String,
    answers: Mutex<Vec<(String, Option<String>, bool)>>,
    acknowledgements: Mutex<Vec<(String, String, u64)>>,
    digest_views: Mutex<Vec<Result<BotDigestView, BotDigestReadError>>>,
    generate_results: Mutex<Vec<Result<BotDigestGenerateOutcome, BotDigestGenerateError>>>,
    digest_gets: AtomicUsize,
    digest_posts: AtomicUsize,
    inbox_gets: AtomicUsize,
    inboxes: Mutex<BTreeMap<String, BotInboxView>>,
    inbox_error: Mutex<Option<String>>,
}

impl Fake {
    fn new(snapshot: Snapshot, views: Vec<Result<BotDigestView, BotDigestReadError>>) -> Arc<Self> {
        Self::for_bot(snapshot, "monkey", views)
    }

    fn for_bot(
        snapshot: Snapshot,
        bot: &str,
        views: Vec<Result<BotDigestView, BotDigestReadError>>,
    ) -> Arc<Self> {
        Arc::new(Fake {
            snapshot,
            digest_bot: bot.into(),
            answers: Mutex::new(Vec::new()),
            acknowledgements: Mutex::new(Vec::new()),
            digest_views: Mutex::new(views),
            generate_results: Mutex::new(Vec::new()),
            digest_gets: AtomicUsize::new(0),
            digest_posts: AtomicUsize::new(0),
            inbox_gets: AtomicUsize::new(0),
            inboxes: Mutex::new(BTreeMap::new()),
            inbox_error: Mutex::new(None),
        })
    }

    fn with_inbox(self: &Arc<Self>, inbox: BotInboxView) -> Arc<Self> {
        self.inboxes.lock().unwrap().insert(inbox.bot.clone(), inbox);
        Arc::clone(self)
    }

    fn with_generate(
        self: &Arc<Self>,
        result: Result<BotDigestGenerateOutcome, BotDigestGenerateError>,
    ) -> Arc<Self> {
        self.generate_results.lock().unwrap().push(result);
        Arc::clone(self)
    }

    fn with_inbox_error(self: &Arc<Self>, error: &str) -> Arc<Self> {
        *self.inbox_error.lock().unwrap() = Some(error.to_string());
        Arc::clone(self)
    }
}

impl Backend for Fake {
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.clone())
    }

    fn poll_live(&self, _: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }

    fn send(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn set_issue_status(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        self.answers
            .lock()
            .unwrap()
            .push((ask.to_string(), answer.map(str::to_string), decline));
        Ok(())
    }

    fn tool_output(&self, _: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }

    fn briefing(&self) -> Result<GroundedBriefing, String> {
        Ok(GroundedBriefing {
            generated_at: "2026-12-21T10:00:00Z".into(),
            active: Vec::new(),
            completed: Vec::new(),
        })
    }

    fn bot_inbox(&self, bot: &str) -> Result<BotInboxView, String> {
        self.inbox_gets.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.inbox_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self
            .inboxes
            .lock()
            .unwrap()
            .get(bot)
            .cloned()
            .unwrap_or(BotInboxView {
                bot: bot.into(),
                kind: "specialist".into(),
                asks: Vec::new(),
                completions: Vec::new(),
            }))
    }

    fn acknowledge_completion(&self, bot: &str, dispatch: &str, revision: u64) -> Result<(), String> {
        self.acknowledgements
            .lock()
            .unwrap()
            .push((bot.to_string(), dispatch.to_string(), revision));
        Ok(())
    }

    fn bot_digest(&self, bot: &str) -> Result<BotDigestView, BotDigestReadError> {
        if bot != self.digest_bot {
            return Err(BotDigestReadError::Unsupported);
        }
        let index = self.digest_gets.fetch_add(1, Ordering::SeqCst);
        let views = self.digest_views.lock().unwrap();
        views
            .get(index)
            .or_else(|| views.last())
            .cloned()
            .unwrap_or(Err(BotDigestReadError::Unsupported))
    }

    fn generate_bot_digest(
        &self,
        bot: &str,
    ) -> Result<BotDigestGenerateOutcome, BotDigestGenerateError> {
        if bot != self.digest_bot {
            return Err(BotDigestGenerateError::Unsupported);
        }
        let index = self.digest_posts.fetch_add(1, Ordering::SeqCst);
        let results = self.generate_results.lock().unwrap();
        results
            .get(index)
            .or_else(|| results.last())
            .cloned()
            .unwrap_or(Err(BotDigestGenerateError::Unsupported))
    }
}

fn root_ask(id: &str, question: &str, options: &[&str]) -> AskView {
    AskView {
        id: id.into(),
        captain: "monkey".into(),
        thread: "monkey-thread".into(),
        question: question.into(),
        detail: None,
        options: options.iter().map(|option| (*option).into()).collect(),
        approval: false,
        opened_at: "12:00".into(),
        resolution: AskResolution::Open,
        proposal: None,
    }
}

fn home_snapshot() -> Snapshot {
    let mut snapshot = demo::snapshot();
    snapshot.asks.push(root_ask(
        "mission-check",
        "The linked check failed. Investigate it?",
        &["Investigate", "Leave it"],
    ));
    snapshot.asks.push(root_ask(
        "decline-ask",
        "Should this follow-up be filed?",
        &["Accept", "Decline"],
    ));
    snapshot.home.needs_asks = vec!["mission-check".into(), "decline-ask".into()];
    snapshot.home.changed_dispatches.push(ConversationDispatch {
        id: "done-work".into(),
        bot: "quality-lead".into(),
        state: "settled".into(),
        assignment: "Review the queue worker".into(),
        result: Some(ConversationResult {
            summary: "Retry policy reviewed.".into(),
            ..ConversationResult::default()
        }),
        pull: Some(ConversationPull {
            url: "https://github.com/example/monkey/pull/9".into(),
            number: 9,
        }),
        ..ConversationDispatch::default()
    });
    if !snapshot
        .captains
        .iter()
        .any(|captain| captain.threads.iter().any(|thread| thread.id == "monkey-thread"))
    {
        snapshot.captains.push(CaptainView {
            id: "monkey".into(),
            name: "Monkey".into(),
            threads: vec![ThreadView {
                id: "monkey-thread".into(),
                title: "Root conversation".into(),
                entries: Vec::new(),
                live: LiveView::default(),
            }],
            turn: TurnState::Idle,
        });
    }
    snapshot
}

fn root_inbox() -> BotInboxView {
    BotInboxView {
        bot: "monkey".into(),
        kind: "root".into(),
        asks: Vec::new(),
        completions: vec![BotInboxCompletion {
            revision: 7,
            dispatch: ConversationDispatch {
                id: "done-work".into(),
                bot: "quality-lead".into(),
                state: "settled".into(),
                assignment: "Review the queue worker".into(),
                result: Some(ConversationResult {
                    summary: "Retry policy reviewed.".into(),
                    ..ConversationResult::default()
                }),
                ..ConversationDispatch::default()
            },
            evidence: Vec::new(),
        }],
    }
}

fn full_root_inbox() -> BotInboxView {
    let mut inbox = root_inbox();
    inbox.asks = vec![
        BotInboxRow {
            bot: "monkey".into(),
            thread: "monkey-thread".into(),
            project: None,
            audience: "person".into(),
            actionable: true,
            ask: root_ask(
                "mission-check",
                "The linked check failed. Investigate it?",
                &["Investigate", "Leave it"],
            ),
        },
        BotInboxRow {
            bot: "monkey".into(),
            thread: "monkey-thread".into(),
            project: None,
            audience: "person".into(),
            actionable: true,
            ask: root_ask(
                "decline-ask",
                "Should this follow-up be filed?",
                &["Accept", "Decline"],
            ),
        },
    ];
    inbox
}

fn child_inbox() -> BotInboxView {
    BotInboxView {
        bot: "quality-lead".into(),
        kind: "specialist".into(),
        asks: vec![BotInboxRow {
            bot: "quality-lead".into(),
            thread: "worst-thread".into(),
            project: Some("brk1".into()),
            audience: "parent".into(),
            actionable: false,
            ask: AskView {
                id: "child-ask".into(),
                captain: "quality-lead".into(),
                thread: "worst-thread".into(),
                question: "Which retry cap should the redrive hold?".into(),
                detail: Some("The parent bot will decide this question.".into()),
                options: vec!["Three".into(), "Five".into()],
                approval: false,
                opened_at: "14:24".into(),
                resolution: AskResolution::Open,
                proposal: None,
            },
        }],
        completions: vec![BotInboxCompletion {
            revision: 3,
            dispatch: ConversationDispatch {
                id: "child-work".into(),
                bot: "quality-lead".into(),
                state: "settled".into(),
                assignment: "Harden retry handling".into(),
                result: Some(ConversationResult {
                    summary: "Retry test passed.".into(),
                    ..ConversationResult::default()
                }),
                ..ConversationDispatch::default()
            },
            evidence: Vec::new(),
        }],
    }
}

fn record(
    bot: &str,
    scope: &str,
    lines: Vec<DigestLine>,
    suggestions: Vec<DigestSuggestion>,
) -> DigestRecord {
    DigestRecord {
        digest_version: 1,
        bot: bot.into(),
        kind: if scope == "root" { "root".into() } else { "specialist".into() },
        scope: scope.into(),
        generated_at: "2026-12-21T09:00:00Z".into(),
        input_at: "2026-12-21T08:59:57Z".into(),
        input_fingerprint: "sha256-test".into(),
        regenerated: None,
        lines,
        suggestions,
        coverage: DigestCoverage {
            state_status: Some("ok".into()),
            state_read_at: Some("2026-12-21T08:59:57Z".into()),
            model: Some(DigestModelCoverage {
                model: "test-model".into(),
                generated_ms: 4210,
            }),
            github_pulls: Some(monkey::state::DigestPullCoverage {
                read: "cache_only".into(),
                cached_rows: 2,
                unknown_refs: 1,
            }),
            dropped: DigestDropped::default(),
            limitations: vec!["Recorded pull status is cache-only.".into()],
        },
    }
}

fn digest_view(
    digest: Option<DigestRecord>,
    stale: Option<DigestStaleness>,
    available: bool,
    note: Option<&str>,
) -> BotDigestView {
    BotDigestView {
        digest,
        stale,
        generated: DigestGeneration {
            available,
            note: note.map(str::to_string),
        },
    }
}

fn line(kind: DigestLineKind, text: &str, refs: &[&str]) -> DigestLine {
    DigestLine {
        kind,
        text: text.into(),
        refs: refs.iter().map(|item| (*item).into()).collect(),
    }
}

fn suggestion(
    kind: DigestSuggestionKind,
    target: DigestSuggestionTarget,
    title: &str,
) -> DigestSuggestion {
    DigestSuggestion {
        kind,
        target,
        title: title.into(),
        detail: None,
        refs: vec!["ask:mission-check".into()],
    }
}

fn has(runtime: &Runtime<State>, key: &str) -> bool {
    runtime
        .elements()
        .iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn text_of(runtime: &Runtime<State>, key: &str) -> String {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .and_then(|element| element.text)
        .unwrap_or_default()
}

fn shown(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn label_of(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key).label.unwrap_or_default()
}

fn press(runtime: &mut Runtime<State>, key: Key) {
    runtime.key(KeyEvent { key, mods: Mods::default() });
    runtime.frame(0.0);
}

fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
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
    panic!("digest response did not arrive");
}

fn home_runtime(fake: Arc<Fake>, inbox: Option<BotInboxView>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    state.snapshot = home_snapshot();
    state.bot_inbox = inbox.map(|inbox| (inbox.bot.clone(), Some(Ok(inbox))));
    let mut runtime = Runtime::new(state, view, (1440.0, 1800.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

#[test]
fn acknowledging_a_child_result_moves_the_old_home_snapshot_to_history() {
    let fake = Fake::new(home_snapshot(), vec![]).with_inbox(full_root_inbox());
    let dispatch = full_root_inbox().completions[0].dispatch.clone();
    let mut state = State::new(Link::new(fake.clone()));
    state.snapshot = home_snapshot();
    state.fixture = true;
    state.bot_inbox = Some(("monkey".into(), Some(Ok(full_root_inbox()))));
    state.briefing = Some(Ok(GroundedBriefing {
        generated_at: "snapshot".into(),
        active: Vec::new(),
        completed: vec![monkey::state::BriefingCompletion {
            dispatch: dispatch.clone(), issue_title: None, evidence: Vec::new(),
        }],
    }));
    let mut runtime = Runtime::new(state, view, (1440.0, 1800.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| state.fixture = false);
    runtime.click("home-result-completion-done-work-toggle");
    runtime.frame(0.0);
    runtime.click("home-result-ack-done-work");
    pump(&mut runtime, |state| fake.acknowledgements.lock().unwrap().len() == 1
        && state.pending_completions.is_empty());
    runtime.update(|state, _| state.briefing = Some(Ok(GroundedBriefing {
        generated_at: "snapshot".into(), active: Vec::new(),
        completed: vec![monkey::state::BriefingCompletion {
            dispatch, issue_title: None, evidence: Vec::new(),
        }],
    })));
    runtime.frame(0.0);
    assert!(!has(&runtime, "home-result-completion-done-work"));
    assert!(has(&runtime, "result-history-toggle"));
    runtime.click("result-history-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-history-completion-done-work"));
}

#[test]
fn home_digest_loads_read_only_and_keeps_raw_cards_below() {
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record(
                "monkey",
                "root",
                vec![
                    line(
                        DigestLineKind::Attention,
                        "The release check asks whether to investigate.",
                        &["ask:mission-check"],
                    ),
                    line(
                        DigestLineKind::Fact,
                        "A dispatch settled with a recorded result.",
                        &["dispatch:done-work"],
                    ),
                    line(
                        DigestLineKind::Attention,
                        "Another recorded result needs a look.",
                        &["dispatch:done-work"],
                    ),
                ],
                vec![suggestion(
                    DigestSuggestionKind::AnswerAsk,
                    DigestSuggestionTarget::Ask("mission-check".into()),
                    "Decide the failed release check",
                )],
            )),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    );
    let fake = fake.with_inbox(full_root_inbox());
    let mut runtime = home_runtime(fake.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
            && matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
    });
    assert_eq!(fake.digest_gets.load(Ordering::SeqCst), 1);
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
    let summary = shown(&runtime);
    assert!(summary.contains("A dispatch settled with a recorded result."), "{summary}");
    assert!(summary.contains("Summary up to date"), "{summary}");
    assert!(!summary.contains("2026-12-21T09:00:00Z"), "{summary}");
    assert!(!summary.contains("Model test-model"), "{summary}");
    assert!(!summary.contains("dispatch:done-work"), "{summary}");
    assert_eq!(label_of(&runtime, "home-digest-generate"), "Refresh summary");
    assert!(!has(&runtime, "home-digest-card"));
    assert!(has(&runtime, "home-inbox-list"));
    assert!(has(&runtime, "ask-mission-check"));
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-card"));
    assert!(!has(&runtime, "home-digest-line-0"));
    assert!(has(&runtime, "home-digest-line-1"));
    assert!(has(&runtime, "home-digest-line-2"));
    assert!(has(&runtime, "home-digest-suggestion-0"));
    assert!(!has(&runtime, "home-digest-stale"), "stale is surfaced once inline");
    assert!(!has(&runtime, "home-digest-stat-attention"));
    assert!(!has(&runtime, "home-digest-stat-facts"));
    assert!(!has(&runtime, "home-digest-stat-steps"));
    assert!(!has(&runtime, "home-digest-stat-input"));
    assert!(!has(&runtime, "home-digest-details"));
    assert_eq!(label_of(&runtime, "home-digest-details-toggle"), "Sources & details");
    let words = shown(&runtime);
    for expected in [
        "Summary up to date",
        "Next steps",
        "Decide the failed release check",
        "Recorded pull status is cache-only.",
    ] {
        assert!(words.contains(expected), "missing {expected}: {words}");
    }
    for hidden in [
        "Input unchanged",
        "Generated 09:00",
        "Snapshot 08:59",
        "2026-12-21T09:00:00Z",
        "2026-12-21T08:59:57Z",
        "sha256-test",
        "Model test-model",
        "4210 ms",
        "Pull status:",
        "Sources: dispatch:done-work",
        "dispatch:done-work",
        "ask:mission-check",
    ] {
        assert!(!words.contains(hidden), "diagnostics should stay in details: {hidden}: {words}");
    }
    assert_eq!(words.matches("Recorded pull status is cache-only.").count(), 1);
    runtime.click("home-digest-details-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-details"));
    let details = shown(&runtime);
    for expected in [
        "Generated: 2026-12-21T09:00:00Z",
        "Snapshot: 2026-12-21T08:59:57Z",
        "Input fingerprint: sha256-test",
        "State status: ok · read at 2026-12-21T08:59:57Z",
        "Model test-model · 4210 ms",
        "Pull status: cache_only · 2 cached · 1 unknown",
        "Line 1 sources: ask:mission-check",
        "Line 2 sources: dispatch:done-work",
        "Line 3 sources: dispatch:done-work",
        "Decide the failed release check sources: ask:mission-check",
        "Recorded pull status is cache-only.",
    ] {
        assert!(details.contains(expected), "missing {expected}: {details}");
    }
    assert_eq!(details.matches("Recorded pull status is cache-only.").count(), 1);
    runtime.click("home-digest-details-toggle");
    runtime.frame(0.0);
    assert!(!has(&runtime, "home-digest-details"));
    assert!(!shown(&runtime).contains("dispatch:done-work"));
    assert!(!words.contains("Answer ask"), "suggestion rows stay concise: {words}");
    assert_eq!(runtime.elements().iter().filter(|element|
        !element.exiting && element.key.as_deref() == Some("ask-mission-check-opt-0")
    ).count(), 1);
    assert!(fake.answers.lock().unwrap().is_empty());
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(!has(&runtime, "home-digest-card"));
    assert!(has(&runtime, "ask-mission-check-opt-0"));
}

#[test]
fn digest_sources_details_is_keyboard_reachable_and_collapses_again() {
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record(
                "monkey",
                "root",
                vec![line(DigestLineKind::Fact, "A recorded result.", &["dispatch:done-work"])],
                Vec::new(),
            )),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    );
    let mut runtime = home_runtime(fake, None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    let toggle = element(&runtime, "home-digest-details-toggle");
    assert_eq!(toggle.role, "button");
    assert!(toggle.focusable);
    assert_eq!(toggle.label.as_deref(), Some("Sources & details"));
    assert_eq!(toggle.expanded, Some(false));
    assert!(!has(&runtime, "home-digest-details"));
    runtime.update(|_, tx| tx.focus("home-digest-details-toggle".to_string(), true));
    runtime.frame(0.0);
    press(&mut runtime, Key::Enter);
    assert!(has(&runtime, "home-digest-details"));
    assert_eq!(label_of(&runtime, "home-digest-details-toggle"), "Hide sources & details");
    assert_eq!(element(&runtime, "home-digest-details-toggle").expanded, Some(true));
    let shown_open = shown(&runtime);
    assert!(shown_open.contains("Model test-model · 4210 ms"), "{shown_open}");
    assert!(shown_open.contains("Generated: 2026-12-21T09:00:00Z"), "{shown_open}");
    assert!(shown_open.contains("Line 1 sources: dispatch:done-work"), "{shown_open}");
    press(&mut runtime, Key::Text(" ".into()));
    assert!(!has(&runtime, "home-digest-details"));
    assert_eq!(label_of(&runtime, "home-digest-details-toggle"), "Sources & details");
    assert_eq!(element(&runtime, "home-digest-details-toggle").expanded, Some(false));
    assert!(!shown(&runtime).contains("4210 ms"));
}

#[test]
fn partial_digest_is_surfaced_once_and_limitations_stay_readable() {
    let mut rec = record(
        "monkey",
        "root",
        vec![line(
            DigestLineKind::Fact,
            "A recorded result.",
            &["dispatch:done-work"],
        )],
        Vec::new(),
    );
    rec.coverage.dropped = DigestDropped {
        lines: 1,
        suggestions: 2,
        unresolved_refs: 3,
        kinds: vec!["fact".into()],
    };
    rec.coverage.limitations = vec!["Recorded pull status is cache-only.".into()];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(rec),
            Some(DigestStaleness::Changed),
            true,
            None,
        ))],
    );
    let mut runtime = home_runtime(fake, None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    let summary = shown(&runtime);
    assert!(has(&runtime, "home-digest-partial"));
    assert_eq!(summary.matches("Partial digest").count(), 1, "{summary}");
    assert!(!summary.contains("Recorded pull status is cache-only."), "{summary}");
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    let words = shown(&runtime);
    assert_eq!(words.matches("Partial digest").count(), 1, "{words}");
    assert_eq!(words.matches("Recorded pull status is cache-only.").count(), 1, "{words}");
    assert_eq!(element(&runtime, "home-digest-partial").text_color, Some(monkey::theme::warning()));
    assert_eq!(
        element(&runtime, "home-digest-limitation-0").text_color,
        Some(monkey::theme::text())
    );
}

#[test]
fn missing_summary_generates_from_the_inline_band_without_an_empty_card() {
    let mut generated = record(
        "monkey",
        "root",
        vec![line(
            DigestLineKind::Fact,
            "New summary fact.",
            &["dispatch:done-work"],
        )],
        Vec::new(),
    );
    generated.generated_at = "2026-12-21T09:10:00Z".into();
    let fake = Fake::new(
        home_snapshot(),
        vec![
            Ok(digest_view(None, None, true, None)),
            Ok(digest_view(
                Some(generated.clone()),
                Some(DigestStaleness::Unchanged),
                true,
                None,
            )),
        ],
    )
    .with_generate(Ok(BotDigestGenerateOutcome::Stored {
        digest: Box::new(generated),
        regenerated: true,
    }));
    let mut runtime = home_runtime(fake.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    assert_eq!(text_of(&runtime, "home-digest-freshness"), "No summary yet");
    assert_eq!(label_of(&runtime, "home-digest-generate"), "Generate summary");
    assert!(!has(&runtime, "home-digest-toggle"));
    assert!(!has(&runtime, "home-digest-card"));
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
    runtime.click("home-digest-generate");
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").is_some_and(|slot| {
            !slot.generating
                && slot.view().is_some_and(|view| {
                    view.digest.as_ref().is_some_and(|record| {
                        record.generated_at == "2026-12-21T09:10:00Z"
                    })
                })
        })
    });
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 1);
    assert_eq!(text_of(&runtime, "home-digest-freshness"), "Summary up to date");
    assert_eq!(label_of(&runtime, "home-digest-generate"), "Refresh summary");
    assert!(has(&runtime, "home-digest-toggle"));
    assert!(!has(&runtime, "home-digest-card"));
    let words = shown(&runtime);
    assert!(words.contains("Digest updated."), "{words}");
    assert!(words.contains("New summary fact."), "{words}");
    assert_eq!(words.matches("New summary fact.").count(), 1, "{words}");
}

#[test]
fn digest_generate_is_explicit_and_keeps_the_record_on_failure() {
    let base = record(
        "monkey",
        "root",
        vec![line(DigestLineKind::Fact, "Stored digest line.", &["ask:mission-check"])],
        Vec::new(),
    );
    let mut updated = base.clone();
    updated.generated_at = "2026-12-21T09:05:00Z".into();
    updated.lines[0].text = "Updated digest line.".into();
    let fake = Fake::new(
        home_snapshot(),
        vec![
            Ok(digest_view(
                Some(base.clone()),
                Some(DigestStaleness::Changed),
                true,
                None,
            )),
            Ok(digest_view(
                Some(updated.clone()),
                Some(DigestStaleness::Unchanged),
                true,
                None,
            )),
        ],
    )
    .with_generate(Ok(BotDigestGenerateOutcome::Stored {
        digest: Box::new(updated),
        regenerated: true,
    }));
    let mut runtime = home_runtime(fake.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    let summary = shown(&runtime);
    assert_eq!(text_of(&runtime, "home-digest-freshness"), "Summary out of date");
    assert_eq!(summary.matches("Summary out of date").count(), 1, "{summary}");
    assert_eq!(label_of(&runtime, "home-digest-generate"), "Refresh summary");
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
    assert!(has(&runtime, "home-digest-generate"));
    assert!(!has(&runtime, "home-digest-partial"));
    assert!(!has(&runtime, "home-digest-stale"));
    assert_eq!(shown(&runtime).matches("Summary out of date").count(), 1);
    runtime.click("home-digest-generate");
    pump(&mut runtime, |state| {
        state
            .digest_slot("monkey")
            .is_some_and(|slot| !slot.generating && slot.view().is_some_and(|view| view.digest.as_ref().is_some_and(|record| record.generated_at == "2026-12-21T09:05:00Z")))
    });
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 1);
    assert!(has(&runtime, "home-digest-notice"));
    let words = shown(&runtime);
    assert!(words.contains("Digest updated."), "{words}");
    assert!(words.contains("Updated digest line."), "{words}");
    assert!(words.contains("Summary up to date"), "{words}");
    assert!(!words.contains("Input unchanged"), "{words}");
    assert!(!words.contains("Summary out of date"), "{words}");
}

#[test]
fn digest_failure_preserves_the_stored_record_and_errors_are_honest() {
    let base = record(
        "monkey",
        "root",
        vec![line(DigestLineKind::Fact, "Stored digest line.", &["ask:mission-check"])],
        Vec::new(),
    );
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(base),
            Some(DigestStaleness::Changed),
            true,
            None,
        ))],
    )
    .with_generate(Err(BotDigestGenerateError::Refused {
        status: 502,
        message: "model call failed".into(),
    }));
    let mut runtime = home_runtime(fake.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    runtime.click("home-digest-generate");
    pump(&mut runtime, |state| {
        state
            .digest_slot("monkey")
            .is_some_and(|slot| !slot.generating && slot.generate_error.is_some())
    });
    assert!(has(&runtime, "home-digest-generate-error"));
    assert!(has(&runtime, "home-digest-card"));
    assert!(has(&runtime, "home-digest-line-0"));
    let words = shown(&runtime);
    assert!(words.contains("model call failed"), "{words}");
    assert!(words.contains("Stored digest line."), "{words}");
    assert_eq!(words.matches("model call failed").count(), 1, "{words}");

    let unavailable = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(None, None, false, Some("no model endpoint configured")))],
    );
    let mut runtime = home_runtime(unavailable.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    assert!(!has(&runtime, "home-digest-toggle"));
    assert!(!has(&runtime, "home-digest-card"));
    assert!(!has(&runtime, "home-digest-generate"));
    assert!(has(&runtime, "home-inbox-list"));
    let words = shown(&runtime);
    assert_eq!(text_of(&runtime, "home-digest-freshness"), "Summary unavailable — no model endpoint configured");
    assert_eq!(words.matches("Summary unavailable").count(), 1, "{words}");
    assert_eq!(words.matches("no model endpoint configured").count(), 1, "{words}");
    assert!(!words.contains("No digest yet"), "{words}");
    assert!(!words.contains("Full briefing"), "{words}");

    let broken = Fake::new(
        home_snapshot(),
        vec![Err(BotDigestReadError::Failed("invalid digest".into()))],
    );
    let mut runtime = home_runtime(broken, None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    assert!(has(&runtime, "home-digest-error"));
    assert!(!has(&runtime, "home-digest-toggle"));
    assert!(!has(&runtime, "home-digest-card"));
    assert!(has(&runtime, "home-inbox-list"));
    assert!(shown(&runtime).contains("invalid digest"));
}

#[test]
fn unsupported_digest_route_hides_the_band_and_keeps_raw_home() {
    let fake = Fake::new(home_snapshot(), vec![Err(BotDigestReadError::Unsupported)]);
    let mut runtime = home_runtime(fake, None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").is_some_and(|slot| slot.read_error().is_some())
    });
    assert!(!has(&runtime, "home-digest-section"));
    assert!(has(&runtime, "home-inbox-list"));
    assert!(has(&runtime, "home-unverified-mission-check"));
    assert!(!has(&runtime, "ask-mission-check-opt-0"));
}

#[test]
fn digest_suggestions_use_existing_ask_ack_and_evidence_flows() {
    let suggestions = vec![
        suggestion(
            DigestSuggestionKind::AnswerAsk,
            DigestSuggestionTarget::Ask("mission-check".into()),
            "Decide the failed release check",
        ),
        suggestion(
            DigestSuggestionKind::DeclineAsk,
            DigestSuggestionTarget::Ask("decline-ask".into()),
            "Decline the follow-up",
        ),
        suggestion(
            DigestSuggestionKind::AckCompletion,
            DigestSuggestionTarget::Dispatch("done-work".into()),
            "Acknowledge the settled review",
        ),
        suggestion(
            DigestSuggestionKind::ReadResult,
            DigestSuggestionTarget::Dispatch("done-work".into()),
            "Read the review result",
        ),
    ];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record("monkey", "root", Vec::new(), suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    );
    let fake = fake.with_inbox(full_root_inbox());
    let mut runtime = home_runtime(fake.clone(), Some(full_root_inbox()));
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0"));
    assert!(has(&runtime, "home-digest-suggestion-1"));
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "home-digest-suggestion-1-decline"));
    assert!(has(&runtime, "home-digest-suggestion-2"));
    assert!(has(&runtime, "home-digest-suggestion-3"));
    assert!(!has(&runtime, "home-digest-suggestion-0-freeform"));

    runtime.click("home-digest-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "mission-check".into())));
    assert!(has(&runtime, "ask-mission-check-opt-0"));
    runtime.click("ask-mission-check-opt-0");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("mission-check"));
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        &[("mission-check".into(), Some("Investigate".into()), false)]
    );

    runtime.click("home-digest-suggestion-1");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "decline-ask".into())));
    assert!(has(&runtime, "ask-decline-ask-opt-1"));
    runtime.click("ask-decline-ask-opt-1");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("decline-ask"));
    assert_eq!(
        fake.answers.lock().unwrap().as_slice()[1],
        ("decline-ask".into(), None, true)
    );

    runtime.click("home-digest-suggestion-3");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-result-evidence-done-work"));
    runtime.click("home-result-evidence-done-work");
    runtime.frame(0.0);
    assert!(runtime.state.dispatch_diff.is_some());
    runtime.click("home-result-ack-done-work");
    pump(&mut runtime, |state| {
        fake.acknowledgements.lock().unwrap().len() == 1
            && !state
                .bot_inbox
                .as_ref()
                .and_then(|(_, result)| result.as_ref())
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|inbox| !inbox.completions.is_empty())
    });
    assert_eq!(
        fake.acknowledgements.lock().unwrap().as_slice(),
        &[("monkey".into(), "done-work".into(), 7)]
    );

}

#[test]
fn digest_suggestions_drop_redundant_dots_and_keep_peer_choices_neutral() {
    let suggestions = vec![
        suggestion(
            DigestSuggestionKind::AnswerAsk,
            DigestSuggestionTarget::Ask("mission-check".into()),
            "Decide the failed release check",
        ),
        suggestion(
            DigestSuggestionKind::DeclineAsk,
            DigestSuggestionTarget::Ask("decline-ask".into()),
            "Decline the follow-up",
        ),
    ];
    let lines = vec![
        line(
            DigestLineKind::Attention,
            "A release check failed and asks for a decision.",
            &["ask:mission-check"],
        ),
        line(
            DigestLineKind::Fact,
            "A dispatch settled with a recorded result.",
            &["dispatch:done-work"],
        ),
    ];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record("monkey", "root", lines, suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    );
    let fake = fake.with_inbox(full_root_inbox());
    let mut runtime = home_runtime(fake.clone(), Some(full_root_inbox()));
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
            && matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0"));
    for key in [
        "home-digest-suggestion-0-dot",
        "home-digest-suggestion-0-gutter",
        "home-digest-suggestion-1-dot",
        "home-digest-line-dot-shape-0",
        "home-digest-line-dot-shape-1",
        "home-digest-line-gutter-0",
        "home-digest-line-gutter-1",
    ] {
        assert!(!has(&runtime, key), "{key} is not drawn when group/action text already says it");
    }
    let first_suggestion = element(&runtime, "home-digest-suggestion-0");
    assert_eq!(first_suggestion.role, "button");
    assert_eq!(first_suggestion.label.as_deref(), Some("View decision: Decide the failed release check"));
    assert_eq!(first_suggestion.fill.a, 0.0, "the digest suggestion stays a quiet link row");
    assert_eq!(text_of(&runtime, "home-digest-suggestion-0"), "");
    assert!(shown(&runtime).contains("View decision"));
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"),
        "live asks are answered on their one card, not duplicated in the digest");
    assert!(!has(&runtime, "home-digest-suggestion-1-decline"));
    assert!(!has(&runtime, "home-digest-line-gutter-0"));
    let primaries = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.key.as_deref().is_some_and(|key| key.starts_with("home-digest-suggestion-")) && element.role == "button" && element.fill == monkey::theme::accent())
        .count();
    assert_eq!(primaries, 0, "no suggestion row claims the accent fill");

    runtime.click("home-digest-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "mission-check".into())));
    let first = element(&runtime, "ask-mission-check-opt-0");
    let second = element(&runtime, "ask-mission-check-opt-1");
    assert_eq!(first.label.as_deref(), Some("Investigate"));
    assert_eq!(second.label.as_deref(), Some("Leave it"));
    assert_eq!(first.fill, monkey::theme::raised(), "first position no longer earns the accent");
    assert_eq!(second.fill, first.fill, "peer choices share one neutral treatment");
    assert_eq!(first.inset, second.inset, "peer choices share one padding");
    assert_eq!(element(&runtime, "ask-mission-check-opt-0-label").text_color,
        Some(monkey::theme::text()));
    let decline = element(&runtime, "ask-mission-check-decline");
    assert_eq!(decline.role, "button");
    assert_eq!(decline.fill.a, 0.0, "Decline stays a distinct quiet path");
    assert_eq!(element(&runtime, "ask-mission-check-decline-label").text_color,
        Some(monkey::theme::muted()));
    let accents = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting && element.role == "button" && element.fill == monkey::theme::accent())
        .count();
    assert_eq!(accents, 0, "peer choices claim no accent fill");
    assert!(first.focusable && second.focusable && decline.focusable,
        "digest-adjacent choices stay keyboard reachable");
    runtime.click("ask-mission-check-opt-1");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("mission-check"));
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        &[("mission-check".into(), Some("Leave it".into()), false)]
    );
}

#[test]
fn digest_suggestions_open_recorded_pull_and_owned_thread() {
    let suggestions = vec![
        DigestSuggestion {
            kind: DigestSuggestionKind::CheckPull,
            target: DigestSuggestionTarget::Pull("https://github.com/example/monkey/pull/9".into()),
            title: "Open recorded draft #9".into(),
            detail: None,
            refs: vec!["pull:https://github.com/example/monkey/pull/9".into()],
        },
        DigestSuggestion {
            kind: DigestSuggestionKind::OpenThread,
            target: DigestSuggestionTarget::Thread("monkey-thread".into()),
            title: "Open the root conversation".into(),
            detail: None,
            refs: vec!["thread:monkey-thread".into()],
        },
    ];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record("monkey", "root", Vec::new(), suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    );
    let mut runtime = home_runtime(fake, None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
            && matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0-pull"));
    assert!(has(&runtime, "home-digest-suggestion-1-thread"));
    runtime.click("home-digest-suggestion-0-pull");
    runtime.frame(0.0);
    assert_eq!(
        runtime.state.active_pull.as_deref(),
        Some("https://github.com/example/monkey/pull/9")
    );
    runtime.click("home-digest-suggestion-1-thread");
    runtime.frame(0.0);
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "monkey-thread");
}

#[test]
fn digest_actions_are_absent_for_unresolved_targets_and_child_asks() {
    let suggestions = vec![
        suggestion(
            DigestSuggestionKind::AnswerAsk,
            DigestSuggestionTarget::Ask("child-ask".into()),
            "Answer the child ask",
        ),
        suggestion(
            DigestSuggestionKind::OpenThread,
            DigestSuggestionTarget::Thread("worst-thread".into()),
            "Open a thread from another bot",
        ),
        suggestion(
            DigestSuggestionKind::CheckPull,
            DigestSuggestionTarget::Pull("https://github.com/example/monkey/pull/999".into()),
            "Open an unknown pull",
        ),
    ];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record("monkey", "root", Vec::new(), suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    );
    let mut runtime = home_runtime(fake, None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
            && matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    for index in 0..3 {
        assert!(
            has(&runtime, &format!("home-digest-suggestion-{index}-unavailable")),
            "suggestion {index} should show unavailable"
        );
    }
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "home-digest-suggestion-1-thread"));
    assert!(!has(&runtime, "home-digest-suggestion-2-pull"));
}

#[test]
fn bot_inbox_digest_uses_fresh_ack_revision_and_shows_stale_after_action() {
    let base = record(
        "quality-lead",
        "bot",
        vec![line(
            DigestLineKind::Fact,
            "Harden retry handling settled.",
            &["dispatch:child-work"],
        )],
        vec![
            suggestion(
                DigestSuggestionKind::AckCompletion,
                DigestSuggestionTarget::Dispatch("child-work".into()),
                "Acknowledge the retry work",
            ),
            suggestion(
                DigestSuggestionKind::ReadResult,
                DigestSuggestionTarget::Dispatch("child-work".into()),
                "Read the retry test",
            ),
            suggestion(
                DigestSuggestionKind::OpenThread,
                DigestSuggestionTarget::Thread("worst-thread".into()),
                "Open the retry conversation",
            ),
        ],
    );
    let stale = digest_view(
        Some(base.clone()),
        Some(DigestStaleness::Changed),
        true,
        None,
    );
    let fake = Fake::for_bot(
        home_snapshot(),
        "quality-lead",
        vec![
            Ok(digest_view(
                Some(base),
                Some(DigestStaleness::Unchanged),
                true,
                None,
            )),
            Ok(stale),
        ],
    )
    .with_inbox(child_inbox());
    let mut state = State::new(Link::new(fake.clone()));
    state.snapshot = home_snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| {
        matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "quality-lead")
            && state
                .digest_slot("quality-lead")
                .and_then(|slot| slot.view.as_ref())
                .is_some()
    });
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
    assert!(!has(&runtime, "bot-inbox-digest-card"));
    runtime.click("bot-inbox-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "bot-inbox-digest-card"));
    assert!(has(&runtime, "bot-inbox-completion-child-work"));
    assert!(has(&runtime, "bot-inbox-ask-child-ask"));
    assert!(!has(&runtime, "ask-child-ask-opt-0"));
    assert!(has(&runtime, "bot-inbox-digest-suggestion-0"));
    assert!(has(&runtime, "bot-inbox-digest-suggestion-1"));
    assert!(has(&runtime, "bot-inbox-digest-suggestion-2-thread"));

    runtime.click("bot-inbox-digest-suggestion-0");
    runtime.frame(0.0);
    assert!(has(&runtime, "bot-inbox-evidence-child-work"));
    runtime.click("bot-inbox-ack-child-work");
    pump(&mut runtime, |state| {
        fake.acknowledgements.lock().unwrap().len() == 1
            && state
                .digest_slot("quality-lead")
                .and_then(|slot| slot.view())
                .and_then(|view| view.stale)
                == Some(DigestStaleness::Changed)
    });
    assert_eq!(
        fake.acknowledgements.lock().unwrap().as_slice(),
        &[("quality-lead".into(), "child-work".into(), 3)]
    );
    assert!(!has(&runtime, "bot-inbox-digest-stale"));
    assert_eq!(text_of(&runtime, "bot-inbox-digest-freshness"), "Summary out of date");
    let words = shown(&runtime);
    assert_eq!(words.matches("Summary out of date").count(), 1, "{words}");
    assert!(!words.contains("Input changed"), "{words}");
    assert_eq!(label_of(&runtime, "bot-inbox-digest-generate"), "Refresh summary");
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
}

#[test]
fn child_digest_never_exposes_answer_actions_even_if_a_row_claims_one() {
    let suggestions = vec![
        suggestion(
            DigestSuggestionKind::AnswerAsk,
            DigestSuggestionTarget::Ask("child-ask".into()),
            "Answer the child ask",
        ),
        suggestion(
            DigestSuggestionKind::DeclineAsk,
            DigestSuggestionTarget::Ask("child-ask".into()),
            "Decline the child ask",
        ),
    ];
    let fake = Fake::for_bot(
        home_snapshot(),
        "quality-lead",
        vec![Ok(digest_view(
            Some(record("quality-lead", "bot", Vec::new(), suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    )
    .with_inbox(child_inbox());
    let mut state = State::new(Link::new(fake));
    state.snapshot = home_snapshot();
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|state, _| state.open_bot_inbox("quality-lead"));
    pump(&mut runtime, |state| {
        state
            .digest_slot("quality-lead")
            .and_then(|slot| slot.view.as_ref())
            .is_some()
            && matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "quality-lead")
    });
    runtime.click("bot-inbox-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "bot-inbox-digest-suggestion-0-unavailable"));
    assert!(has(&runtime, "bot-inbox-digest-suggestion-1-unavailable"));
    assert!(!has(&runtime, "bot-inbox-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "bot-inbox-digest-suggestion-1-decline"));
}

#[test]
fn home_digest_loads_root_inbox_on_demand_for_all_actions() {
    let suggestions = vec![
        suggestion(
            DigestSuggestionKind::AnswerAsk,
            DigestSuggestionTarget::Ask("mission-check".into()),
            "Decide the failed release check",
        ),
        suggestion(
            DigestSuggestionKind::DeclineAsk,
            DigestSuggestionTarget::Ask("decline-ask".into()),
            "Decline the follow-up",
        ),
        suggestion(
            DigestSuggestionKind::AckCompletion,
            DigestSuggestionTarget::Dispatch("done-work".into()),
            "Acknowledge the settled review",
        ),
        suggestion(
            DigestSuggestionKind::ReadResult,
            DigestSuggestionTarget::Dispatch("done-work".into()),
            "Read the review result",
        ),
        DigestSuggestion {
            kind: DigestSuggestionKind::CheckPull,
            target: DigestSuggestionTarget::Pull("https://github.com/example/monkey/pull/9".into()),
            title: "Open recorded draft #9".into(),
            detail: None,
            refs: vec!["pull:https://github.com/example/monkey/pull/9".into()],
        },
        DigestSuggestion {
            kind: DigestSuggestionKind::OpenThread,
            target: DigestSuggestionTarget::Thread("monkey-thread".into()),
            title: "Open the root conversation".into(),
            detail: None,
            refs: vec!["thread:monkey-thread".into()],
        },
    ];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record("monkey", "root", Vec::new(), suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    )
    .with_inbox(full_root_inbox());
    let mut runtime = home_runtime(fake.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
            && matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert_eq!(fake.digest_gets.load(Ordering::SeqCst), 1);
    assert_eq!(fake.inbox_gets.load(Ordering::SeqCst), 1);
    assert_eq!(fake.digest_posts.load(Ordering::SeqCst), 0);
    for key in [
        "home-digest-suggestion-0",
        "home-digest-suggestion-1",
        "home-digest-suggestion-2",
        "home-digest-suggestion-3",
        "home-digest-suggestion-4-pull",
        "home-digest-suggestion-5-thread",
    ] {
        assert!(has(&runtime, key), "missing {key}");
    }
    assert!(!has(&runtime, "home-digest-raw-loading"));

    runtime.click("home-digest-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "mission-check".into())));
    assert!(has(&runtime, "ask-mission-check-opt-0"));
    runtime.click("ask-mission-check-opt-0");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("mission-check"));
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        &[("mission-check".into(), Some("Investigate".into()), false)]
    );
    runtime.click("home-digest-suggestion-1");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "decline-ask".into())));
    assert!(has(&runtime, "ask-decline-ask-opt-1"));
    runtime.click("ask-decline-ask-opt-1");
    pump(&mut runtime, |state| state.cleared_home_asks.contains("decline-ask"));
    runtime.click("home-digest-suggestion-3");
    runtime.frame(0.0);
    runtime.click("home-result-evidence-done-work");
    runtime.frame(0.0);
    assert!(runtime.state.dispatch_diff.is_some());
    runtime.click("home-digest-suggestion-4-pull");
    runtime.frame(0.0);
    assert_eq!(
        runtime.state.active_pull.as_deref(),
        Some("https://github.com/example/monkey/pull/9")
    );
    runtime.click("home-result-ack-done-work");
    pump(&mut runtime, |state| !state.pending_completions.iter().any(|(_, d, _)| d == "done-work"));
    assert_eq!(
        fake.acknowledgements.lock().unwrap().as_slice(),
        &[("monkey".into(), "done-work".into(), 7)]
    );
    runtime.update(|state, _| state.go_home());
    runtime.frame(0.0);
    // The digest is still present after returning Home; reopen from the slot fixture fallback
    // by pumping until the fresh root inbox arrives.
    pump(&mut runtime, |state| {
        matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
            && state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
    });
    runtime.click("home-digest-suggestion-5-thread");
    runtime.frame(0.0);
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "monkey-thread");
}

#[test]
fn home_digest_shows_why_actions_wait_and_recovers_with_retry() {
    let suggestions = vec![suggestion(
        DigestSuggestionKind::AckCompletion,
        DigestSuggestionTarget::Dispatch("done-work".into()),
        "Acknowledge the settled review",
    )];
    let fake = Fake::new(
        home_snapshot(),
        vec![Ok(digest_view(
            Some(record("monkey", "root", Vec::new(), suggestions)),
            Some(DigestStaleness::Unchanged),
            true,
            None,
        ))],
    )
    .with_inbox(full_root_inbox())
    .with_inbox_error("raw inbox is temporarily unavailable");
    let mut runtime = home_runtime(fake.clone(), None);
    pump(&mut runtime, |state| {
        state.digest_slot("monkey").and_then(|slot| slot.view.as_ref()).is_some()
            && state.digest_inbox_error("monkey").is_some()
    });
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-raw-error"));
    assert!(has(&runtime, "home-digest-raw-retry"));
    assert_eq!(label_of(&runtime, "home-digest-raw-retry"), "Refresh live records");
    assert_eq!(label_of(&runtime, "home-digest-generate"), "Refresh summary");
    assert!(!has(&runtime, "home-digest-suggestion-0-ack"));
    assert!(has(&runtime, "home-digest-suggestion-0-unavailable"));
    assert!(shown(&runtime).contains("raw inbox is temporarily unavailable"));

    *fake.inbox_error.lock().unwrap() = None;
    runtime.click("home-digest-raw-retry");
    pump(&mut runtime, |state| {
        matches!(&state.bot_inbox, Some((bot, Some(Ok(_)))) if bot == "monkey")
    });
    assert!(has(&runtime, "home-digest-suggestion-0"));
    runtime.click("home-digest-suggestion-0");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-result-ack-done-work"));
    assert!(!has(&runtime, "home-digest-raw-error"));
    assert!(fake.inbox_gets.load(Ordering::SeqCst) >= 2);
    assert_eq!(fake.acknowledgements.lock().unwrap().len(), 0);
}

#[test]
fn home_digest_loading_inbox_shows_waiting_state_not_a_stale_ack() {
    let suggestions = vec![suggestion(
        DigestSuggestionKind::AckCompletion,
        DigestSuggestionTarget::Dispatch("done-work".into()),
        "Acknowledge the settled review",
    )];
    let mut state = State::new(Link::new(Fake::new(home_snapshot(), vec![])));
    state.snapshot = home_snapshot();
    state.fixture = true;
    state.digests.insert(
        "monkey".into(),
        BotDigestSlot {
            view: Some(Ok(digest_view(
                Some(record("monkey", "root", Vec::new(), suggestions)),
                Some(DigestStaleness::Unchanged),
                true,
                None,
            ))),
            ..Default::default()
        },
    );
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-raw-loading"));
    assert!(has(&runtime, "home-digest-suggestion-0-loading"));
    assert!(!has(&runtime, "home-digest-suggestion-0-ack"));
    runtime.update(|state, _| {
        state.bot_inbox = Some(("monkey".into(), Some(Ok(full_root_inbox()))));
    });
    runtime.frame(0.0);
    assert!(!has(&runtime, "home-digest-raw-loading"));
    assert!(has(&runtime, "home-digest-suggestion-0"));
    runtime.click("home-digest-suggestion-0");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-result-ack-done-work"));
}

#[test]
fn home_digest_ask_actions_require_a_current_actionable_raw_ask() {
    let suggestions = vec![
        suggestion(
            DigestSuggestionKind::AnswerAsk,
            DigestSuggestionTarget::Ask("mission-check".into()),
            "Answer the ask",
        ),
        suggestion(
            DigestSuggestionKind::DeclineAsk,
            DigestSuggestionTarget::Ask("decline-ask".into()),
            "Decline the ask",
        ),
    ];
    let mut state = State::new(Link::new(Fake::new(home_snapshot(), vec![])));
    state.snapshot = home_snapshot();
    state.fixture = true;
    state.digests.insert(
        "monkey".into(),
        BotDigestSlot {
            view: Some(Ok(digest_view(
                Some(record("monkey", "root", Vec::new(), suggestions)),
                Some(DigestStaleness::Changed),
                true,
                None,
            ))),
            ..Default::default()
        },
    );
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.click("home-digest-toggle");
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0-loading"));
    assert!(has(&runtime, "home-digest-suggestion-1-loading"));
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "home-digest-suggestion-1-decline"));

    runtime.update(|state, _| {
        state.bot_inbox = Some(("monkey".into(), Some(Err("inbox unavailable".into()))));
    });
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0-unavailable"));
    assert!(has(&runtime, "home-digest-suggestion-1-unavailable"));
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "home-digest-suggestion-1-decline"));

    runtime.update(|state, _| {
        state.bot_inbox = Some(("monkey".into(), Some(Ok(root_inbox()))));
    });
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0-unavailable"));
    assert!(has(&runtime, "home-digest-suggestion-1-unavailable"));
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "home-digest-suggestion-1-decline"));

    runtime.update(|state, _| {
        let mut inbox = full_root_inbox();
        inbox.bot = "quality-lead".into();
        state.bot_inbox = Some(("quality-lead".into(), Some(Ok(inbox))));
    });
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0-loading"));
    assert!(has(&runtime, "home-digest-suggestion-1-loading"));
    assert!(!has(&runtime, "ask-mission-check-opt-0"));

    runtime.update(|state, _| {
        state.bot_inbox = Some(("monkey".into(), Some(Ok(full_root_inbox()))));
    });
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-suggestion-0"));
    assert!(has(&runtime, "home-digest-suggestion-1"));
    assert!(!has(&runtime, "home-digest-suggestion-0-opt-0"));
    assert!(!has(&runtime, "home-digest-suggestion-1-decline"));
    runtime.click("home-digest-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "mission-check".into())));
    assert!(has(&runtime, "ask-mission-check-opt-0"));
    assert!(!has(&runtime, "ask-decline-ask-opt-0"));
    runtime.click("home-digest-suggestion-1");
    runtime.frame(0.0);
    assert_eq!(runtime.state.home_decision.as_ref(), Some(&("monkey".into(), "decline-ask".into())));
    assert!(has(&runtime, "ask-decline-ask-opt-1"));
    assert!(!has(&runtime, "ask-mission-check-opt-0"));
}

#[test]
fn digest_loading_state_still_renders_raw_cards() {
    let mut state = State::new(Link::new(Fake::new(home_snapshot(), vec![])));
    state.snapshot = home_snapshot();
    state.fixture = true;
    state.digests.insert(
        "monkey".into(),
        BotDigestSlot {
            loading: true,
            ..Default::default()
        },
    );
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    assert!(has(&runtime, "home-digest-loading"));
    assert!(has(&runtime, "home-inbox-list"));
    assert!(shown(&runtime).contains("Loading stored summary"));
    assert!(!has(&runtime, "home-digest-toggle"));
    assert!(!has(&runtime, "home-digest-card"));
}
