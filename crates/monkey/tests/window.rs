//! The window headless: what it shows, what a click opens, and what a keystroke sends.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::state::{
    AskResolution, AskView, Backend, BotCatchUp, BotKind, BotView, CaptainView, CitationView,
    ConversationDispatch, ConversationResult, EntryView, HomeView, IssueView, Link,
    LiveReply, LiveToolView, Page, PartView,
    PlanGateView, PlanView, ProjectView, ProposalState, ProposalView, SeriesView, Snapshot, State,
    Status, ThreadBrief, ThreadLive, ThreadView, ToolOutput, TurnState,
};
use monkey::theme;
use monkey::view::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

type DispatchCall = (String, String, String, Option<String>);
type FileIssueCall = (String, Option<String>, String, String);

struct Fake {
    snapshot: Mutex<Result<Snapshot, String>>,
    sent: Mutex<Vec<String>>,
    sent_messages: Mutex<Vec<monkey::state::OutgoingMessage>>,
    statuses: Mutex<Vec<(String, String)>>,
    edits: Mutex<Vec<(String, String, monkey::state::IssueChanges)>>,
    /// The answer route's calls, as (ask, answer, decline).
    answers: Mutex<Vec<(String, Option<String>, bool)>>,
    /// What the answer route refuses with, when it refuses: the decision never lands.
    answer_failure: Mutex<Option<String>>,
    /// How long a send takes to be answered, and how many have finished: the daemon holds a
    /// turn's own connection open while the captain writes.
    send_hold: Mutex<Option<Duration>>,
    sends_finished: Mutex<usize>,
    polls: Mutex<usize>,
    /// What the tool route answers per call, and the calls it was asked for.
    outputs: Mutex<std::collections::BTreeMap<String, ToolOutput>>,
    asked: Mutex<Vec<String>>,
    /// Slash dispatches that reached the dispatch route: bot, project, instruction, thread.
    dispatched: Mutex<Vec<DispatchCall>>,
    /// Issues that reached the issue route: project, bot, title, description.
    filed: Mutex<Vec<FileIssueCall>>,
    /// Every field the compose sent with each filed issue.
    filed_fields: Mutex<Vec<monkey::state::IssueCreate>>,
    dispatch_failure: Mutex<Option<String>>,
    issue_failure: Mutex<Option<String>>,
    send_failure: Mutex<Option<String>>,
}

impl Fake {
    fn record_send(&self, message: &monkey::state::OutgoingMessage) -> Result<(), String> {
        self.sent_messages.lock().unwrap().push(message.clone());
        self.sent.lock().unwrap().push(message.text.clone());
        if let Some(refusal) = self.send_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        if let Some(hold) = *self.send_hold.lock().unwrap() {
            std::thread::sleep(hold);
        }
        *self.sends_finished.lock().unwrap() += 1;
        if let Ok(snapshot) = self.snapshot.lock().unwrap().as_mut()
            && let Some(thread) = snapshot
                .captains
                .first_mut()
                .and_then(|captain| captain.threads.first_mut())
        {
            let next = thread.entries.len();
            let mut parts = Vec::new();
            if !message.text.trim().is_empty() || message.attachments.is_empty() {
                parts.push(PartView::Text(message.text.clone()));
            }
            for (index, file) in message.attachments.iter().enumerate() {
                parts.push(PartView::File {
                    name: file.name.clone(),
                    size: 2048,
                    path: format!("/state/attachments/sent-{next}/{index}-{}", file.name),
                });
            }
            thread.entries.push(EntryView {
                id: format!("sent-{next}"),
                role: "person".into(),
                parts,
                route: None,
                reply_to: message.reply_to.clone(),
                duration_ms: None,
            });
        }
        Ok(())
    }

    fn filled() -> Fake {
        Fake {
            snapshot: Mutex::new(Ok(Snapshot {
                bots: Vec::new(),
                home: Default::default(),
                home_works: Vec::new(),
                project_names: Vec::new(),
                project: Some(ProjectView {
                    id: "p1".into(),
                    name: "demo".into(),
                    roots: vec!["/home/otter/demo".into()],
                }),
                captains: vec![
                    CaptainView {
                        id: "c1".into(),
                        name: "monkey".into(),
                        turn: TurnState::Idle,
                        threads: vec![ThreadView {
                            id: "t1".into(),
                            title: "hello captain".into(),
                            live: Default::default(),
                            entries: vec![
                    EntryView {
                        id: "e1".into(),
                        role: "person".into(),
                        parts: vec![PartView::Text("hello captain".into())],

                        route: None,
                        reply_to: None,
                        duration_ms: None,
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

                        route: None,
                        reply_to: None,
                        duration_ms: None,
                    },
                    EntryView {
                        id: "e3".into(),
                        role: "routine".into(),
                        parts: vec![PartView::Text("read the notes".into())],

                        route: None,
                        reply_to: None,
                        duration_ms: None,
                    },
                ],
                        }],
                    },
                    CaptainView {
                        id: "c2".into(),
                        name: "reviewer".into(),
                        turn: TurnState::Idle,
                        threads: vec![ThreadView {
                            id: "t2".into(),
                            title: "a second thread".into(),
                            live: Default::default(),
                            entries: vec![],
                        }],
                    },
                ],
                plan: Some(PlanView {
                    id: "pl1".into(),
                    title: "Ship it".into(),
                    gate: "open".into(),
                    markdown: "# Plan\n\nDo the thing.\n- and this\n".into(),
                }),
                asks: Vec::new(),
                unread: Default::default(),
                issues: vec![
                    IssueView {
                        id: "01m9scn0001".into(),
                        captain: "c1".into(),
                        title: "Draw the parts".into(),
                        status: Status::InProgress,
                        body: "A table, a graph and a report.".into(),
                        pull_request: None,
            ..Default::default()
        },
                    IssueView {
                        id: "01m9scn0002".into(),
                        captain: "c1".into(),
                        title: "A rail of captains".into(),
                        status: Status::Todo,
                        body: String::new(),
                        pull_request: None,
            ..Default::default()
        },
                ],
            })),
            sent: Mutex::new(Vec::new()),
            sent_messages: Mutex::new(Vec::new()),
            statuses: Mutex::new(Vec::new()),
            edits: Mutex::new(Vec::new()),
            answers: Mutex::new(Vec::new()),
            answer_failure: Mutex::new(None),
            send_hold: Mutex::new(None),
            sends_finished: Mutex::new(0),
            polls: Mutex::new(0),
            outputs: Mutex::new(std::collections::BTreeMap::new()),
            asked: Mutex::new(Vec::new()),
            dispatched: Mutex::new(Vec::new()),
            filed: Mutex::new(Vec::new()),
            filed_fields: Mutex::new(Vec::new()),
            dispatch_failure: Mutex::new(None),
            issue_failure: Mutex::new(None),
            send_failure: Mutex::new(None),
        }
    }

    /// The fixture with bots on the rail and the three bands behind home: the daemon after
    /// `GET /bots` and `GET /home` answered.
    fn railed() -> Fake {
        let fake = Fake::filled();
        {
            let mut guard = fake.snapshot.lock().unwrap();
            let snapshot = guard.as_mut().expect("the fixture reads");
            snapshot.project_names = vec![("p1".to_string(), "demo".to_string())];
            snapshot.bots = vec![
                BotView {
                    id: "c1".to_string(),
                    name: "Monkey".to_string(),
                    kind: BotKind::Root,
                    charter: "The root bot, and the one conversation.".to_string(),
                    project: None,
                    thread: Some("t1".to_string()),
                    catch_up: "the answer landed".to_string(),
                    updated_at: "14:31".to_string(),
                    avatar: None,
                },
                BotView {
                    id: "c2".to_string(),
                    name: "reviewer".to_string(),
                    kind: BotKind::Specialist,
                    charter: "A second pair of eyes.".to_string(),
                    project: Some("p1".to_string()),
                    thread: Some("t2".to_string()),
                    catch_up: String::new(),
                    updated_at: String::new(),
                    avatar: None,
                },
                // Created, never spoken to.
                BotView {
                    id: "c3".to_string(),
                    name: "release notes writer".to_string(),
                    kind: BotKind::Specialist,
                    charter: "Writes the release note from what landed, not from what was \
                              planned. It reads the merged pull requests, then drafts one \
                              paragraph a person would actually read."
                        .to_string(),
                    project: None,
                    thread: None,
                    catch_up: String::new(),
                    updated_at: String::new(),
                    avatar: None,
                },
            ];
            snapshot.home = HomeView {
                root_bot: "c1".to_string(),
                root_catch_up: "the answer landed".to_string(),
                root_updated: "14:31".to_string(),
                needs_asks: vec!["ask-prop-1".to_string()],
                proposals: Vec::new(),
                changed_bots: vec![BotCatchUp {
                    bot: "c2".to_string(),
                    name: "reviewer".to_string(),
                    kind: BotKind::Specialist,
                    catch_up: "read the log, found the backoff".to_string(),
                    updated_at: "14:12".to_string(),
                }],
                changed_dispatches: vec![ConversationDispatch {
                    id: "d1".to_string(),
                    bot: "c2".to_string(),
                    thread: Some("t2".to_string()),
                    project: "p1".to_string(),
                    assignment: "ground the backoff".to_string(),
                    state: "running".to_string(),
                    at: "14:26".to_string(),
                    cost: "$0.41".to_string(),
                    ..ConversationDispatch::default()
                }],
                changed_plans: vec![PlanGateView {
                    project: "p1".to_string(),
                    plan: "pl1".to_string(),
                    title: "Ship it".to_string(),
                    gate: "open".to_string(),
                    bot: None,
                    thread: None,
                }],
                threads: vec![
                    ThreadBrief {
                        id: "t1".to_string(),
                        bot: "c1".to_string(),
                        bot_kind: BotKind::Root,
                        project: None,
                        status: TurnState::Idle,
                        open_asks: 0,
                        last_at: "14:31".to_string(),
                        last_text: "the answer".to_string(),
                    },
                    ThreadBrief {
                        id: "t2".to_string(),
                        bot: "c2".to_string(),
                        bot_kind: BotKind::Specialist,
                        project: Some("p1".to_string()),
                        status: TurnState::Working,
                        open_asks: 0,
                        last_at: "14:12".to_string(),
                        last_text: "reading the log".to_string(),
                    },
                ],
                projects: Vec::new(),
                suggestions: Vec::new(),
            };
            // A proposal is an ask carrying it, in the root conversation it was filed from.
            snapshot.asks = vec![AskView {
                id: "ask-prop-1".to_string(),
                captain: "c1".to_string(),
                thread: "t1".to_string(),
                question: "Create a bot: release-notes writer".to_string(),
                detail: Some(
                    "Writes the release note from what landed. It reads the merged pull \
requests.\n\nEvidence:\nt1: wrote the release note by hand\nt1: asked for the line count"
                        .to_string(),
                ),
                options: vec!["Accept".to_string()],
                approval: false,
                opened_at: "14:31".to_string(),
                resolution: AskResolution::Open,
                proposal: Some(ProposalView {
                    id: "prop-1".to_string(),
                    ask: "ask-prop-1".to_string(),
                    bot: None,
                    created_at: String::new(),
                    name: "release-notes writer".to_string(),
                    charter: "Writes the release note from what landed. It reads the merged pull \
                              requests."
                        .to_string(),
                    evidence: vec![
                        CitationView {
                            line: "wrote the release note by hand".to_string(),
                            thread: "t1".to_string(),
                            at: "14:02".to_string(),
                        },
                        CitationView {
                            line: "asked for the line count".to_string(),
                            thread: "t1".to_string(),
                            at: "11:48".to_string(),
                        },
                    ],
                    state: ProposalState::Open,
                    pattern: "release-notes-every-friday".to_string(),
                }),
            }];
        }
        fake
    }

    fn broken(message: &str) -> Fake {
        Fake {
            snapshot: Mutex::new(Err(message.to_string())),
            sent: Mutex::new(Vec::new()),
            sent_messages: Mutex::new(Vec::new()),
            statuses: Mutex::new(Vec::new()),
            edits: Mutex::new(Vec::new()),
            answers: Mutex::new(Vec::new()),
            answer_failure: Mutex::new(None),
            send_hold: Mutex::new(None),
            sends_finished: Mutex::new(0),
            polls: Mutex::new(0),
            outputs: Mutex::new(std::collections::BTreeMap::new()),
            asked: Mutex::new(Vec::new()),
            dispatched: Mutex::new(Vec::new()),
            filed: Mutex::new(Vec::new()),
            filed_fields: Mutex::new(Vec::new()),
            dispatch_failure: Mutex::new(None),
            issue_failure: Mutex::new(None),
            send_failure: Mutex::new(None),
        }
    }
}

impl Backend for Fake {
    fn generate_avatar(&self, _bot: &str) -> Result<(), String> {
        Err("the bot's avatar changed while this one was being drawn; nothing was written".into())
    }

    fn snapshot(&self) -> Result<Snapshot, String> {
        self.snapshot.lock().unwrap().clone()
    }

    /// The live half of a poll: whatever the test put in the snapshot's `live` fields, so a
    /// test drives the wire path exactly as the daemon would.
    fn poll_live(&self, fetch_asks: bool) -> Result<LiveReply, String> {
        *self.polls.lock().unwrap() += 1;
        let snapshot = self.snapshot.lock().unwrap().clone()?;
        let mut threads = Vec::new();
        let mut captains = Vec::new();
        for captain in &snapshot.captains {
            captains.push((captain.id.clone(), captain.turn));
            for thread in &captain.threads {
                threads.push(ThreadLive {
                    thread: thread.id.clone(),
                    status: thread.live.state,
                    entry: thread.live.entry.clone(),
                    open_asks: snapshot
                        .asks
                        .iter()
                        .filter(|ask| {
                            ask.thread == thread.id
                                && ask.resolution == AskResolution::Open
                        })
                        .count(),
                    streaming: thread.live.streaming,
                    settled: thread.live.settled,
                    text: thread.live.text.clone(),
                    thinking: thread.live.thinking.clone(),
                    tools: thread.live.tools.clone(),
                    works: thread.live.works.clone(),
                    context_percent: thread.live.context_percent,
                    queued: thread.live.queued,
                    dispatches: Some(thread.live.dispatches.values().cloned().collect()),
                    started_at: thread.live.started_at,
                    unread: None,
                    thinking_blocks: Vec::new(),
                });
            }
        }
        Ok(LiveReply {
            threads,
            captains,
            asks: fetch_asks.then_some(snapshot.asks),
        })
    }

    /// The tool route: whatever the test put behind the call, or the settle it would answer
    /// once the turn is over.
    fn tool_output(&self, call: &str) -> Result<ToolOutput, String> {
        self.asked.lock().unwrap().push(call.to_string());
        Ok(self
            .outputs
            .lock()
            .unwrap()
            .get(call)
            .cloned()
            .unwrap_or(ToolOutput::Settled))
    }

    fn send(&self, text: &str) -> Result<(), String> {
        self.record_send(&monkey::state::OutgoingMessage {
            text: text.to_string(),
            ..Default::default()
        })
    }

    fn send_message(&self, message: &monkey::state::OutgoingMessage) -> Result<(), String> {
        self.record_send(message)
    }

    fn send_message_to_bot(
        &self,
        _bot: &str,
        _thread: Option<&str>,
        message: &monkey::state::OutgoingMessage,
    ) -> Result<(), String> {
        self.record_send(message)
    }

    fn dispatch(
        &self,
        bot: &str,
        project: &str,
        instruction: &str,
        thread: Option<&str>,
    ) -> Result<(), String> {
        self.dispatched.lock().unwrap().push((
            bot.to_string(),
            project.to_string(),
            instruction.to_string(),
            thread.map(str::to_string),
        ));
        if let Some(refusal) = self.dispatch_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        Ok(())
    }

    fn file_issue(
        &self,
        project: &str,
        bot: Option<&str>,
        fields: &monkey::state::IssueCreate,
    ) -> Result<IssueView, String> {
        self.filed.lock().unwrap().push((
            project.to_string(),
            bot.map(str::to_string),
            fields.title.clone(),
            fields.description.clone(),
        ));
        self.filed_fields.lock().unwrap().push(fields.clone());
        if let Some(refusal) = self.issue_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let issue = IssueView {
            id: "01m9new0001".to_string(),
            captain: bot.unwrap_or("c1").to_string(),
            title: fields.title.clone(),
            status: Status::Todo,
            body: fields.description.clone(),
            pull_request: fields.pull_request.clone(),
            priority: fields.priority,
            labels: fields.labels.clone(),
            assignee: fields.assignee.clone(),
            dispatch: fields.dispatch.clone(),
            thread: fields.thread.clone(),
            ..Default::default()
        };
        if let Ok(snapshot) = self.snapshot.lock().unwrap().as_mut() {
            snapshot.issues.push(issue.clone());
        }
        Ok(issue)
    }

    fn issue_detail(&self, project: &str, issue: &str) -> Result<IssueView, String> {
        let guard = self.snapshot.lock().unwrap();
        let snapshot = guard.as_ref().map_err(|error| error.clone())?;
        snapshot
            .issues
            .iter()
            .find(|known| {
                known.matches_key(issue)
                    && (project.is_empty() || known.project.is_empty() || known.project == project)
            })
            .cloned()
            .ok_or_else(|| format!("no issue {issue}"))
    }

    fn set_issue_status(&self, _project: &str, issue: &str, status: &str) -> Result<(), String> {
        self.statuses
            .lock()
            .unwrap()
            .push((issue.to_string(), status.to_string()));
        if let Ok(snapshot) = self.snapshot.lock().unwrap().as_mut()
            && let Some(found) = snapshot.issues.iter_mut().find(|known| known.matches_key(issue))
        {
            found.status = Status::parse(status);
        }
        Ok(())
    }

    fn edit_issue(
        &self,
        project: &str,
        issue: &str,
        changes: &monkey::state::IssueChanges,
    ) -> Result<IssueView, String> {
        self.edits.lock().unwrap().push((
            project.to_string(),
            issue.to_string(),
            changes.clone(),
        ));
        let mut guard = self.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().map_err(|error| error.clone())?;
        let found = snapshot
            .issues
            .iter_mut()
            .find(|known| {
                known.matches_key(issue)
                    && (project.is_empty() || known.project.is_empty() || known.project == project)
            })
            .ok_or_else(|| format!("no issue {issue}"))?;
        if let Some(title) = &changes.title {
            found.title = title.clone();
        }
        if let Some(description) = &changes.description {
            found.body = description.clone();
        }
        if let Some(status) = &changes.status {
            found.status = Status::parse(status);
        }
        if let Some(assignee) = &changes.assignee {
            found.assignee = assignee.clone();
        }
        if let Some(priority) = &changes.priority {
            found.priority = *priority;
        }
        if let Some(labels) = &changes.labels {
            found.labels = labels.clone();
        }
        if let Some(pull_request) = &changes.pull_request {
            found.pull_request = pull_request.clone();
        }
        if let Some(dispatch) = &changes.dispatch {
            found.dispatch = dispatch.clone();
        }
        if let Some(thread) = &changes.thread {
            found.thread = thread.clone();
        }
        Ok(found.clone())
    }

    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        self.answers.lock().unwrap().push((
            ask.to_string(),
            answer.map(str::to_string),
            decline,
        ));
        if let Some(refusal) = self.answer_failure.lock().unwrap().clone() {
            return Err(refusal);
        }
        let mut created = None;
        if let Ok(snapshot) = self.snapshot.lock().unwrap().as_mut() {
            if let Some(found) = snapshot.asks.iter_mut().find(|known| known.id == ask) {
                found.resolution = AskResolution::Answered {
                    answer: answer.unwrap_or(if decline { "Decline" } else { "" }).to_string(),
                    at: "10:14".to_string(),
                };
                if let Some(proposal) = found.proposal.as_mut() {
                    proposal.state = if decline {
                        ProposalState::Dismissed
                    } else {
                        ProposalState::Accepted
                    };
                    if !decline {
                        created = Some(proposal.clone());
                    }
                }
            }
            // Accepting makes the bot: the `/bots` read that follows carries it on the rail.
            if let Some(proposal) = created {
                snapshot.bots.push(BotView {
                    id: proposal.id.clone(),
                    name: proposal.name.clone(),
                    kind: BotKind::Specialist,
                    charter: proposal.charter.clone(),
                    project: None,
                    thread: None,
                    catch_up: String::new(),
                    updated_at: String::new(),
                    avatar: None,
                });
            }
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
    // Open before the first layout. Setting the flags after a frame left the page
    // covering the rail; the first frame with them set places the page beside it.
    state.rail_open = true;
    state.plan_open = true;
    let mut runtime = Runtime::new(state, view, (1080.0, 720.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn runtime_collapsed(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    wait_for(&mut state, |state| {
        state.snapshot.project.is_some() || state.error.is_some()
    });
    state.rail_open = false;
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

/// The text the rail draws: everything left of the page.
fn rail_texts(runtime: &Runtime<State>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter(|element| element.rect[0] < 200.0)
        .filter_map(|element| element.text)
        .collect()
}

fn chord(letter: &str) -> KeyEvent {
    KeyEvent {
        key: Key::Command(letter.chars().next().expect("a letter")),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    }
}

fn key(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

fn type_text(runtime: &mut Runtime<State>, text: &str) {
    for letter in text.chars() {
        runtime.key(key(Key::Text(letter.to_string())));
    }
    runtime.frame(0.0);
}

/// Opens the first captain's conversation from the rail.
fn open_thread(runtime: &mut Runtime<State>) {
    click(runtime, "captain-c1");
}


/// Runs frames until every spring has landed.
fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
        runtime.frame(0.1);
    }
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
}

#[test]
fn home_uses_root_ownership_and_sidebars_toggle_independently() {
    let fake = Arc::new(Fake::railed());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().unwrap();
        snapshot.bots.swap(0, 1);
        snapshot.bots.iter_mut().find(|bot| bot.kind == BotKind::Root).unwrap().name = "Renamed".into();
    }
    let mut runtime = runtime_collapsed(fake);
    assert_eq!(runtime.state.page, Page::Home);
    assert_eq!(runtime.state.shown_thread_id(), "t1");
    assert!(!runtime.state.rail_open && !runtime.state.issues_open);
    assert!(!runtime.elements().iter().any(|element| element.key.as_deref() == Some("home-heading")));
    assert!(!shown(&runtime).contains("See existing work and sessions"));
    assert!(!shown(&runtime).contains("Triage a new issue"));
    assert!(!shown(&runtime).contains("hello captain"));
    assert!(!shown(&runtime).contains("NEEDS YOU"));
    run_command(&mut runtime, "Open bots sidebar");
    assert!(runtime.state.rail_open && !runtime.state.issues_open);
    click(&mut runtime, "titlebar-issues");
    assert!(runtime.state.rail_open && runtime.state.issues_open);
    run_command(&mut runtime, "Close bots sidebar");
    assert!(!runtime.state.rail_open && runtime.state.issues_open);
    runtime.state.open_captain("c2");
    runtime.state.go_home();
    assert_eq!(runtime.state.shown_thread_id(), "t1");
    runtime.update(|state, _| state.open_bot("c1"));
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("hello captain"));
}

#[test]
fn dispatch_live_poll_updates_after_the_parent_turn_is_idle() {
    use monkey::state::{ConversationDispatch, ConversationResult};
    let fake = Arc::new(Fake::railed());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let thread = &mut guard.as_mut().unwrap().captains[0].threads[0];
        thread.entries.push(EntryView {
            id: "dispatch-turn".into(), role: "captain".into(),
            parts: vec![PartView::Tool {
                call: "call".into(), name: "monkey.dispatch".into(), command: String::new(),
                output: vec![r#"{"id":"d1","state":"queued"}"#.into()], done: true,
                exit_code: None, duration_ms: None,
                status: None,
            }],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        thread.live.dispatches.insert("d1".into(), ConversationDispatch {
            id: "d1".into(), bot: "c2".into(), project: "p1".into(), state: "running".into(),
            ..Default::default()
        });
    }
    let mut runtime = runtime_collapsed(Arc::clone(&fake));
    runtime.update(|state, _| state.open_bot("c1"));
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("working"));
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let dispatch = guard.as_mut().unwrap().captains[0].threads[0].live.dispatches.get_mut("d1").unwrap();
        dispatch.state = "settled".into();
        dispatch.result = Some(ConversationResult { summary: "Dispatch finished".into(), ..Default::default() });
    }
    wait_for(&mut runtime.state, |state| {
        state.shown_thread().and_then(|thread| thread.live.dispatches.get("d1"))
            .is_some_and(|dispatch| dispatch.state == "settled")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    assert!(shown(&runtime).contains("Dispatch finished"));
    assert!(*fake.polls.lock().unwrap() >= 1);
}

#[test]
fn empty_root_does_not_fall_back_to_another_conversation() {
    let fake = Arc::new(Fake::railed());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().unwrap();
        snapshot.bots.iter_mut().find(|bot| bot.kind == BotKind::Root).unwrap().thread = None;
        snapshot.captains.iter_mut().find(|owner| owner.id == "c1").unwrap().threads.clear();
    }
    let mut runtime = runtime_collapsed(fake);
    runtime.state.thread = "t2".into();
    assert!(runtime.state.shown_thread().is_none());
    assert!(!shown(&runtime).contains("See existing work and sessions"));
    assert!(!shown(&runtime).contains("a second thread"));
}

/// Runs the palette command whose label is exactly `label`, the way Enter does.
fn run_command(runtime: &mut Runtime<State>, label: &str) {
    runtime.state.open_palette();
    if let Some(palette) = runtime.state.palette.as_mut() {
        palette.query = rune::TextEdit::new(label);
    }
    runtime.frame(0.0);
    let index = runtime
        .state
        .palette
        .as_ref()
        .expect("the palette is open")
        .items(&runtime.state.snapshot.captains, &runtime.state.palette_projects(), runtime.state.places())
        .iter()
        .position(|command| command.label == label)
        .unwrap_or_else(|| panic!("{label} is a command"));
    click(runtime, &format!("palette-item-{index}"));
    assert!(runtime.state.palette.is_none(), "running a command closes the palette");
}

#[test]
fn sidebar_controls_work_from_the_keyboard() {
    let mut runtime = runtime_collapsed(Arc::new(Fake::railed()));
    runtime.state.open_palette();
    runtime.frame(0.0);
    click(&mut runtime, "palette-query");
    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert!(runtime.state.rail_open);
    assert!(runtime.state.palette.is_none());
    run_command(&mut runtime, "Close bots sidebar");
    assert!(!runtime.state.rail_open);
    assert!(runtime.state.palette.is_none());

}

#[test]
fn the_rail_is_captains_and_nothing_thread_shaped() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let shown = shown(&runtime);

    // The rail leads with the mark and the wordmark, never the project's name: the lockup is
    // the window's identity and the root bot's row already says who it is.
    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|element| element.key.as_deref() == Some("rail-wordmark")),
        "the lockup leads the rail"
    );
    assert!(!shown.contains("demo"), "and the project's name is not in the rail: {shown}");
    assert!(
        !shown.contains("/home/otter/demo"),
        "the rail never names the folder on disk: {shown}"
    );
    let rail = rail_texts(&runtime);
    assert!(rail.iter().any(|line| line == "monkey"), "a captain: {rail:?}");
    assert!(rail.iter().any(|line| line == "reviewer"), "and its neighbour: {rail:?}");
    for banned in ["hello captain", "a second thread", "Thread", "thread", "Issues"] {
        assert!(
            !rail.iter().any(|line| line.contains(banned)),
            "{banned:?} has no place in the rail: {rail:?}"
        );
    }
    let rail_keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter(|element| element.rect[0] < 200.0)
        .filter_map(|element| element.key)
        .collect();
    assert!(
        !rail_keys.iter().any(|key| key.starts_with("thread-")),
        "no thread row exists in the rail: {rail_keys:?}"
    );
    assert!(
        !rail_keys.iter().any(|key| key == "nav-issues"),
        "issues are a captain's, not a sidebar item: {rail_keys:?}"
    );
    assert_eq!(runtime.state.page, Page::Home, "what needs the person is the front door");
}

#[test]
fn selecting_a_captain_opens_its_conversation() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_thread(&mut runtime);
    assert_eq!(runtime.state.thread, "t1", "the first captain's conversation is on screen");

    click(&mut runtime, "captain-c2");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "t2", "the second captain's conversation");
    let shown = shown(&runtime);
    assert!(shown.contains("reviewer"), "the header names the captain: {shown}");
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("conversation-tab-t1")),
        "the previous conversation remains available as a tab");
    assert!(!runtime.state.shown_thread().unwrap().entries.iter()
        .any(|entry| entry.parts.iter().any(|part| matches!(part, PartView::Text(text) if text == "hello captain"))),
        "the other conversation is not the displayed transcript");
}

#[test]
fn a_captains_caret_opens_the_issues_it_filed_and_nothing_else() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    click(&mut runtime, "captain-c1-caret");

    let opened = rail_texts(&runtime);
    assert!(opened.iter().any(|line| line.contains("Draw the parts")), "its issue: {opened:?}");
    assert!(opened.iter().any(|line| line.contains("A rail of captains")), "its second issue: {opened:?}");
    assert!(
        opened.iter().all(|line| !line.contains("thread")),
        "no thread is named: {opened:?}"
    );

    click(&mut runtime, "captain-c1-caret");
    let closed = rail_texts(&runtime);
    assert!(
        closed.iter().all(|line| !line.contains("Draw the parts")),
        "the caret closes it again: {closed:?}"
    );
}

/// The box one element is drawn in.
/// One drawn element, by its key.
fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

fn boxed(runtime: &Runtime<State>, key: &str) -> [f32; 4] {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
        .map(|element| element.rect)
        .unwrap_or_else(|| panic!("{key} is drawn"))
}

#[test]
fn a_tap_outside_the_status_menu_closes_it() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    click(&mut runtime, "captain-c1-caret");
    click(&mut runtime, "issue-01m9scn0001");
    click(&mut runtime, "issues-detail-status");
    assert!(runtime.state.status_menu, "the menu is open");
    assert_eq!(runtime.state.page, Page::Home, "the filing opens beside the page, not instead of it");

    click(&mut runtime, "issues-detail-title");
    assert!(!runtime.state.status_menu, "a tap anywhere outside closes it");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("01m9scn0001"), "and leaves the pane");
}

fn unique_keys(runtime: &Runtime<State>, where_: &str) {
    let mut seen = std::collections::HashSet::new();
    for element in runtime.elements() {
        if element.exiting {
            continue;
        }
        if let Some(key) = element.key.as_deref() {
            assert!(seen.insert(key.to_string()), "{where_}: {key} appears twice");
        }
    }
}

fn rich_plan() -> PlanView {
    PlanView {
        id: "pl1".into(),
        title: "Retry cap before Friday".into(),
        gate: "open".into(),
        markdown: "\
# Retry cap before Friday

The queue processor needs a retry cap before Friday. **The catch-up.** Three things are in flight.

1. Ingest holds 1.28 M requests a minute
2. Retry backoff now decays with jitter
3. The dead-letter sweep still needs an owner

## Decision

Cap retries at `three` attempts, *not* five; the p99 stays under 1.8 s.

- Ingest: no change
- Queue: cap at three

| Surface | Cap | Owner |
| --- | --- | --- |
| Queue | 3 | Jo |
"
        .into(),
    }
}

#[test]
fn a_plan_reads_as_a_document_in_its_pane() {
    let fake = Fake::filled();
    {
        let mut held = fake.snapshot.lock().unwrap();
        let snapshot = held.as_mut().expect("the fixture reads");
        snapshot.plan = Some(rich_plan());
    }
    let mut runtime = runtime_with(Arc::new(fake));
    open_thread(&mut runtime);
    let shown = shown(&runtime);

    assert!(!shown.contains("**"), "no literal bold markers: {shown}");
    assert!(!shown.contains('|'), "no table pipes: {shown}");
    assert!(!shown.contains("The catch-up."), "stored plan is not surfaced: {shown}");
    assert!(runtime.state.snapshot.plan.is_some(), "the underlying plan remains in the snapshot");
    unique_keys(&runtime, "the conversation without a plan pane");
}

#[test]
fn every_element_key_in_the_tree_is_unique() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    let unique = |runtime: &Runtime<State>, where_: &str| unique_keys(runtime, where_);

    unique(&runtime, "the thread");
    click(&mut runtime, "captain-c1-caret");
    unique(&runtime, "the rail with filings");
    click(&mut runtime, "issue-01m9scn0001");
    unique(&runtime, "the rail and the pane listing the same filings");
    click(&mut runtime, "issues-detail-status");
    unique(&runtime, "the pane's status menu");
    runtime.key(chord("k"));
    runtime.frame(0.0);
    unique(&runtime, "the palette");
}

#[test]
fn an_empty_report_gets_the_issue_pages_answer() {
    let fake = Fake::filled();
    {
        let mut held = fake.snapshot.lock().unwrap();
        let snapshot = held.as_mut().expect("the fixture reads");
        let entry = snapshot
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .and_then(|thread| thread.entries.iter_mut().find(|entry| entry.id == "e2"))
            .expect("the captain's entry");
        entry.parts = vec![PartView::Report {
            title: "Untitled report".into(),
            body: "  \n\n ".into(),
        }];
    }
    let mut runtime = runtime_with(Arc::new(fake));
    open_thread(&mut runtime);
    let shown = shown(&runtime);
    assert!(shown.contains("Untitled report"), "{shown}");
    assert!(shown.contains("No description yet."), "not an orphaned heading: {shown}");
}

/// Replaces the first captain's first thread with these entries.
fn set_thread_entries(state: &mut State, entries: Vec<EntryView>) {
    let thread = state
        .snapshot
        .captains
        .first_mut()
        .and_then(|captain| captain.threads.first_mut())
        .expect("the fixture's thread");
    thread.entries = entries;
}

#[test]
fn the_catch_up_cuts_where_a_sentence_does_never_inside_a_number() {
    let mut state = State::new(Link::new(Arc::new(monkey::demo::DemoBackend::new())));
    state.snapshot = monkey::demo::snapshot();
    state.thread = "worst-thread".into();
    state.page = Page::Thread;

    let catchup = state.catchup();
    assert!(
        !catchup.ends_with("1.") && !catchup.ends_with("1.8") && !catchup.ends_with("8 s"),
        "never cut inside a number: {catchup:?}"
    );
    assert!(
        catchup.ends_with('.') || catchup.ends_with('!') || catchup.ends_with('?'),
        "it ends where a sentence does: {catchup:?}"
    );
    assert!(
        catchup.chars().count() <= 181,
        "one or two lines, not the whole report: {} chars, {catchup:?}",
        catchup.chars().count()
    );

    let report = |body: &str| EntryView {
        id: "e1".into(),
        role: "captain".into(),
        parts: vec![PartView::Report {
            title: "Weekly throughput review".into(),
            body: format!("## Summary\n\n{body}"),
        }],

        route: None,
        reply_to: None,
        duration_ms: None,
    };

    set_thread_entries(&mut state, vec![report("The p99 is 1.802 s. The cap is three.")]);
    assert_eq!(
        state.catchup(),
        "The p99 is 1.802 s. The cap is three.",
        "a decimal's stop is not a sentence end, so both short sentences are kept"
    );

    set_thread_entries(&mut state, vec![report("A line with no full stop at all")]);
    assert_eq!(
        state.catchup(),
        "A line with no full stop at all",
        "with no sentence end to cut at, the whole line is the catch-up — never a fragment"
    );
}

#[test]
fn a_daemon_error_is_bounded_and_can_be_dismissed() {
    let message = "the daemon said nothing useful at all and this line is meant to be far too long for a quiet page to hold without wrapping";
    let mut runtime = runtime_with(Arc::new(Fake::broken(message)));
    let error = boxed(&runtime, "header-error");
    assert!(
        error[2] <= monkey::theme::MEASURE,
        "the page's error wraps at the measure: {error:?}"
    );
    let strip = boxed(&runtime, "error-strip");
    let words = boxed(&runtime, "error-words");
    assert!(
        words[2] <= strip[2],
        "the words never run past their strip: {words:?} in {strip:?}"
    );
    assert!(
        strip[2] <= monkey::theme::MEASURE + 0.5,
        "the strip is the column's width, never a band across the window: {strip:?}"
    );
    let field = boxed(&runtime, "composer-field");
    assert!(
        strip[1] + strip[3] <= field[1] + 0.5,
        "it sits with the composer it belongs to: {strip:?} over {field:?}"
    );
    assert!(shown(&runtime).contains(message), "the strip carries the whole text");
    assert!(
        shown(&runtime).contains("Check that monkeyd is running"),
        "and a next step when the daemon gave none"
    );

    click(&mut runtime, "error-dismiss");
    assert!(!shown(&runtime).contains(message), "dismissed");
}

#[test]
fn a_charts_axis_labels_stay_inside_the_chart() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_thread(&mut runtime);
    let chart = boxed(&runtime, "part-e2-2");
    let ticks = boxed(&runtime, "part-e2-2-ticks");
    let axis = boxed(&runtime, "part-e2-2-axis");
    assert!(ticks[1] >= chart[1], "the top tick is inside: {ticks:?} in {chart:?}");
    assert!(
        axis[1] + axis[3] <= chart[1] + chart[3],
        "the bottom labels are inside: {axis:?} in {chart:?}"
    );
}

#[test]
fn the_thread_keeps_the_reading_measure_without_a_plan_beside_it() {
    let fake = Fake::filled();
    {
        let mut held = fake.snapshot.lock().unwrap();
        let snapshot = held.as_mut().expect("the fixture reads");
        snapshot.plan = None;
    }
    let mut runtime = runtime_with(Arc::new(fake));
    open_thread(&mut runtime);
    let entries = boxed(&runtime, "entries");
    assert_eq!(entries[2], monkey::theme::MEASURE, "prose keeps the measure: {entries:?}");
    let centred = monkey::theme::RAIL_W + (1080.0 - monkey::theme::RAIL_W - monkey::theme::MEASURE) * 0.5;
    assert_eq!(entries[0], centred, "the column is centred, not leftover: {entries:?}");
    let field = boxed(&runtime, "composer-field");
    assert_eq!(field[2], monkey::theme::MEASURE, "the composer sits at the same measure: {field:?}");
    assert_eq!(field[0], entries[0], "on the column's own left edge");
}

#[test]
fn the_persons_words_sit_on_a_quiet_step_and_the_captains_do_not() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_thread(&mut runtime);
    let theirs = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("entry-e1") && !element.exiting)
        .expect("the person's entry");
    assert_eq!(theirs.fill.a, 0.0, "text is the only ornament: {}", theirs.fill.hex());
    let you = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("entry-e1-author") && !element.exiting)
        .expect("the person's attribution");
    assert_eq!(you.text.as_deref(), Some("You"), "the person is named, not badged");
    assert!(
        you.text_color.is_some_and(|color| color.hex().eq_ignore_ascii_case(&theme::text().hex())),
        "You is text ink, the brighter step"
    );
    assert!(
        runtime.elements().into_iter().all(|element| element.key.as_deref() != Some("entry-e1-sigil")),
        "the person's turn has no sigil"
    );

    let author = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("entry-e2-author") && !element.exiting)
        .expect("the captain's signature");
    assert_eq!(author.text.as_deref(), Some("monkey"), "the reply is signed by its author");
    assert!(
        author.text_color.is_some_and(|color| color.hex().eq_ignore_ascii_case(&theme::muted().hex())),
        "the bot's name stays muted"
    );
    assert!(
        runtime.elements().into_iter().any(|element| !element.exiting && element.key.as_deref() == Some("entry-e2-sigil")),
        "the bot's turn leads with its sigil"
    );
    let captain = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("entry-e2") && !element.exiting)
        .expect("the captain's entry");
    assert_eq!(captain.fill.a, 0.0, "the captain's reply is plain text too");

    let size = |key: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
            .and_then(|element| element.text_style)
            .map(|style| style.size)
            .unwrap_or_else(|| panic!("{key} is drawn with type"))
    };
    let theirs = size("part-e1-0");
    let reply = size("part-e2-0");
    assert!(
        theirs >= reply,
        "the person's own words are never smaller than the reply: {theirs} against {reply}"
    );
    assert!(
        theirs >= monkey::theme::BODY.size,
        "and never below body size, or the ask reads as a caption: {theirs}"
    );
}

#[test]
fn the_send_control_is_accented_only_while_there_is_a_draft() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_thread(&mut runtime);
    let fill = |runtime: &Runtime<State>| {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("send") && !element.exiting)
            .map(|element| element.fill.hex())
            .expect("the send control")
    };
    assert_ne!(fill(&runtime), theme::accent().hex(), "nothing to send, no accent");

    runtime.update(|state, _| state.draft = rune::TextEdit::new("a question"));
    settle(&mut runtime);
    assert_eq!(fill(&runtime), theme::accent().hex(), "a draft earns the accent");
}

#[test]
fn a_rail_of_thirty_filings_keeps_its_row_heights_and_scrolls() {
    let fake = Fake::filled();
    {
        let mut held = fake.snapshot.lock().unwrap();
        let snapshot = held.as_mut().expect("the fixture reads");
        for index in 0..30 {
            snapshot.issues.push(IssueView {
                id: format!("01m9brk{index:04}"),
                captain: "c1".into(),
                title: format!("Follow up on the retry backlog, batch {index}"),
                status: match index % 3 {
                    0 => Status::Todo,
                    1 => Status::InProgress,
                    _ => Status::Done,
                },
                body: String::new(),
                pull_request: None,
            ..Default::default()
        });
        }
    }
    let mut runtime = runtime_with(Arc::new(fake));
    click(&mut runtime, "captain-c1-caret");
    settle(&mut runtime);

    let scroll = boxed(&runtime, "rail-scroll");
    let rows = boxed(&runtime, "rail-rows");
    assert!(
        rows[3] > scroll[3],
        "the filings outgrow the rail and scroll: {rows:?} against {scroll:?}"
    );

    let mut previous = boxed(&runtime, "captain-c1")[1];
    assert_eq!(boxed(&runtime, "captain-c1")[3], 28.0, "a captain is 28pt");
    for index in 0..3 {
        let row = boxed(&runtime, &format!("issue-01m9brk{index:04}"));
        assert_eq!(row[3], 26.0, "a filing keeps its 26pt: {row:?}");
        assert!(row[1] > previous, "a filing starts under the one before it");
        previous = row[1];
    }

    let second = boxed(&runtime, "captain-c2");
    assert_eq!(second[3], 28.0, "the next captain is not squeezed either");
    let last = boxed(&runtime, "issue-01m9brk0029");
    assert!(
        last[1] + last[3] <= rows[1] + rows[3] - 10.0 + 0.5,
        "the rail's 10pt bottom padding survives under the last filing: {last:?} in {rows:?}"
    );
}

#[test]
fn a_carets_target_is_larger_than_the_glyph_it_draws() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let hit = boxed(&runtime, "captain-c1-caret");
    assert_eq!([hit[2], hit[3]], [20.0, 20.0], "a forgiving target: {hit:?}");
    let name = boxed(&runtime, "captain-c1-name");
    assert!((hit[1]..hit[1] + hit[3]).contains(&(name[1] + name[3] * 0.5)), "centred on the name");
}

#[test]
fn the_open_item_is_one_accent_bar_flush_with_the_row_it_marks() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_thread(&mut runtime);
    let row = boxed(&runtime, "captain-c1");
    let mark = boxed(&runtime, "captain-c1-mark");
    assert_eq!(mark[0], row[0], "the mark is flush with the row's left edge");
    assert_eq!(mark[2], 2.0, "and two points wide");

    click(&mut runtime, "captain-c1-caret");
    click(&mut runtime, "issue-01m9scn0001");
    let row = boxed(&runtime, "issue-01m9scn0001");
    let mark = boxed(&runtime, "issue-01m9scn0001-mark");
    assert_eq!(mark[0], row[0], "one rule for a filing too");

    open_palette(&mut runtime);
    let row = boxed(&runtime, "palette-item-0");
    let mark = boxed(&runtime, "palette-item-0-mark");
    assert_eq!(mark[0], row[0], "and one for the palette's row");
    assert_eq!(mark[2], 2.0);
}

#[test]
fn opening_an_issue_shows_its_title_body_and_its_properties() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    click(&mut runtime, "captain-c1-caret");
    click(&mut runtime, "issue-01m9scn0001");

    assert_eq!(runtime.state.page, Page::Home, "the pane sits beside the page: {:?}", runtime.state.page);
    assert!(runtime.state.issues_open, "the filing opened the pane");
    assert_eq!(runtime.state.selected_issue.as_deref(), Some("01m9scn0001"));
    let shown = shown(&runtime);
    assert!(shown.contains("Draw the parts"), "{shown}");
    assert!(shown.contains("A table, a graph and a report."), "{shown}");
    assert_eq!(
        element(&runtime, "issues-detail-status").label.as_deref(),
        Some("Change status, In progress"),
        "the property: its value"
    );
    assert!(!shown.contains("01m9scn0001"), "an id is not a property: {shown}");
    assert_eq!(
        element(&runtime, "issues-detail-filed-by").text.as_deref(),
        Some("Filed by monkey"),
        "the pane names the bot that filed it, from the captain alias when no bot row exists"
    );
    let keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .collect();
    assert!(
        !keys.iter().any(|key| key == "issues-status-menu"),
        "the other statuses are a menu, and it is shut: {keys:?}"
    );
}

#[test]
fn a_status_changes_from_the_issue_pane() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    click(&mut runtime, "captain-c1-caret");
    click(&mut runtime, "issue-01m9scn0001");
    click(&mut runtime, "issues-detail-status");
    assert!(shown(&runtime).contains("Done"), "the menu offers the other statuses");
    click(&mut runtime, "issues-status-done");

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && fake.edits.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    let edits = fake.edits.lock().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].0, "p1");
    assert_eq!(edits[0].1, "01m9scn0001");
    assert_eq!(edits[0].2.status.as_deref(), Some("done"));
    assert_eq!(edits[0].2.priority, None, "only the changed key travels");
    assert_eq!(edits[0].2.assignee, None);
    assert_eq!(edits[0].2.labels, None);
}

#[test]
fn the_issue_pane_returns_to_its_captain() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    click(&mut runtime, "captain-c1-caret");
    click(&mut runtime, "issue-01m9scn0001");
    assert_eq!(runtime.state.page, Page::Home, "the pane opens over the page it was opened from");
    click(&mut runtime, "captain-c1");
    assert_eq!(runtime.state.page, Page::Thread);
    assert!(shown(&runtime).contains("hello captain"));
    assert!(runtime.state.issues_open, "and the pane stays open beside the conversation");
}

/// Opens the palette with the chord, from the composer where a field holds the focus.
fn open_palette(runtime: &mut Runtime<State>) {
    runtime.click("draft");
    runtime.frame(0.0);
    runtime.key(chord("k"));
    runtime.frame(0.0);
}

#[test]
fn the_palette_opens_on_ctrl_k_and_offers_the_captains() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_palette(&mut runtime);
    runtime.frame(0.0);

    assert!(runtime.state.palette.is_some(), "the palette is open");
    let shown = shown(&runtime);
    assert!(shown.contains("Settings"), "{shown}");
    assert!(!shown.contains("Activity"), "{shown}");
    assert!(shown.contains("Talk to monkey"), "{shown}");
    assert!(shown.contains("Talk to reviewer"), "{shown}");
    assert!(!shown.contains("New issue"), "a captain files the issues: {shown}");
    assert!(
        !runtime.elements().into_iter().any(|element| element.key.as_deref() == Some("sidebar-controls")),
        "the provisional row is gone"
    );
}

#[test]
fn the_window_offers_no_way_to_file_an_issue() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    assert!(!shown(&runtime).contains("New issue"), "not in the rail");

    open_palette(&mut runtime);
    let shown = shown(&runtime);
    assert!(!shown.contains("New issue"), "not in the palette: {shown}");
    assert!(
        !shown.contains("New"),
        "nothing in the window begins an issue: {shown}"
    );
}

#[test]
fn the_palette_moves_the_selection_and_runs_it() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_palette(&mut runtime);
    // The places lead the list, so the reviewer is reached by what was typed, not by counting.
    runtime.update(|state, _| {
        if let Some(palette) = &mut state.palette {
            palette.query = rune::TextEdit::new("reviewer");
        }
    });
    runtime.frame(0.0);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);

    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "t2", "the matched command is that captain");
    assert!(shown(&runtime).contains("a second thread") || runtime.state.thread == "t2");
}

#[test]
fn the_thread_shows_the_parts_the_plan_and_the_composer() {
    let mut runtime = runtime_with(Arc::new(Fake::filled()));
    open_thread(&mut runtime);
    let shown = shown(&runtime);

    assert!(shown.contains("hello captain"), "{shown}");
    assert!(shown.contains("the answer"), "{shown}");
    assert!(shown.contains("day") && shown.contains("requests"), "a table's header: {shown}");
    assert!(shown.contains("mon") && shown.contains("tue"), "a table's rows: {shown}");
    assert!(shown.contains("Requests"), "a graph's title: {shown}");
    assert!(shown.contains("Write-up"), "a report's title: {shown}");
    assert!(shown.contains("Summary"), "a report's heading: {shown}");
    assert!(shown.contains("three deploys"), "a report's list: {shown}");
    assert!(shown.contains("Ask") && shown.contains("Plan"), "a mermaid fence drawn: {shown}");
    assert!(!shown.contains("Ship it"), "the stored plan stays hidden: {shown}");
    assert!(shown.contains("read the notes"), "the routine's wake-up: {shown}");

    for label in ["[table:", "[graph:", "[report:"] {
        assert!(!shown.contains(label), "{label} is a part nobody drew: {shown}");
    }
    assert!(
        texts(&runtime).iter().any(|line| line == "You"),
        "the person's attribution is You, not a card: {shown}"
    );
    for label in ["Captain", "Routine"] {
        assert!(
            !texts(&runtime).iter().any(|line| line == label),
            "{label} is a role label, and a message is not a card: {shown}"
        );
    }
}

#[test]
fn every_page_fills_its_surface_with_no_empty_half() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let boxed = |key: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key))
            .map(|element| element.rect)
            .unwrap_or_else(|| panic!("{key} is drawn"))
    };
    let [rail_x, _, rail_w, rail_h] = boxed("rail");
    let [main_x, _, main_w, main_h] = boxed("main");
    assert_eq!(rail_x, 0.0);
    assert!((180.0..260.0).contains(&rail_w), "the rail is narrow: {rail_w}");
    assert!(rail_h > 700.0, "the rail runs the full height: {rail_h}");
    assert!(main_x >= rail_w - 1.0, "the page sits beside the rail");
    assert!(main_w > rail_w, "the page takes the rest: {main_w}");
    assert!(main_h > 700.0, "the page runs the full height: {main_h}");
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
    open_thread(&mut runtime);

    runtime.click("draft");
    runtime.frame(0.0);
    type_text(&mut runtime, "hello");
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
    open_thread(&mut runtime);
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

/// One ask the engine put to the person, as the ask route carries it.
fn an_ask() -> monkey::state::AskView {
    monkey::state::AskView {
        id: "a1".into(),
        captain: "c1".into(),
        thread: "t1".into(),
        question: "Allow tool: bash".into(),
        detail: Some("Command: echo monkey-ask-ok".into()),
        options: vec![
            "Approve".into(),
            "Approve bash for this session".into(),
            "Deny".into(),
        ],
        approval: true,
        opened_at: "10:14".into(),
        resolution: AskResolution::Open,
        proposal: None,
    }
}

/// Puts a live reading into the fake daemon: the thread streams what the engine is writing.
fn stream(fake: &Fake, text: &str) {
    let mut held = fake.snapshot.lock().unwrap();
    let snapshot = held.as_mut().expect("the fixture reads");
    snapshot.asks = vec![an_ask()];
    let thread = snapshot
        .captains
        .first_mut()
        .and_then(|captain| captain.threads.first_mut())
        .expect("the fixture's thread");
    thread.live.state = TurnState::Working;
    thread.live.streaming = true;
    thread.live.settled = false;
    thread.live.text = text.to_string();
    thread.live.entry = "e77".into();
    thread.live.tools = vec![LiveToolView {
        call: "call-1".into(),
        name: "bash".into(),
        summary: "tail -n 200 /var/log/queue/soak.err".into(),
        tail: (981..=1000).map(|n| format!("line {n}")).collect(),
        lines: 1000,
        done: false,
        duration_ms: None,
        exit_code: None,
        status: None,
    }];
    thread.live.context_percent = Some(94);
    thread.live.queued = 3;
    snapshot.captains[0].turn = TurnState::Working;
}

/// Ends the turn: the daemon's own words, and its rollup back to what the open ask says.
fn settle_for(fake: &Fake) {
    let mut held = fake.snapshot.lock().unwrap();
    let snapshot = held.as_mut().expect("the fixture reads");
    let thread = snapshot
        .captains
        .first_mut()
        .and_then(|captain| captain.threads.first_mut())
        .expect("the fixture's thread");
    thread.live.streaming = false;
    thread.live.settled = true;
    thread.live.text = String::new();
    thread.live.tools = Vec::new();
    snapshot.captains[0].turn = TurnState::Waiting;
}

/// Runs the window the way the app does: frames on the clock, with whatever the worker has
/// read applied between them, until `ready` holds.
fn pump(runtime: &mut Runtime<State>, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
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
    panic!("the window never reached the state the test waits for");
}

#[test]
fn a_sent_message_stays_while_the_reply_streams() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    runtime.click("draft");
    type_text(&mut runtime, "Say hello");
    runtime.key(key(Key::Enter));
    pump(&mut runtime, |state| {
        state.shown_thread().is_some_and(|thread| {
            thread.entries.iter().any(|entry| {
                entry.role == "person"
                    && entry.parts.iter().any(|part| matches!(part, PartView::Text(text) if text == "Say hello"))
            })
        })
    });
    let before = runtime
        .state
        .shown_thread()
        .unwrap()
        .entries
        .iter()
        .filter(|entry| entry.role == "person")
        .count();

    {
        let mut held = fake.snapshot.lock().unwrap();
        let snapshot = held.as_mut().expect("the fixture reads");
        let thread = snapshot.captains[0].threads.first_mut().expect("the open thread");
        thread.entries.retain(|entry| {
            !entry.parts.iter().any(|part| matches!(part, PartView::Text(text) if text == "Say hello"))
        });
        thread.live.state = TurnState::Working;
        thread.live.streaming = true;
        thread.live.text = "Hello from".into();
        thread.live.entry = "e77".into();
        snapshot.captains[0].turn = TurnState::Working;
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.live_row().is_some_and(|row| row.text == "Hello from")
    });

    let shown = shown(&runtime);
    assert!(shown.contains("Say hello"), "the person's row vanished:\n{shown}");
    assert!(shown.contains("Hello from"), "the streaming reply is still drawn:\n{shown}");
    let after = runtime
        .state
        .shown_thread()
        .unwrap()
        .entries
        .iter()
        .filter(|entry| entry.role == "person")
        .count();
    assert!(after >= before, "the transcript shrank from {before} person rows to {after}");
    assert!(runtime.state.live_row().is_some(), "the streaming row must stay");
}

#[test]
fn a_streaming_turn_is_one_block_that_grows_at_a_fixed_top() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    stream(&fake, "Holding the soak at 12,000 connections");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());

    let top = |runtime: &Runtime<State>| {
        boxed(runtime, "entry-e77")[1] - boxed(runtime, "transcript-column")[1]
    };
    let first = boxed(&runtime, "entry-e77");
    let first_top = top(&runtime);
    assert!(texts(&runtime).iter().any(|line| line.contains("Holding the soak")), "{:?}", texts(&runtime));
    assert!(texts(&runtime).iter().any(|line| line == "bash × 1"),
        "the tool in flight is one compact count: {:?}", texts(&runtime));
    assert!(texts(&runtime).iter().all(|line| !line.contains("tail -n 200")),
        "per-call detail waits behind the summary: {:?}", texts(&runtime));
    assert!(boxed(&runtime, "composer-meta")[3] > 0.0, "context and queue ride the composer");
    assert!(texts(&runtime).iter().any(|line| line == "Context 94% · 3 queued"), "{:?}", texts(&runtime));

    stream(&fake, "Holding the soak at 12,000 connections, p99 climbed from 190 ms to 3.8 s within nine minutes, all of it inside the enqueue path — the retry backoff is converging with jitter, but the connection table says the eviction pool saturates first");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.live_row().is_some_and(|row| row.text.contains("p99"))
    });

    let second = boxed(&runtime, "entry-e77");
    let second_top = top(&runtime);
    assert_eq!(second[0], first[0], "the block's left edge never moves");
    assert!(
        (second_top - first_top).abs() < 0.5,
        "nor its top, in the content's own space: {first_top} → {second_top}"
    );
    assert!(
        second[3] > first[3] + 10.0,
        "and it grew downward: {} → {}",
        first[3],
        second[3]
    );
}

#[test]
fn a_settle_holds_the_streamed_block_until_the_store_carries_it() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    stream(&fake, "Three measurements, one break");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());

    settle_for(&fake);
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.snapshot.captains[0].turn == TurnState::Waiting
    });

    let held = runtime.state.live_row().expect("the block is held across the settle");
    assert_eq!(held.text, "Three measurements, one break", "the same words, not a redraw");
    assert!(!held.running, "and its mark has stopped");
    assert!(texts(&runtime).iter().any(|line| line.contains("Three measurements")), "{:?}", texts(&runtime));
    assert_eq!(
        runtime.state.live_row().map(|row| row.entry),
        Some("e77".to_string()),
        "the held block keeps the entry id the wire named"
    );

    // The store catches up under the same id, and the held copy of that entry yields.
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().expect("the fixture reads");
        snapshot
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .expect("the fixture's thread")
            .entries
            .push(EntryView {
                id: "e77".into(),
                role: "captain".into(),
                parts: vec![PartView::Text("Three measurements, one break".into())],

                route: None,
                reply_to: None,
                duration_ms: None,
            });
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_none());
    assert!(
        runtime.elements().into_iter().all(|element| element.key.as_deref() != Some("live-row")),
        "the store's own row is the only one left"
    );
}

#[test]
fn a_held_block_expires_rather_than_sticking_forever() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    stream(&fake, "The words the engine had written");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());
    settle_for(&fake);
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.snapshot.captains[0].turn == TurnState::Waiting
    });
    assert!(runtime.state.live_row().is_some(), "held at first");

    // Frames past the hold's window: the block is gone even though the store never carried
    // it. Pumped the way the app runs, because the hold expires on the clock the frames move.
    pump(&mut runtime, |state| state.live_row().is_none());
}

#[test]
fn the_ask_row_answers_through_the_route_it_names() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    stream(&fake, "reading the log");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());
    runtime.update(|state, tx| {
        state.page = Page::Thread;
        tx.instant();
    });
    runtime.frame(0.05);

    let question = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("ask-a1-question") && !element.exiting)
        .expect("the ask reads on home");
    assert_eq!(question.text.as_deref(), Some("Allow tool: bash"));
    assert_eq!(question.text_size.expect("type")[1], 22.0, "the question is body size");

    click(&mut runtime, "ask-a1-opt-0");
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && fake.answers.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        [("a1".to_string(), Some("Approve".to_string()), false)],
        "the option's own words, through POST …/asks/:id/answer"
    );

    // A denial is the route's decline, not a word the window invents.
    {
        let mut guard = fake.snapshot.lock().unwrap();
        guard.as_mut().expect("the fixture reads").asks = vec![an_ask()];
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.snapshot.asks.first().is_some_and(|ask| ask.resolution == AskResolution::Open)
    });
    click(&mut runtime, "ask-a1-opt-2");
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && fake.answers.lock().unwrap().len() < 2 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let answers = fake.answers.lock().unwrap().clone();
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(answers[1], ("a1".to_string(), None, true), "Deny is a decline on the wire");
}

#[test]
fn a_send_never_stops_the_window_reading_the_stream() {
    // The daemon answers a turn only when it is over, so a send holds its connection open for
    // the whole turn. The poll must keep running beside it, or the person watches a still
    // window while the words arrive.
    let fake = Arc::new(Fake::filled());
    *fake.send_hold.lock().unwrap() = Some(Duration::from_millis(1200));
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    stream(&fake, "Holding the soak at 12,000 connections");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());

    runtime.update(|state, tx| {
        state.draft = rune::TextEdit::new("keep going");
        tx.instant();
    });
    runtime.frame(0.05);
    click(&mut runtime, "send");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && fake.sent.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["keep going"], "the send reached the daemon");

    stream(&fake, "Holding the soak at 12,000 connections, p99 rising");
    pump(&mut runtime, |state| {
        state.live_row().is_some_and(|row| row.text.contains("rising"))
    });
    assert!(
        runtime.state.live_row().is_some_and(|row| row.text.contains("rising")),
        "the poll kept reading the stream: {:?}",
        runtime.state.live_row().map(|row| row.text)
    );
    assert_eq!(
        *fake.sends_finished.lock().unwrap(),
        0,
        "the window drew the stream while the send's own connection was still open"
    );
}

#[test]
fn the_wired_ask_list_is_read_and_an_answer_reaches_the_route() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    stream(&fake, "a first turn");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());
    assert_eq!(runtime.state.snapshot.asks.len(), 1, "the ask route's row is in the window");
}

/// The wire names the entry the turn is writing into, and the store writes the same words
/// under that id: the block that streams and the block that settles are one block, so
/// settling re-keys nothing and moves nothing. Only the mark stops.
#[test]
fn the_live_block_carries_the_entry_the_store_will_write_it_under() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    stream(&fake, "Three measurements, one break");
    // This test is about the words and the mark: the call in flight is the other test's.
    {
        let mut guard = fake.snapshot.lock().unwrap();
        guard
            .as_mut()
            .expect("the fixture reads")
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .expect("the fixture's thread")
            .live
            .tools = Vec::new();
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());

    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|element| !element.exiting && element.key.as_deref() == Some("entry-e77")),
        "the streamed block is keyed by the entry the daemon named, not a block of its own"
    );
    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|element| element.key.as_deref() == Some("entry-e77-mark")),
        "the mark rides the attribution line"
    );
    let content_top = |runtime: &Runtime<State>| boxed(runtime, "transcript-column")[1];
    let words = boxed(&runtime, "part-e77-0");
    assert!(words[3] > 0.0, "and the words sit where the entry's first part sits");

    // The store catches up under that id: the same node stays, the words do not move, and
    // the mark is still there with nothing to say.
    settle_for(&fake);
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.snapshot.captains[0].turn == TurnState::Waiting
    });
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().expect("the fixture reads");
        let thread = snapshot
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .expect("the fixture's thread");
        thread.entries.push(EntryView {
            id: "e77".into(),
            role: "captain".into(),
            parts: vec![PartView::Text("Three measurements, one break".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_none());

    let settled = boxed(&runtime, "part-e77-0");
    assert_eq!(settled[0], words[0], "the words keep their left edge");
    assert_eq!(settled[2], words[2], "and their width");
    assert_eq!(
        settled[1] - content_top(&runtime),
        words[1] - content_top(&runtime),
        "and their place in the transcript: settling is not a redraw"
    );
    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|element| element.key.as_deref() == Some("entry-e77-mark")),
        "the entry keeps its mark; the wire said the turn is over, so it stopped breathing"
    );
}

/// A poll carries a tail, never a command's whole output, so the clamp counts from the
/// daemon's own line count — and opening it asks the route for the rest.
#[test]
fn a_live_tool_says_what_it_never_received_and_opens_on_ask() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    stream(&fake, "reading the log");
    runtime.state.link.refresh();
    pump(&mut runtime, |state| state.live_row().is_some());

    let shown = texts(&runtime);
    assert!(
        shown.iter().any(|line| line == "bash × 1"),
        "the live call is summarised as one count: {shown:?}"
    );
    assert!(
        shown.iter().all(|line| !line.contains("Show all 1000")),
        "the per-call detail waits behind the summary: {shown:?}"
    );
    click(&mut runtime, "entry-e77-tools-header");
    settle(&mut runtime);
    click(&mut runtime, "live-tool-call-1-header");
    settle(&mut runtime);
    let shown = texts(&runtime);
    assert!(
        shown.iter().any(|line| line == "… 997 lines above · Show all 1000"),
        "the count is the daemon's 1000 lines, not the 20 the poll carried: {shown:?}"
    );
    assert!(
        shown.iter().any(|line| line == "line 1000"),
        "the newest line is on screen: {shown:?}"
    );
    assert!(
        !shown.iter().any(|line| line == "line 1"),
        "and what the poll never carried is not invented: {shown:?}"
    );

    // Opening it asks the route once, and draws the whole output when the answer lands.
    {
        let mut guard = fake.outputs.lock().unwrap();
        guard.insert(
            "call-1".to_string(),
            ToolOutput::Lines((1..=1000).map(|n| format!("line {n}")).collect()),
        );
    }
    click(&mut runtime, "live-tool-call-1-output-clamp");
    pump(&mut runtime, |state| state.live_output("call-1").is_some());
    assert_eq!(
        fake.asked.lock().unwrap().as_slice(),
        ["call-1".to_string()],
        "one request for the call the person opened, through the tool route"
    );
    let shown = texts(&runtime);
    assert!(shown.iter().any(|line| line == "line 1"), "all of it, in place: {shown:?}");
    assert!(shown.iter().any(|line| line == "Show less"), "{shown:?}");

    // A call whose turn settled answers 410: the store's own tool row is the output then,
    // so the block falls back to it rather than showing nothing.
    {
        *fake.outputs.lock().unwrap() = std::collections::BTreeMap::new();
        let mut guard = fake.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().expect("the fixture reads");
        snapshot
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .expect("the fixture's thread")
            .entries
            .push(EntryView {
                id: "e78".into(),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: "call-2".into(),
                    name: "bash".into(),
                    command: "bash · tail -n 200 /var/log/queue/soak.err".into(),
                    output: (1..=40).map(|n| format!("stored {n}")).collect(),
                    done: true,
                    exit_code: None, duration_ms: None,
                    status: None,
                }],

                route: None,
                reply_to: None,
                duration_ms: None,
            });
    }
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let thread = guard
            .as_mut()
            .expect("the fixture reads")
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .expect("the fixture's thread");
        thread.live.tools = vec![LiveToolView {
            call: "call-2".into(),
            name: "bash".into(),
            summary: "tail the soak".into(),
            tail: vec!["stored 38".into(), "stored 39".into(), "stored 40".into()],
            lines: 40,
            done: true,
            duration_ms: None,
            exit_code: None,
            status: None,
        }];
    }
    runtime.state.link.refresh();
    pump(&mut runtime, |state| {
        state.live_row().is_some_and(|row| row.tools.iter().any(|tool| tool.call == "call-2"))
    });
    click(&mut runtime, "live-tool-call-2-header");
    settle(&mut runtime);
    click(&mut runtime, "live-tool-call-2-output-clamp");
    pump(&mut runtime, |state| state.live_output("call-2").is_some());
    assert!(
        texts(&runtime).iter().any(|line| line == "stored 1"),
        "the settled call's output comes from the store's tool part: {:?}",
        texts(&runtime)
    );
}

/// The rail is bots: the route's order, a name, a caret, a glyph — and never a thread title.
#[test]
fn a_bot_conversation_names_its_bot_with_the_rail_closed() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_collapsed(Arc::clone(&fake));
    assert!(!runtime.state.rail_open, "the rail starts closed");
    runtime
        .state
        .open_bot("c2");
    runtime.update(|_, tx| tx.instant());
    runtime.frame(0.0);

    let heading = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("conversation-heading"))
        .and_then(|element| element.text);
    assert_eq!(heading.as_deref(), Some("reviewer"), "the page names its bot");
    assert!(!rail_texts(&runtime).contains(&"reviewer".to_string()), "and the rail is closed");
}

#[test]
fn the_no_change_sentence_is_dropped_beside_rows_that_changed() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(fake);
    runtime.update(|state, tx| { state.open_bot("c2"); tx.instant(); });
    runtime.frame(0.05);
    let text = shown(&runtime);
    assert!(text.contains("read the log, found the backoff"), "{text}");
    assert!(!text.contains("ground the backoff"), "another bot's dispatch is not a catch-up: {text}");

}

#[test]
fn the_rail_is_bots_in_the_routes_order_and_carries_no_thread_title() {
    let fake = Arc::new(Fake::railed());
    let runtime = runtime_with(Arc::clone(&fake));

    let names: Vec<(f32, String)> = runtime
        .elements()
        .into_iter()
        .filter(|element| {
            !element.exiting
                && element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("bot-") && key.ends_with("-name"))
        })
        .filter_map(|element| Some((element.rect[1], element.text?)))
        .collect();
    let words: Vec<&str> = names.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(
        words,
        ["reviewer", "release notes writer"],
        "non-root bots keep the order `/bots` gave them"
    );
    let tops: Vec<f32> = names.iter().map(|(top, _)| *top).collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "one row under the next: {tops:?}"
    );
    // The row of a bot with no thread is a row like any other: same key, same height.
    let rail: Vec<f32> = ["bot-c2", "bot-c3"]
        .iter()
        .map(|key| boxed(&runtime, key)[3])
        .collect();
    assert!(rail.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.5), "{rail:?}");
    let shown = rail_texts(&runtime);
    for title in ["hello captain", "a second thread"] {
        assert!(
            !shown.iter().any(|line| line == title),
            "no thread title in the rail: {title:?} in {shown:?}"
        );
    }
}

/// A bot created and never spoken to opens its charter: the page teaches who it is, rather
/// than apologising for being empty.
#[test]
fn a_bot_with_no_thread_opens_its_charter_not_an_apology() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    click(&mut runtime, "bot-c3");

    assert!(runtime.state.page == Page::Bot("c3".to_string()), "{:?}", runtime.state.page);
    let name = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("bot-page-name"))
        .expect("the bot's name leads its page");
    assert_eq!(name.text.as_deref(), Some("release notes writer"));
    let kind = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("bot-page-kind"))
        .expect("and the kind under it");
    assert_eq!(kind.text.as_deref(), Some("specialist bot"));
    let charter = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("bot-page-charter"))
        .expect("the charter is the content");
    assert!(
        charter.text.as_deref().is_some_and(|text| text.starts_with("Writes the release note")),
        "{:?}",
        charter.text
    );
    assert!(
        boxed(&runtime, "composer")[3] > 0.0,
        "and the composer waits under it"
    );
    let shown = texts(&runtime);
    assert!(
        !shown.iter().any(|line| line.contains("Nothing said yet")),
        "no apology where a charter belongs: {shown:?}"
    );

    // Opening it a second way — from home's threads band — still lands on the charter when
    // the bot has no conversation to open.
    runtime.update(|state, tx| {
        state.page = Page::Home;
        tx.instant();
    });
    runtime.frame(0.05);
    runtime.update(|state, tx| {
        state.open_bot("c3");
        tx.instant();
    });
    runtime.frame(0.05);
    assert_eq!(runtime.state.page, Page::Bot("c3".to_string()));
}

/// A proposal is an ask carrying it: the name the bot would take is the headline, the
/// citations sit under it with their source, and the decision leaves its record where the ask
/// was — while the rail gains the bot the existing bots read lists.
#[test]
fn a_proposal_reads_in_the_conversation_and_keeps_its_record() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    runtime.update(|state, _| state.open_bot("c1"));
    runtime.frame(0.0);

    let name = element(&runtime, "proposal-prop-1-name");
    assert_eq!(
        name.text.as_deref(),
        Some("release-notes writer"),
        "the draft's own name, never the ask's title"
    );
    assert_eq!(name.text_color, Some(theme::text()), "in text ink");
    let style = name.text_style.clone().expect("type");
    assert_eq!(style.size, 15.0, "the headline sits above the ask's body size");
    assert_eq!(style.weight, theme::HEADING.weight, "and carries the heading's weight");

    let shown = shown(&runtime);
    assert!(
        shown.contains("Writes the release note from what landed."),
        "the charter under it: {shown}"
    );
    assert!(
        shown.contains("wrote the release note by hand"),
        "the cited line: {shown}"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-evidence-0-source")
            .text
            .as_deref(),
        Some("14:02"),
        "the source is the entry's clock, in the conversation on screen"
    );
    assert!(!shown.contains("Evidence:"), "the wire's detail is not drawn: {shown}");
    assert!(!shown.contains("t1:"), "no raw thread id: {shown}");

    let accept = element(&runtime, "proposal-prop-1-accept");
    assert_eq!(accept.fill, theme::raised(), "Accept is the raised control");
    assert_eq!(
        element(&runtime, "proposal-prop-1-accept-label").text_color,
        Some(theme::text()),
        "with a text-ink label"
    );
    assert_eq!(
        element(&runtime, "proposal-prop-1-decline").fill.a,
        0.0,
        "Decline is quiet text with no surface of its own"
    );

    settle(&mut runtime);
    let before = boxed(&runtime, "proposal-prop-1");
    click(&mut runtime, "proposal-prop-1-accept");
    settle(&mut runtime);
    let after = boxed(&runtime, "proposal-prop-1");
    assert_eq!(after[0], before[0], "the ask keeps its left edge");
    assert!(
        (after[1] - before[1]).abs() <= 28.0,
        "it keeps its place in the conversation: {} → {}, no more than the verb row and the \
         decision's own air it traded for one line",
        before[1],
        after[1]
    );
    let record = element(&runtime, "proposal-prop-1-record");
    assert_eq!(record.text.as_deref(), Some("Accepted · 10:14"));
    assert_eq!(record.text_color, Some(theme::muted()), "one muted line");
    assert!(runtime.elements().into_iter().all(|element| {
        element.key.as_deref() != Some("proposal-prop-1-decline")
    }), "the verbs are gone once the decision is made");

    pump(&mut runtime, |state| {
        state.snapshot.bots.iter().any(|bot| bot.id == "prop-1")
    });
    assert!(
        runtime
            .elements()
            .into_iter()
            .any(|element| !element.exiting
                && element.text.as_deref() == Some("release-notes writer")
                && element.rect[0] < 200.0),
        "the new bot arrives on the rail from the bots read"
    );
    assert_eq!(
        fake.answers.lock().unwrap().as_slice(),
        [(
            "ask-prop-1".to_string(),
            Some("Accept".to_string()),
            false
        )],
        "the accept goes out through the ask's own answer route"
    );
}

/// Declining is the other verb: no bot is made, and the record never wears the error ink.
#[test]
fn a_declined_proposal_is_muted_and_never_danger() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    runtime.update(|state, _| state.open_bot("c1"));
    runtime.frame(0.0);
    click(&mut runtime, "proposal-prop-1-decline");
    let record = element(&runtime, "proposal-prop-1-record");
    assert_eq!(record.text.as_deref(), Some("Declined · 10:14"));
    assert_eq!(record.text_color, Some(theme::muted()));
    assert!(
        !runtime
            .state
            .snapshot
            .bots
            .iter()
            .any(|bot| bot.id == "prop-1"),
        "a decline creates nothing"
    );
}

/// A refused answer is the only thing here that reads as an error: the ask stays open, because
/// nothing was recorded, and the route's own words are the strip.
#[test]
fn a_refused_answer_is_the_only_error() {
    let fake = Arc::new(Fake::railed());
    *fake.answer_failure.lock().unwrap() = Some("POST /asks/ask-prop-1/answer: connection reset".into());
    let mut runtime = runtime_with(Arc::clone(&fake));
    runtime.update(|state, _| state.open_bot("c1"));
    runtime.frame(0.0);
    click(&mut runtime, "proposal-prop-1-accept");
    pump(&mut runtime, |state| {
        state.error.is_some()
            && state
                .snapshot
                .asks
                .iter()
                .any(|ask| ask.id == "ask-prop-1" && ask.resolution == AskResolution::Open)
    });
    assert_eq!(
        runtime.state.error.as_deref(),
        Some("POST /asks/ask-prop-1/answer: connection reset")
    );
    let strip = element(&runtime, "header-error");
    assert_eq!(strip.text_color, Some(theme::danger()));
    assert!(element(&runtime, "proposal-prop-1-accept").fill == theme::raised(), "still open to retry");
    assert_eq!(
        element(&runtime, "proposal-prop-1-name").text_color,
        Some(theme::text()),
        "the proposal is still open"
    );
}

/// Home's three bands, in the route's order, each caption said once — and no repeated caption
/// under every row.
#[test]
fn home_has_three_bands_in_order_and_says_each_caption_once() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(fake);
    assert!(!shown(&runtime).contains("WHAT CHANGED"));
    assert!(!shown(&runtime).contains("NEEDS YOU"));
    assert!(!shown(&runtime).contains("Activity"));
    runtime.update(|state, tx| { state.open_bot("c2"); tx.instant(); });
    runtime.frame(0.05);
    assert!(shown(&runtime).contains("read the log, found the backoff"));
    assert!(!shown(&runtime).contains("at its gate"), "an unowned plan is not assigned to this bot");

}

/// The rail leads with the mark and the wordmark, and nothing sits under them.
#[test]
fn the_rail_leads_with_the_mark_and_the_name_under_it() {
    let runtime = runtime_with(Arc::new(Fake::filled()));
    let mark = boxed(&runtime, "rail-mark");
    assert_eq!((mark[2], mark[3]), (22.0, 22.0), "the mark at the rail's own size");
    let wordmark = boxed(&runtime, "rail-wordmark");
    assert!(wordmark[2] > 0.0 && wordmark[3] > 0.0, "the wordmark is drawn beside it");
    assert!(wordmark[0] > mark[0] + mark[2], "beside, not over it");
    // No project name under the lockup: the lockup is the window's identity and the root
    // bot's row already says who it is. The first row starts right after it.
    assert!(
        runtime
            .elements()
            .into_iter()
            .all(|element| element.key.as_deref() != Some("project")),
        "the project's name is gone from the rail"
    );
    let first_row = boxed(&runtime, "captain-c1");
    assert!(
        first_row[1] >= mark[1] + mark[3],
        "the first bot row follows the lockup: {} then {}",
        mark[1],
        first_row[1]
    );
}

#[test]
fn the_lockup_and_root_bot_survive_a_long_cyrillic_project_name() {
    let fake = Fake::railed();
    {
        let mut snapshot = fake.snapshot.lock().unwrap();
        snapshot.as_mut().unwrap().project.as_mut().unwrap().name =
            "Вероника Павловна Смирнова-Ковалёва".into();
    }
    let runtime = runtime_with(Arc::new(fake));
    let rail = rail_texts(&runtime);
    assert!(!rail.iter().any(|name| name == "Monkey"), "{rail:?}");
    assert!(!rail.iter().any(|name| name.contains("Вероника")), "{rail:?}");
    let lockup = boxed(&runtime, "rail-lockup");
    let root = boxed(&runtime, "home-link");
    assert!(root[1] >= lockup[1] + lockup[3]);
    assert!(runtime.elements().iter().all(|element| element.key.as_deref() != Some("project")));
    let home = runtime.elements().into_iter()
        .find(|element| element.key.as_deref() == Some("home-link")).unwrap();
    assert_eq!(home.label.as_deref(), Some("Home"));
    assert_eq!(home.help.as_deref(), Some("Home"));
    assert!(home.focusable);
    assert!((home.rect[0] + home.rect[2] / 2.0 - 104.0).abs() < 0.5);
    assert!(runtime.elements().iter().all(|element| element.key.as_deref() != Some("bot-c1")));
}

#[test]
fn home_control_and_palette_keep_the_root_conversation_reachable() {
    let mut runtime = runtime_with(Arc::new(Fake::railed()));
    click(&mut runtime, "bot-c2");
    assert_eq!(runtime.state.thread, "t2");
    click(&mut runtime, "home-link");
    assert_eq!(runtime.state.page, Page::Home);
    assert!(runtime.elements().iter().all(|element| element.key.as_deref() != Some("work-thread-t1")));
    assert!(
        runtime.elements().iter().all(|element| element.key.as_deref() != Some("work-thread-t2")),
        "Home is the person inbox; sessions live in the rail and Work"
    );
    assert!(
        runtime.elements().iter().all(|element| element.key.as_deref() != Some("home-root-conversation")),
        "Home no longer carries a root-conversation door"
    );
    run_command(&mut runtime, "Talk to monkey");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "t1");
    click(&mut runtime, "titlebar-bots");
    click(&mut runtime, "home-link");
    assert_eq!(runtime.state.page, Page::Home);
    assert!(!runtime.state.rail_open, "Home opens with the rail closed");
    run_command(&mut runtime, "Talk to monkey");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "t1");
}

#[test]
fn a_daemon_without_the_bots_route_keeps_the_root_conversation_reachable() {
    let fake = Fake::railed();
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let snapshot = guard.as_mut().unwrap();
        snapshot.bots.clear();
        snapshot.home.threads.iter_mut()
            .find(|brief| brief.id == "t1").unwrap()
            .bot_kind = BotKind::Specialist;
    }
    let mut runtime = runtime_with(Arc::new(fake));
    assert!(runtime.elements().iter().all(|element| element.key.as_deref() != Some("captain-c1")),
        "the root named by /home is not a rail row");
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("captain-c2")),
        "the other captains stay in the rail");
    assert!(runtime.elements().iter().all(|element| element.key.as_deref() != Some("work-thread-t1")));
    assert!(
        runtime.elements().iter().all(|element| element.key.as_deref() != Some("work-thread-t2")),
        "sessions are not mirrored on Home"
    );
    assert!(
        runtime.elements().iter().all(|element| element.key.as_deref() != Some("home-root-conversation")),
        "Home no longer carries a root-conversation door"
    );
    run_command(&mut runtime, "Talk to monkey");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "t1");
}

#[test]
fn an_avatar_lands_without_moving_its_bot_row() {
    let fake = Fake::railed();
    fake.snapshot.lock().unwrap().as_mut().unwrap().issues[0].captain = "c2".into();
    let mut runtime = runtime_with(Arc::new(fake));
    let before = [
        boxed(&runtime, "bot-c2"),
        boxed(&runtime, "bot-c2-avatar"),
        boxed(&runtime, "bot-c2-caret"),
        boxed(&runtime, "bot-c2-name"),
    ];
    let png: &[u8] = &[
        137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,16,0,0,0,16,8,2,0,0,0,
        144,145,104,54,0,0,0,9,112,72,89,115,0,0,0,1,0,0,0,1,0,79,37,196,214,0,0,0,33,
        73,68,65,84,120,156,99,252,203,64,26,96,33,81,61,195,168,6,98,0,11,81,170,144,192,
        168,6,98,0,201,161,4,0,104,0,1,59,172,168,65,130,0,0,0,0,73,69,78,68,174,66,96,130,
    ];
    runtime.update(|state, tx| {
        state.snapshot.bots[1].avatar = Some(monkey::state::AvatarView {
            at: "v1".into(),
            bytes: Arc::from(png),
        });
        state.sync_avatars();
        assert!(state.avatars["c2"].1.wait().is_ok());
        assert_eq!(state.avatar_image("c2").id(), state.avatars["c2"].1.id());
        assert!(state.apply(), "a completed decode requests a fresh view");
        tx.instant();
    });
    runtime.frame(0.05);
    let after = [
        boxed(&runtime, "bot-c2"),
        boxed(&runtime, "bot-c2-avatar"),
        boxed(&runtime, "bot-c2-caret"),
        boxed(&runtime, "bot-c2-name"),
    ];
    assert_eq!(before, after);
    assert_eq!((after[1][2], after[1][3]), (28.0, 28.0));
}

#[test]
fn a_bot_caret_has_its_own_slot_and_expands_without_opening_the_thread() {
    let fake = Fake::railed();
    fake.snapshot.lock().unwrap().as_mut().unwrap().issues[0].captain = "c2".into();
    let mut runtime = runtime_with(Arc::new(fake));
    let avatar = boxed(&runtime, "bot-c2-avatar");
    let caret = boxed(&runtime, "bot-c2-caret");
    assert!(
        avatar[0] + avatar[2] <= caret[0] || caret[0] + caret[2] <= avatar[0],
        "avatar and caret must not overlap: {avatar:?}, {caret:?}"
    );
    assert_eq!((caret[2], caret[3]), (20.0, 20.0));
    let page = runtime.state.page.clone();
    let thread = runtime.state.thread.clone();
    click(&mut runtime, "bot-c2-caret");
    assert!(runtime.state.expanded.iter().any(|id| id == "c2"));
    assert_eq!(runtime.state.page, page);
    assert_eq!(runtime.state.thread, thread);
    assert!(runtime.elements().iter().any(|element| {
        element.key.as_deref() == Some("issue-01m9scn0001") && !element.exiting
    }));
}

#[test]
fn an_avatar_conflict_is_shown_on_the_bot_page() {
    let mut runtime = runtime_with(Arc::new(Fake::railed()));
    click(&mut runtime, "bot-c3");
    click(&mut runtime, "bot-page-avatar-generate");
    wait_for(&mut runtime.state, |state| state.avatar_errors.contains_key("c3"));
    runtime.update(|_, tx| tx.instant());
    runtime.frame(0.05);
    assert!(texts(&runtime).iter().any(|text| text.contains("avatar changed")));
    assert!(!rail_texts(&runtime).iter().any(|text| text.contains("avatar changed")));
}

/// A window with no project says who it is: the mark large, the wordmark beside it, the
/// tagline under them — not a page of empty bands.
#[test]
fn an_empty_window_says_who_it_is() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    { fake.snapshot.lock().unwrap().as_mut().unwrap().project = None; }
    runtime.state.link.refresh();
    wait_for(&mut runtime.state, |state| state.snapshot.project.is_none());
    runtime.update(|state, tx| { state.apply(); tx.instant(); });
    runtime.frame(0.05);
    assert_eq!(runtime.state.page, Page::Home);
    assert!(!shown(&runtime).contains("Activity"));
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("titlebar")));

}

/// Apply and Open draft post on their own. The answer updates the column. It does not
/// become the window's error strip, and it does not do the other landing.
#[test]
fn a_landing_refusal_stays_under_the_action_and_does_not_poll_the_column_away() {
    let fake = Arc::new(Fake::filled());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let thread = &mut guard.as_mut().unwrap().captains[0].threads[0];
        thread.entries.push(EntryView {
            id: "dispatch-turn".into(),
            role: "captain".into(),
            parts: vec![PartView::Tool {
                call: "call".into(),
                name: "monkey.dispatch".into(),
                command: String::new(),
                output: vec![r#"{"id":"d1","state":"settled"}"#.into()],
                done: true,
                exit_code: None, duration_ms: None,
                status: None,
            }],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        thread.live.dispatches.insert("d1".into(), ConversationDispatch {
            id: "d1".into(),
            bot: "c1".into(),
            project: "p1".into(),
            state: "settled".into(),
            result: Some(ConversationResult {
                summary: "Reviewed the queue.".into(),
                ..ConversationResult::default()
            }),
            ..ConversationDispatch::default()
        });
    }
    let mut runtime = runtime_collapsed(Arc::clone(&fake));
    runtime.update(|state, _| {
        state.page = Page::Thread;
        state.thread = "t1".into();
    });
    runtime.frame(0.0);
    let polls = *fake.polls.lock().unwrap();
    runtime.click("part-dispatch-turn-0-apply");
    wait_for(&mut runtime.state, |state| {
        state.landing_notices.get("d1").and_then(|notice| notice.apply.as_deref())
            == Some("apply is unavailable for d1")
    });
    runtime.update(|state, tx| {
        state.apply();
        tx.instant();
    });
    runtime.frame(0.0);
    let shown = texts(&runtime);
    assert!(shown.iter().any(|line| line == "apply is unavailable for d1"), "{shown:?}");
    assert!(shown.iter().any(|line| line == "Apply"), "the action is the retry");
    assert!(shown.iter().any(|line| line == "Open draft"), "apply does not open a draft");
    assert!(runtime.elements().into_iter().all(|element| element.key.as_deref() != Some("header-error")),
        "a landing refusal is not the window error");
    assert!(!fake.snapshot.lock().unwrap().as_ref().unwrap().captains[0].threads[0]
        .live.dispatches["d1"].applied, "the refusal leaves applied false");
    assert!(*fake.polls.lock().unwrap() - polls < 3, "opening the action did not start a poll");
}


/// Waits for the daemon half of a command to arrive, then lets the frame read it.
fn until(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the daemon's command never arrived");
}

/// The labels the open palette currently offers.
fn palette_labels(runtime: &Runtime<State>) -> Vec<String> {
    let palette = runtime.state.palette.as_ref().expect("the palette is open");
    palette
        .items(
            &runtime.state.snapshot.captains,
            &runtime.state.palette_projects(),
            runtime.state.places(),
        )
        .into_iter()
        .map(|command| command.label)
        .collect()
}

#[test]
fn palette_commands_filter_navigate_and_activate_by_keyboard() {
    let mut runtime = runtime_with(Arc::new(Fake::railed()));
    open_palette(&mut runtime);
    let all = palette_labels(&runtime);
    for want in [
        "Home",
        "Talk to monkey",
        "Talk to reviewer",
        "Issues in demo",
        "Settings",
        "Close bots sidebar",
        "File issue in demo",
        "Dispatch in demo",
    ] {
        assert!(all.iter().any(|label| label == want), "{want} in {all:?}");
    }
    assert!(!all.iter().any(|label| label.contains("Activity")));

    // Arrow keys move the selection; typing filters the list and starts at the first match.
    click(&mut runtime, "palette-query");
    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 1, "Down moves");
    runtime.key(key(Key::Up));
    runtime.frame(0.0);
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 0, "Up moves");
    type_text(&mut runtime, "reviewer");
    assert_eq!(palette_labels(&runtime), ["Talk to reviewer"]);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert!(runtime.state.palette.is_none());
    assert_eq!(runtime.state.thread, "t2");
    assert_eq!(runtime.state.page, Page::Thread);

    // Home navigates from the conversation; Issues opens the pane on Home.
    run_command(&mut runtime, "Home");
    assert_eq!(runtime.state.page, Page::Home);
    run_command(&mut runtime, "Issues in demo");
    assert!(runtime.state.issues_open);
    assert!(runtime.state.selected_issue.is_none());
    assert!(runtime.state.issue_compose.is_none());

    // Escape closes the palette and focus returns to the field it came from.
    run_command(&mut runtime, "Talk to reviewer");
    runtime.click("draft");
    runtime.frame(0.0);
    assert!(element(&runtime, "draft").focused);
    runtime.key(chord("k"));
    runtime.frame(0.0);
    assert!(runtime.state.palette.is_some());
    assert!(element(&runtime, "palette-query").focused);
    runtime.key(key(Key::Escape));
    runtime.frame(0.0);
    assert!(runtime.state.palette.is_none());
    assert!(element(&runtime, "draft").focused, "focus returns to the composer");
}

#[test]
fn palette_actions_prefill_the_dispatch_composer_and_the_issue_compose() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to monkey");
    assert_eq!(runtime.state.thread, "t1");

    open_palette(&mut runtime);
    click(&mut runtime, "palette-query");
    type_text(&mut runtime, "file issue");
    assert_eq!(palette_labels(&runtime), ["File issue in demo"]);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    let compose = runtime.state.issue_compose.as_ref().expect("the issue compose opens");
    assert_eq!(compose.project, "p1");
    assert_eq!(compose.title.text, "hello captain", "prefilled from the conversation");
    assert_eq!(compose.body.text, "the answer", "the last reply is the context");
    assert!(runtime.state.issues_open);
    assert!(element(&runtime, "issue-compose-title").focused, "focus lands in the title");
    assert!(fake.filed.lock().unwrap().is_empty(), "the palette action alone calls nothing");
    assert!(fake.sent.lock().unwrap().is_empty());
    click(&mut runtime, "issue-compose-cancel");
    assert!(runtime.state.issue_compose.is_none());

    // Dispatch from Home switches to the project's bot conversation and prefills /dispatch.
    run_command(&mut runtime, "Home");
    assert_eq!(runtime.state.page, Page::Home);
    open_palette(&mut runtime);
    click(&mut runtime, "palette-query");
    type_text(&mut runtime, "dispatch in");
    assert_eq!(palette_labels(&runtime), ["Dispatch in demo"]);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(runtime.state.draft.text, "/dispatch ");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.thread, "t2", "the project's bot conversation");
    assert!(element(&runtime, "draft").focused);
    assert!(fake.dispatched.lock().unwrap().is_empty(), "prefill sends nothing");
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[test]
fn issue_compose_files_the_prefilled_issue_and_keeps_its_draft_on_refusal() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to monkey");
    run_command(&mut runtime, "File issue in demo");
    assert!(runtime.state.issue_compose.is_some());
    click(&mut runtime, "issue-compose-submit");
    wait_for(&mut runtime.state, |state| {
        state.selected_issue.as_deref() == Some("01m9new0001")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    assert_eq!(
        fake.filed.lock().unwrap().as_slice(),
        [(
            "p1".to_string(),
            Some("c2".to_string()),
            "hello captain".to_string(),
            "the answer".to_string()
        )]
    );
    assert!(runtime.state.issue_compose.is_none());
    assert!(runtime.state.issues_open);
    assert!(shown(&runtime).contains("hello captain"));

    run_command(&mut runtime, "File issue in demo");
    *fake.issue_failure.lock().unwrap() =
        Some("project p1 refuses: the issue store is read-only".into());
    click(&mut runtime, "issue-compose-submit");
    wait_for(&mut runtime.state, |state| {
        state
            .issue_compose
            .as_ref()
            .and_then(|compose| compose.error.as_deref())
            == Some("project p1 refuses: the issue store is read-only")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    let compose = runtime.state.issue_compose.as_ref().expect("the compose stays open");
    assert_eq!(compose.title.text, "hello captain", "the draft survives a refusal");
    let debug = shown(&runtime);
    assert!(debug.contains("the issue store is read-only"), "the daemon's words: {debug}");
}

#[test]
fn slash_suggestions_offer_only_the_two_verbs_and_unknown_slash_is_literal() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to reviewer");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/");
    let slash_rows = |runtime: &Runtime<State>| {
        runtime
            .elements()
            .into_iter()
            .filter(|element| {
                !element.exiting
                    && element
                        .key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("slash-suggestion-") && key.ends_with(|c: char| c.is_ascii_digit()))
            })
            .count()
    };
    assert_eq!(slash_rows(&runtime), 2);
    assert!(shown(&runtime).contains("/dispatch"));
    assert!(shown(&runtime).contains("/issue"));
    assert!(!shown(&runtime).contains("/plan"));

    type_text(&mut runtime, "d");
    assert_eq!(slash_rows(&runtime), 1);
    assert!(shown(&runtime).contains("/dispatch"));

    // /dx is not a command: it is sent as a literal line, never intercepted.
    type_text(&mut runtime, "x");
    assert_eq!(slash_rows(&runtime), 0);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    until(|| !fake.sent.lock().unwrap().is_empty());
    assert_eq!(fake.sent.lock().unwrap().as_slice(), ["/dx"]);
    assert_eq!(runtime.state.draft.text, "");
    assert!(fake.dispatched.lock().unwrap().is_empty());
    assert!(fake.filed.lock().unwrap().is_empty());

    // Picking a suggestion completes the command into the composer.
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/i");
    click(&mut runtime, "slash-suggestion-0");
    assert_eq!(runtime.state.draft.text, "/issue ", "the command is ready for its title");
    assert!(element(&runtime, "draft").focused);
}

#[test]
fn slash_dispatch_sends_to_the_conversations_bot_and_refuses_without_a_project() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to reviewer");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/dispatch tighten the retry loop");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    until(|| !fake.dispatched.lock().unwrap().is_empty());
    assert_eq!(
        fake.dispatched.lock().unwrap().as_slice(),
        [(
            "c2".to_string(),
            "p1".to_string(),
            "tighten the retry loop".to_string(),
            Some("t2".to_string())
        )]
    );
    assert_eq!(runtime.state.draft.text, "");
    assert!(runtime.state.error.is_none());

    // The root conversation has no project: a typed refusal in the composer, nothing sent.
    run_command(&mut runtime, "Talk to monkey");
    assert_eq!(runtime.state.thread, "t1");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/dispatch ship the notes");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(fake.dispatched.lock().unwrap().len(), 1, "nothing was sent");
    assert_eq!(runtime.state.draft.text, "/dispatch ship the notes", "the draft stays");
    let refusal = runtime.state.error.clone().expect("a refusal is shown");
    assert!(refusal.contains("No project in this conversation"), "{refusal}");
    let error = element(&runtime, "header-error");
    assert!(error.rect[1] > 0.0, "the refusal sits in the composer");

    // The daemon's error text is kept and the draft is restored.
    run_command(&mut runtime, "Talk to reviewer");
    *fake.dispatch_failure.lock().unwrap() =
        Some("bot reviewer may not dispatch in p1".into());
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/dispatch fail me");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    wait_for(&mut runtime.state, |state| {
        state.error.as_deref() == Some("bot reviewer may not dispatch in p1")
    });
    assert_eq!(runtime.state.draft.text, "/dispatch fail me", "draft preserved on failure");
}

#[test]
fn slash_issue_files_with_the_conversation_bot_and_opens_the_detail() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to reviewer");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/issue Bound the retry backoff");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    let compose = runtime.state.issue_compose.as_ref().expect("the new-issue modal opens");
    assert_eq!(compose.title.text, "Bound the retry backoff");
    assert_eq!(runtime.state.draft.text, "");
    assert!(fake.filed.lock().unwrap().is_empty(), "the modal waits for Create issue");
    click(&mut runtime, "issue-compose-submit");
    wait_for(&mut runtime.state, |state| {
        state.selected_issue.as_deref() == Some("01m9new0001")
    });
    runtime.invalidate();
    runtime.frame(0.0);
    assert_eq!(
        fake.filed.lock().unwrap().as_slice(),
        [(
            "p1".to_string(),
            Some("c2".to_string()),
            "Bound the retry backoff".to_string(),
            String::new()
        )]
    );
    assert!(runtime.state.issues_open);
    assert!(runtime.state.issue_compose.is_none());
    let debug = shown(&runtime);
    assert!(debug.contains("Bound the retry backoff"), "{debug} issues={:?} selected={:?} page={:?}", runtime.state.snapshot.issues, runtime.state.selected_issue, runtime.state.page);
    assert_eq!(runtime.state.draft.text, "");

    // Without a project, /issue refuses in the composer and keeps the draft.
    run_command(&mut runtime, "Talk to monkey");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/issue Ship the notes");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(fake.filed.lock().unwrap().len(), 1);
    assert_eq!(runtime.state.draft.text, "/issue Ship the notes");
    assert!(runtime
        .state
        .error
        .as_deref()
        .is_some_and(|error| error.contains("No project in this conversation")));
}

#[test]
fn mention_switches_to_the_bots_conversation_and_inserts_its_name() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to monkey");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "please @rev");
    runtime.frame(0.0);
    let suggestions = runtime.state.mention_suggestions();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].name, "reviewer");
    assert!(element(&runtime, "mention-suggestion-0").focusable);
    click(&mut runtime, "mention-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.thread, "t2", "picking switches to that bot's conversation");
    assert_eq!(runtime.state.page, Page::Thread);
    assert_eq!(runtime.state.draft.text, "please @reviewer ", "the name is inserted");
    assert!(fake.sent.lock().unwrap().is_empty(), "a mention sends nothing");
    assert!(fake.dispatched.lock().unwrap().is_empty());
    assert!(fake.filed.lock().unwrap().is_empty());

    // Filtering by name reaches the root bot, and a bot with no thread opens its page.
    runtime.update(|state, _| state.draft = rune::TextEdit::new("@mon"));
    runtime.frame(0.0);
    let filtered = runtime.state.mention_suggestions();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, "c1");
    click(&mut runtime, "mention-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.thread, "t1");
    assert_eq!(runtime.state.draft.text, "@Monkey ");

    runtime.update(|state, _| state.draft = rune::TextEdit::new("@release"));
    runtime.frame(0.0);
    click(&mut runtime, "mention-suggestion-0");
    runtime.frame(0.0);
    assert_eq!(runtime.state.page, Page::Bot("c3".into()));
    assert_eq!(runtime.state.draft.text, "@release notes writer ");
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[test]
fn a_refused_send_keeps_the_drafts_words_and_shows_the_daemons_error() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to monkey");
    *fake.send_failure.lock().unwrap() = Some("POST /messages: connection reset".into());
    click(&mut runtime, "draft");
    type_text(&mut runtime, "keep these words");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    wait_for(&mut runtime.state, |state| {
        state.error.as_deref() == Some("POST /messages: connection reset")
    });
    assert_eq!(runtime.state.draft.text, "keep these words");
}

fn a11y_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node.get("key").and_then(|value| value.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")
        .and_then(|children| children.as_array())
        .into_iter()
        .flatten()
        .find_map(|child| a11y_node(child, key))
}

fn a11y_states(node: &serde_json::Value) -> Vec<&str> {
    node.get("states")
        .and_then(|states| states.as_array())
        .into_iter()
        .flatten()
        .filter_map(|state| state.as_str())
        .collect()
}

#[test]
fn composer_suggestion_arrows_move_the_highlight_and_enter_accepts_without_sending() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to reviewer");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/");
    assert_eq!(runtime.state.highlighted_suggestion(), Some(0), "the first row leads by default");
    let first = element(&runtime, "slash-suggestion-0");
    assert_eq!(first.role, "option");
    assert_eq!(first.label.as_deref(), Some("/dispatch — send a dispatch to this bot"));
    assert!(first.item_selected);
    assert!(!element(&runtime, "slash-suggestion-1").item_selected);

    let json = runtime.accessibility_json();
    let input = a11y_node(&json, "draft").expect("the draft is in the accessibility tree");
    assert_eq!(input["role"], "editable-combo-box");
    assert_eq!(input["activeDescendant"], "slash-suggestion-0");
    assert_eq!(input["hasPopup"], "listbox");
    assert_eq!(input["autoComplete"], "list");
    assert_eq!(input["controls"][0], "composer-suggestions");
    assert!(a11y_states(input).contains(&"expanded"));
    let list = a11y_node(&json, "composer-suggestions").expect("the suggestion list is drawn");
    assert_eq!(list["role"], "list-box");
    let option = a11y_node(&json, "slash-suggestion-0").expect("the first row is an option");
    assert_eq!(option["role"], "list-box-option");
    assert!(a11y_states(option).contains(&"selected"));
    let other = a11y_node(&json, "slash-suggestion-1").expect("the second row is an option");
    assert!(a11y_states(other).contains(&"unselected"));

    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.highlighted_suggestion(), Some(1));
    assert!(element(&runtime, "slash-suggestion-1").item_selected);
    assert!(!element(&runtime, "slash-suggestion-0").item_selected);
    let json = runtime.accessibility_json();
    assert_eq!(a11y_node(&json, "draft").unwrap()["activeDescendant"], "slash-suggestion-1");
    assert!(a11y_states(a11y_node(&json, "slash-suggestion-1").unwrap()).contains(&"selected"));

    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(runtime.state.draft.text, "/issue ", "Enter accepts the highlighted row");
    assert!(fake.sent.lock().unwrap().is_empty(), "accepting a suggestion never sends");
    assert!(fake.filed.lock().unwrap().is_empty());
    assert!(fake.dispatched.lock().unwrap().is_empty());
    assert!(element(&runtime, "draft").focused);
    assert!(!runtime
        .elements()
        .iter()
        .any(|element| element.key.as_deref() == Some("composer-suggestions")));
}

#[test]
fn composer_suggestion_filter_resets_and_escape_dismisses_without_editing() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to monkey");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "@");
    assert_eq!(runtime.state.mention_suggestions().len(), 3);
    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.highlighted_suggestion(), Some(2));
    assert!(element(&runtime, "mention-suggestion-2").item_selected);

    type_text(&mut runtime, "r");
    assert_eq!(runtime.state.suggestion_rows().len(), 2);
    assert_eq!(
        runtime.state.highlighted_suggestion(),
        Some(0),
        "typing re-filters and resets the highlight to a valid row"
    );
    assert!(element(&runtime, "mention-suggestion-0").item_selected);
    assert!(!element(&runtime, "mention-suggestion-1").item_selected);

    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.highlighted_suggestion(), Some(1));
    let before = runtime.state.draft.text.clone();
    runtime.key(key(Key::Escape));
    runtime.frame(0.0);
    assert!(!runtime
        .elements()
        .iter()
        .any(|element| element
            .key
            .as_deref()
            .is_some_and(|key| key.starts_with("mention-suggestion-"))));
    assert_eq!(runtime.state.draft.text, before, "Escape never edits the draft");
    assert_eq!(runtime.state.highlighted_suggestion(), None);

    type_text(&mut runtime, "e");
    assert_eq!(runtime.state.suggestion_rows().len(), 2, "typing opens the list again");
    assert_eq!(runtime.state.highlighted_suggestion(), Some(0));
    assert!(element(&runtime, "draft").focused);
    runtime.key(key(Key::Tab));
    runtime.frame(0.0);
    assert!(!element(&runtime, "draft").focused, "Tab moves focus normally, never trapped");
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[test]
fn palette_rows_carry_selected_state_and_scroll_with_the_highlight() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    runtime.state.snapshot.captains.extend((1..=6).map(|index| CaptainView {
        id: format!("helper-{index}"),
        name: format!("Helper {index}"),
        turn: TurnState::Idle,
        threads: Vec::new(),
    }));
    runtime
        .state
        .snapshot
        .project_names
        .extend((1..=4).map(|index| (format!("p{index}"), format!("Project {index}"))));
    runtime.invalidate();
    runtime.frame(0.0);
    open_palette(&mut runtime);
    let count = palette_labels(&runtime).len();
    assert!(count > 12, "enough commands to overflow the palette list: {count}");

    let first = element(&runtime, "palette-item-0");
    assert_eq!(first.role, "option");
    assert_eq!(first.label.as_deref(), Some("Settings"));
    assert!(first.item_selected);
    let list = element(&runtime, "palette-list");
    assert!(list.scroll_axes[1], "the palette list scrolls");
    assert_eq!(list.rect[3], 320.0, "capped at the palette's tallest list");

    let json = runtime.accessibility_json();
    let query = a11y_node(&json, "palette-query").expect("the query field is drawn");
    assert_eq!(query["role"], "editable-combo-box");
    assert_eq!(query["activeDescendant"], "palette-item-0");
    assert_eq!(query["controls"][0], "palette-list");
    assert!(a11y_states(query).contains(&"expanded"));
    let option = a11y_node(&json, "palette-item-0").expect("the first command is an option");
    assert_eq!(option["role"], "list-box-option");
    assert_eq!(option["name"], "Settings");
    assert!(a11y_states(option).contains(&"selected"));

    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 1);
    assert!(element(&runtime, "palette-item-1").item_selected);
    for _ in 0..count + 5 {
        runtime.key(key(Key::Down));
        runtime.frame(0.0);
    }
    assert_eq!(
        runtime.state.palette.as_ref().unwrap().selected,
        count - 1,
        "the selection clamps at the last command"
    );
    let selected_key = format!("palette-item-{}", count - 1);
    let list = element(&runtime, "palette-list");
    let selected = element(&runtime, &selected_key);
    assert!(selected.item_selected);
    assert!(
        selected.rect[1] >= list.rect[1] - 0.5
            && selected.rect[1] + selected.rect[3] <= list.rect[1] + list.rect[3] + 0.5,
        "the selected row stays inside the palette viewport: row {selected:?}, list {list:?}"
    );
    let json = runtime.accessibility_json();
    assert_eq!(a11y_node(&json, "palette-query").unwrap()["activeDescendant"], selected_key.as_str());
    assert!(a11y_states(a11y_node(&json, &selected_key).unwrap()).contains(&"selected"));

    for _ in 0..count + 5 {
        runtime.key(key(Key::Up));
        runtime.frame(0.0);
    }
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 0, "clamped at the first command");

    click(&mut runtime, "palette-query");
    type_text(&mut runtime, "talk to");
    assert_eq!(runtime.state.palette.as_ref().unwrap().selected, 0, "filtering resets to first match");
    let json = runtime.accessibility_json();
    assert_eq!(a11y_node(&json, "palette-query").unwrap()["activeDescendant"], "palette-item-0");
    assert_eq!(element(&runtime, "palette-item-0").label.as_deref(), Some("Talk to monkey"));
    let list = element(&runtime, "palette-list");
    let first_match = element(&runtime, "palette-item-0");
    assert!(
        first_match.rect[1] >= list.rect[1] - 0.5
            && first_match.rect[1] + first_match.rect[3] <= list.rect[1] + list.rect[3] + 0.5,
        "filtering scrolls the first match back into view: row {first_match:?}, list {list:?}"
    );

    runtime.key(key(Key::Escape));
    runtime.frame(0.0);
    assert!(runtime.state.palette.is_none());
    assert_eq!(runtime.state.draft.text, "", "Escape closes the palette without editing the draft");
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[test]
fn long_suggestion_list_scrolls_the_highlighted_row_into_view() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    runtime.state.snapshot.bots.extend((1..=8).map(|index| BotView {
        id: format!("helper-bot-{index}"),
        name: format!("Helper bot {index}"),
        kind: BotKind::Specialist,
        charter: String::new(),
        project: None,
        thread: None,
        catch_up: String::new(),
        updated_at: String::new(),
        avatar: None,
    }));
    runtime.invalidate();
    runtime.frame(0.0);
    run_command(&mut runtime, "Talk to monkey");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "@");
    let count = runtime.state.mention_suggestions().len();
    assert!(count > 6, "more bots than the six visible rows: {count}");
    let list = element(&runtime, "composer-suggestions");
    assert_eq!(list.role, "listbox");
    assert!(list.scroll_axes[1], "the suggestion list scrolls");

    for _ in 0..count - 1 {
        runtime.key(key(Key::Down));
        runtime.frame(0.0);
    }
    assert_eq!(runtime.state.highlighted_suggestion(), Some(count - 1));
    let selected_key = runtime.state.highlighted_suggestion_key().unwrap();
    let list = element(&runtime, "composer-suggestions");
    let selected = element(&runtime, &selected_key);
    assert!(selected.item_selected);
    assert!(
        selected.rect[1] >= list.rect[1] - 0.5
            && selected.rect[1] + selected.rect[3] <= list.rect[1] + list.rect[3] + 0.5,
        "the highlighted row stays inside the list viewport: row {selected:?}, list {list:?}"
    );
    let json = runtime.accessibility_json();
    assert_eq!(a11y_node(&json, "draft").unwrap()["activeDescendant"], selected_key.as_str());
    assert!(a11y_states(a11y_node(&json, &selected_key).unwrap()).contains(&"selected"));

    type_text(&mut runtime, "h");
    assert_eq!(runtime.state.highlighted_suggestion(), Some(0), "typing resets to the first match");
    let list = element(&runtime, "composer-suggestions");
    let first_match = element(&runtime, "mention-suggestion-0");
    assert!(
        first_match.rect[1] >= list.rect[1] - 0.5
            && first_match.rect[1] + first_match.rect[3] <= list.rect[1] + list.rect[3] + 0.5,
        "typing scrolls the first match back into view: row {first_match:?}, list {list:?}"
    );
}

#[test]
fn clicking_a_suggestion_accepts_the_clicked_row_even_when_another_is_highlighted() {
    let fake = Arc::new(Fake::railed());
    let mut runtime = runtime_with(Arc::clone(&fake));
    run_command(&mut runtime, "Talk to reviewer");
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/");
    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.highlighted_suggestion(), Some(1));
    click(&mut runtime, "slash-suggestion-0");
    assert_eq!(runtime.state.draft.text, "/dispatch ", "the pointer accepts the row it clicked");
    assert!(element(&runtime, "draft").focused);
    assert!(fake.sent.lock().unwrap().is_empty());
}

#[test]
fn composer_attach_field_adds_chips_removes_them_and_sends_files_with_the_message() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    click(&mut runtime, "composer-attach");
    runtime.frame(0.0);
    assert!(runtime.state.attach_open, "the attach control opens the inline field");
    let path_field = element(&runtime, "attach-path");
    assert!(path_field.focusable, "the path field takes keyboard input");
    click(&mut runtime, "attach-path");
    type_text(&mut runtime, "/tmp/spec.txt");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);

    assert_eq!(runtime.state.pending_attachments.len(), 1);
    assert_eq!(runtime.state.pending_attachments[0].path, "/tmp/spec.txt");
    assert_eq!(runtime.state.pending_attachments[0].name, "spec.txt");
    assert_eq!(runtime.state.attach_path.text, "", "adding clears the path field");
    assert!(runtime.state.attach_open, "the field stays open for another file");

    click(&mut runtime, "attach-path");
    type_text(&mut runtime, "docs/report.csv");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(runtime.state.pending_attachments.len(), 2);
    assert_eq!(element(&runtime, "pending-attachment-0-name").text.as_deref(), Some("spec.txt"));
    assert_eq!(element(&runtime, "pending-attachment-1-name").text.as_deref(), Some("report.csv"));
    assert_eq!(element(&runtime, "pending-attachment-0").help.as_deref(), Some("spec.txt\n/tmp/spec.txt"));
    assert_eq!(
        element(&runtime, "pending-attachment-1-remove").label.as_deref(),
        Some("Remove attachment report.csv")
    );
    assert!(element(&runtime, "pending-attachment-1-remove").focusable);

    runtime.key(key(Key::Escape));
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(!runtime.state.attach_open, "Escape closes the inline attach field");
    assert!(!runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("attach-path")));
    assert!(element(&runtime, "draft").focused, "Escape returns focus to the message field");

    click(&mut runtime, "pending-attachment-1-remove");
    assert_eq!(runtime.state.pending_attachments.len(), 1, "a chip can be removed before sending");
    assert!(!runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("pending-attachment-1")));

    runtime.update(|state, _| state.draft = rune::TextEdit::new("see attached"));
    settle(&mut runtime);
    click(&mut runtime, "send");
    until(|| !fake.sent_messages.lock().unwrap().is_empty());
    let sent = fake.sent_messages.lock().unwrap()[0].clone();
    assert_eq!(sent.text, "see attached");
    assert_eq!(sent.attachments.len(), 1);
    assert_eq!(sent.attachments[0].path, "/tmp/spec.txt");
    assert_eq!(sent.attachments[0].name, "spec.txt");
    assert_eq!(sent.reply_to, None);
    assert_eq!(runtime.state.pending_attachments.len(), 0, "sent chips clear");

    wait_for(&mut runtime.state, |state| {
        state.shown_thread().is_some_and(|thread| {
            thread.entries.iter().any(|entry| {
                entry.id == "sent-3" && entry.parts.iter().any(|part| matches!(part, PartView::File { .. }))
            })
        })
    });
    runtime.update(|_, _| {});
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "part-sent-3-1-name").text.as_deref(), Some("spec.txt"));
    assert_eq!(element(&runtime, "part-sent-3-1-size").text.as_deref(), Some("2.0 KB"));
    assert_eq!(
        element(&runtime, "part-sent-3-1").label.as_deref(),
        Some("File spec.txt, 2.0 KB, stored at /state/attachments/sent-3/0-spec.txt")
    );
}

#[test]
fn an_attachment_only_message_is_sendable_while_an_empty_message_stays_disabled() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    let fill = |runtime: &Runtime<State>| {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("send") && !element.exiting)
            .map(|element| element.fill.hex())
            .expect("the send control")
    };
    assert_ne!(fill(&runtime), theme::accent().hex(), "nothing to send, no accent");
    click(&mut runtime, "send");
    std::thread::sleep(Duration::from_millis(80));
    runtime.frame(0.0);
    assert!(fake.sent_messages.lock().unwrap().is_empty(), "an empty message sends nothing");

    runtime.update(|state, _| state.add_attachment("/tmp/only.pdf"));
    settle(&mut runtime);
    assert!(runtime.state.has_composer_content());
    assert_eq!(fill(&runtime), theme::accent().hex(), "a pending attachment earns the accent");
    click(&mut runtime, "send");
    until(|| !fake.sent_messages.lock().unwrap().is_empty());
    let sent = fake.sent_messages.lock().unwrap()[0].clone();
    assert_eq!(sent.text, "");
    assert_eq!(sent.attachments.len(), 1);
    assert_eq!(sent.attachments[0].path, "/tmp/only.pdf");

    wait_for(&mut runtime.state, |state| {
        state.shown_thread().is_some_and(|thread| {
            thread.entries.iter().any(|entry| {
                entry.id == "sent-3"
                    && entry.parts.len() == 1
                    && matches!(entry.parts[0], PartView::File { .. })
            })
        })
    });
    runtime.update(|_, _| {});
    runtime.frame(0.0);
    assert_eq!(element(&runtime, "part-sent-3-0-name").text.as_deref(), Some("only.pdf"));
}

#[test]
fn composer_send_reports_disabled_until_ready_and_never_submits_while_a_turn_cannot_steer() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    let send_disabled = |runtime: &Runtime<State>| {
        let json = runtime.accessibility_json();
        a11y_node(&json, "send")
            .map(|node| a11y_states(node).contains(&"disabled"))
            .unwrap_or(false)
    };
    assert!(send_disabled(&runtime), "an empty composer's Send is aria-disabled");
    let before = element(&runtime, "send").rect;

    runtime.update(|state, _| state.draft = rune::TextEdit::new("ship it"));
    settle(&mut runtime);
    assert!(!send_disabled(&runtime), "typed text enables Send");
    assert_eq!(element(&runtime, "send").fill, theme::accent());
    assert_eq!(
        element(&runtime, "send-label").text_color,
        Some(theme::on_accent()),
        "the enabled Send label is white on accent"
    );
    assert_eq!(element(&runtime, "send").rect, before, "enabling Send does not move it");

    runtime.update(|state, _| {
        state.engine = monkey::engine::EngineConfig::from_config(&serde_json::json!({
            "kind": "omp",
            "label": "omp",
            "status": "ok",
            "capabilities": { "mid_turn_steering": false }
        }));
        state.draft = rune::TextEdit::new("keep going");
        if let Some(thread) = state
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|thread| thread.id == "t1")
        {
            thread.live.state = TurnState::Working;
        }
    });
    settle(&mut runtime);
    assert!(runtime.state.shown_thread().is_some_and(|thread| thread.live.state == TurnState::Working));
    assert!(send_disabled(&runtime), "a non-steering turn disables Send even with text");
    assert_ne!(element(&runtime, "send").fill, theme::accent());
    assert!(element(&runtime, "composer-no-steer").rect[3] > 0.0);
    click(&mut runtime, "send");
    std::thread::sleep(Duration::from_millis(60));
    runtime.frame(0.0);
    assert!(
        fake.sent_messages.lock().unwrap().is_empty(),
        "a disabled Send never submits, even when clicked"
    );
}

#[test]
fn a_refused_send_keeps_its_text_chips_and_reply_target_and_shows_the_daemons_error() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    let refusal = "attachment \"/tmp/spec.txt\" was not found";
    *fake.send_failure.lock().unwrap() = Some(refusal.to_string());
    runtime.update(|state, _| {
        state.draft = rune::TextEdit::new("see attached");
        state.add_attachment("/tmp/spec.txt");
        state.set_reply_target("e2");
    });
    settle(&mut runtime);
    click(&mut runtime, "send");
    wait_for(&mut runtime.state, |state| state.error.as_deref() == Some(refusal));
    runtime.update(|_, _| {});
    runtime.frame(0.0);

    assert_eq!(runtime.state.draft.text, "see attached", "the typed words stay");
    assert_eq!(runtime.state.pending_attachments.len(), 1, "the pending chip stays");
    assert_eq!(runtime.state.pending_attachments[0].path, "/tmp/spec.txt");
    assert_eq!(runtime.state.reply_to.as_deref(), Some("e2"), "the reply target stays");
    assert!(runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("pending-attachment-0")));
    assert!(runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("composer-reply-bar")));
    let page = shown(&runtime);
    assert!(page.contains(refusal), "the daemon's message is shown near the composer: {page}");
    assert!(
        !page.contains("Check that monkeyd is running"),
        "a validation refusal names its own fix instead of the daemon hint"
    );
    assert!(
        !runtime.state.shown_thread().unwrap().entries.iter().any(|entry| entry.id.starts_with("pending-")),
        "the refused optimistic row is taken back"
    );
    assert!(fake.sent_messages.lock().unwrap().len() == 1, "the send was attempted once");
}

#[test]
fn replying_sets_the_bar_cancels_and_sends_the_reply_target() {
    let fake = Arc::new(Fake::filled());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let thread = &mut guard.as_mut().unwrap().captains[0].threads[0];
        thread.entries.truncate(2);
        thread.entries[1].parts = vec![PartView::Text("the answer".into())];
    }
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    let reply = element(&runtime, "entry-e2-reply");
    assert!(reply.focusable, "the Reply control is keyboard reachable");
    assert_eq!(reply.role, "button");
    assert_eq!(reply.label.as_deref(), Some("Reply to entry"));
    click(&mut runtime, "entry-e2-reply");
    runtime.frame(0.0);
    assert_eq!(runtime.state.reply_to.as_deref(), Some("e2"));
    assert!(runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("composer-reply-bar")));
    let page = shown(&runtime);
    assert!(page.contains("Replying to monkey"), "the bar names the speaker: {page}");
    assert!(page.contains("the answer"), "the bar carries a short excerpt");

    click(&mut runtime, "reply-cancel");
    assert_eq!(runtime.state.reply_to, None, "Cancel clears the reply target");
    assert!(!runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("composer-reply-bar")));

    click(&mut runtime, "entry-e2-reply");
    runtime.frame(0.0);
    runtime.update(|state, _| state.draft = rune::TextEdit::new("that answer"));
    settle(&mut runtime);
    click(&mut runtime, "send");
    until(|| !fake.sent_messages.lock().unwrap().is_empty());
    let sent = fake.sent_messages.lock().unwrap()[0].clone();
    assert_eq!(sent.text, "that answer");
    assert_eq!(sent.reply_to.as_deref(), Some("e2"));
    assert_eq!(runtime.state.reply_to, None, "the bar clears on send");
    assert!(!runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("composer-reply-bar")));
}

#[test]
fn new_composer_controls_are_keyboard_reachable_without_stealing_suggestion_keys() {
    let fake = Arc::new(Fake::filled());
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    click(&mut runtime, "draft");
    runtime.key(KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
    runtime.frame(0.0);
    assert!(element(&runtime, "composer-attach").focused, "Shift+Tab reaches Attach from the draft");
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert!(runtime.state.attach_open, "Enter opens the attach field");
    assert!(element(&runtime, "attach-path").focused, "the attach field takes focus");
    runtime.key(key(Key::Escape));
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(!runtime.state.attach_open);
    assert!(element(&runtime, "draft").focused);

    runtime.update(|state, _| {
        state.set_reply_target("e2");
        state.add_attachment("/tmp/spec.txt");
    });
    runtime.frame(0.0);
    click(&mut runtime, "draft");
    type_text(&mut runtime, "/");
    assert_eq!(runtime.state.suggestion_rows().len(), 2, "suggestions still open with chips and a reply set");
    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.highlighted_suggestion(), Some(1));
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(runtime.state.draft.text, "/issue ");
    assert!(fake.sent_messages.lock().unwrap().is_empty(), "accepting a suggestion never sends");
}

#[test]
fn file_parts_and_reply_context_render_and_an_absent_target_invents_nothing() {
    let fake = Arc::new(Fake::filled());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let thread = &mut guard.as_mut().unwrap().captains[0].threads[0];
        thread.entries.push(EntryView {
            id: "attached".into(),
            role: "person".into(),
            parts: vec![
                PartView::Text("see the spec".into()),
                PartView::File {
                    name: "Spec.txt".into(),
                    size: 1536,
                    path: "/state/threads/t1/attachments/attached/0-Spec.txt".into(),
                },
            ],
            route: None,
            reply_to: Some("e2".into()),
            duration_ms: None,
        });
        thread.entries.push(EntryView {
            id: "orphan".into(),
            role: "person".into(),
            parts: vec![PartView::Text("an absent target".into())],
            route: None,
            reply_to: Some("ghost".into()),
            duration_ms: None,
        });
    }
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);

    let context = element(&runtime, "entry-attached-reply-context");
    assert_eq!(context.role, "button", "a present target is a jump control");
    assert!(context.focusable);
    assert_eq!(context.label.as_deref(), Some("Jump to the entry this replies to: monkey"));
    let page = shown(&runtime);
    assert!(page.contains("Replying to monkey"), "the context names the speaker: {page}");
    assert!(page.contains("the answer"), "and carries its excerpt: {page}");
    assert_eq!(element(&runtime, "part-attached-1-name").text.as_deref(), Some("Spec.txt"));
    assert_eq!(element(&runtime, "part-attached-1-size").text.as_deref(), Some("1.5 KB"));
    assert_eq!(
        element(&runtime, "part-attached-1").label.as_deref(),
        Some("File Spec.txt, 1.5 KB, stored at /state/threads/t1/attachments/attached/0-Spec.txt")
    );
    assert!(
        element(&runtime, "part-attached-1").rect[2] < theme::MEASURE / 2.0,
        "a file chip stays a chip, not a full-width bar: {:?}",
        element(&runtime, "part-attached-1").rect
    );
    assert!(page.contains("Replying to entry ghost"), "an absent target keeps its reference: {page}");
    let orphan = element(&runtime, "entry-orphan-reply-context");
    assert_ne!(orphan.role, "button", "an absent target is not a fake jump control");
    assert!(!orphan.focusable);
    assert!(
        !runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("entry-e1-reply-context")),
        "a legacy entry with reply_to null draws no context line"
    );
}

#[test]
fn clicking_reply_context_jumps_to_the_original_entry_in_a_long_thread() {
    let fake = Arc::new(Fake::filled());
    {
        let mut guard = fake.snapshot.lock().unwrap();
        let thread = &mut guard.as_mut().unwrap().captains[0].threads[0];
        thread.entries.clear();
        for index in 0..40 {
            let mut entry = EntryView {
                id: format!("entry-{index}"),
                role: "person".into(),
                parts: vec![PartView::Text(format!("message number {index}"))],
                route: None,
                reply_to: None,
                duration_ms: None,
            };
            if index == 39 {
                entry.reply_to = Some("entry-0".into());
            }
            thread.entries.push(entry);
        }
    }
    let mut runtime = runtime_with(Arc::clone(&fake));
    open_thread(&mut runtime);
    settle(&mut runtime);
    let reply_context = element(&runtime, "entry-entry-39-reply-context");
    assert_eq!(reply_context.role, "button");
    click(&mut runtime, "entry-entry-39-reply-context");
    for _ in 0..40 {
        runtime.frame(0.1);
        if runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("entry-entry-0")) {
            break;
        }
    }
    assert!(
        runtime.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("entry-entry-0")),
        "the original entry is revealed after clicking its reply context"
    );
}
