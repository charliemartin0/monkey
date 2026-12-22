//! The named states the window can be rendered in: the MONK-5 worst-case fixture, copied
//! faithfully from `handoffs/MONK-5-fixture` — three captains at their worst names, one
//! thread that carries every part, thirty filings under one captain, and a stored plan.
//!
//! `monkey --scene thread --snap thread.png` draws this without a daemon and without a model,
//! which is how the window is proven headless. Nothing here runs unless `--scene` names it.

use std::sync::Mutex;

use crate::state::{
    Act, AskResolution, AskView, Backend, BotCatchUp, BotKind, BotView, CaptainView, ConversationDispatch, Cue, Cues,
    EntryView, HomeView, IssueView, LiveToolView, LiveView, Page, PartView, PlanGateView, PlanView,
    CitationView, ProjectView, ProposalState, ProposalView, SeriesView, Snapshot, State, Status,
    ThinkingBlockView, ThreadBrief, ThreadView, TurnState, WorkLive,
};

/// The id of the thread whose turn the fixture drives, and of the entry the stream writes
/// into: the same id survives the settling, which is the join key the wire will carry.
pub const LIVE_THREAD: &str = "live-thread";
const LIVE_ENTRY: &str = "live-1";
/// FIXTURE DATA: the pull request the PR pane scenes show.
pub const FIXTURE_PULL_URL: &str = "https://github.com/charliemartin0/monkey/pull/84";
pub const FIXTURE_SECOND_PULL_URL: &str = "https://github.com/charliemartin0/monkey/pull/81";

/// The project the scenes show.
pub fn snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "brk1".to_string(),
            name: "Aleksandra Wiśniewska-Kowalczyk".to_string(),
            roots: vec!["/home/otter/Projects/queue-processor".to_string()],
        }),
        bots: vec![
            BotView {
                id: "monkey".to_string(),
                name: "Monkey".to_string(),
                kind: BotKind::Root,
                charter: "The root bot. It keeps the notes, answers the person, and says what \
                          it could not do."
                    .to_string(),
                project: None,
                thread: Some("monkey-thread".to_string()),
                catch_up: "Jo finished the throughput review; the release gate is open.".to_string(),
                updated_at: "14:31".to_string(),
                avatar: None,
            },
            BotView {
                id: "quality-lead".to_string(),
                name: "Performance Reviews Quarterly Insights".to_string(),
                kind: BotKind::Project,
                charter: "Reads the queue processor's numbers and writes them down.".to_string(),
                project: Some("brk1".to_string()),
                thread: Some("worst-thread".to_string()),
                catch_up: "Thirty filings, most of them the same one.".to_string(),
                updated_at: "12:02".to_string(),
                avatar: None,
            },
            BotView {
                id: "jo".to_string(),
                name: "Jo".to_string(),
                kind: BotKind::Specialist,
                charter: "A second pair of eyes on the numbers.".to_string(),
                project: Some("brk1".to_string()),
                thread: Some("empty-thread".to_string()),
                catch_up: String::new(),
                updated_at: String::new(),
                avatar: None,
            },
            BotView {
                id: "py-lines".to_string(),
                name: "PyLines".to_string(),
                kind: BotKind::Specialist,
                charter: "Counts what a diff touches before anyone reads it.".to_string(),
                project: Some("brk1".to_string()),
                thread: Some("py-thread".to_string()),
                catch_up: "12,401 lines grounded in one parked run.".to_string(),
                updated_at: "11:48".to_string(),
                avatar: None,
            },
            BotView {
                id: "long-charter".to_string(),
                name: "Release notes writer, second attempt".to_string(),
                kind: BotKind::Specialist,
                charter: LONG_CHARTER.split_whitespace().collect::<Vec<_>>().join(" "),
                project: None,
                thread: None,
                catch_up: String::new(),
                updated_at: String::new(),
                avatar: None,
            },
            // Created, never spoken to: the row is drawn like any other, and its page is its
            // charter.
            BotView {
                id: "release-notes".to_string(),
                name: "Release notes writer".to_string(),
                kind: BotKind::Specialist,
                charter: "Writes the release note from what landed, not from what was planned. \
                          It reads the merged pull requests and the issues they closed, then \
                          drafts one paragraph a person would actually read: what changed, who \
                          it is for, and what to do about it. It never invents a fix, never \
                          repeats a changelog, and never writes more than a screen."
                    .to_string(),
                project: None,
                thread: None,
                catch_up: String::new(),
                updated_at: String::new(),
                avatar: None,
            },
        ],
        home: HomeView {
            root_bot: "monkey".to_string(),
            root_catch_up: "Jo finished the throughput review; the release gate is open."
                .to_string(),
            root_updated: "14:31".to_string(),
            needs_asks: vec!["15f4503e91d50e6e".to_string()],
            proposals: Vec::new(),
            changed_bots: vec![
                BotCatchUp {
                    bot: "jo".to_string(),
                    name: "Jo".to_string(),
                    kind: BotKind::Specialist,
                    catch_up: "Read the soak log and found the retry backoff.".to_string(),
                    updated_at: "14:12".to_string(),
                },
                BotCatchUp {
                    bot: "py-lines".to_string(),
                    name: "PyLines".to_string(),
                    kind: BotKind::Specialist,
                    catch_up: "12,401 lines grounded in one parked run.".to_string(),
                    updated_at: "11:48".to_string(),
                },
            ],
            changed_dispatches: vec![ConversationDispatch {
                id: "d-1".to_string(),
                bot: "quality-lead".to_string(),
                thread: None,
                project: "brk1".to_string(),
                assignment: "Ground the retry backoff against the soak log".to_string(),
                state: "running".to_string(),
                at: "14:26".to_string(),
                cost: "$0.41".to_string(),
                ..ConversationDispatch::default()
            }],
            changed_plans: vec![PlanGateView {
                project: "brk1".to_string(),
                plan: "pl1".to_string(),
                title: "Ship the throughput work".to_string(),
                gate: "open".to_string(),
                bot: None,
                thread: None,
            }],
            threads: vec![
                ThreadBrief {
                    id: "monkey-thread".to_string(),
                    bot: "monkey".to_string(),
                    bot_kind: BotKind::Root,
                    project: None,
                    status: TurnState::Idle,
                    open_asks: 0,
                    last_at: "14:31".to_string(),
                    last_text: "The release gate is open; Jo's numbers are in.".to_string(),
                },
                ThreadBrief {
                    id: "worst-thread".to_string(),
                    bot: "quality-lead".to_string(),
                    bot_kind: BotKind::Project,
                    project: Some("brk1".to_string()),
                    status: TurnState::Waiting,
                    open_asks: 3,
                    last_at: "12:02".to_string(),
                    last_text: "Thirty filings, most of them the same one.".to_string(),
                },
                ThreadBrief {
                    id: "py-thread".to_string(),
                    bot: "py-lines".to_string(),
                    bot_kind: BotKind::Specialist,
                    project: Some("brk1".to_string()),
                    status: TurnState::Working,
                    open_asks: 0,
                    last_at: "11:48".to_string(),
                    last_text: "Parked at 04:12 — 12,401 lines grounded.".to_string(),
                },
            ],
            projects: Vec::new(),
            suggestions: Vec::new(),
        },
        home_works: Vec::new(),
        project_names: vec![(
            "brk1".to_string(),
            "Aleksandra Wiśniewska-Kowalczyk".to_string(),
        )],
        unread: std::collections::BTreeMap::new(),
        captains: vec![
            CaptainView {
                id: "quality-lead".to_string(),
                name: "Performance Reviews Quarterly Insights".to_string(),
                turn: TurnState::Idle,
                threads: vec![
                    ThreadView {
                        id: "worst-thread".to_string(),
                        title: "Analyse the queue processor throughput before the release"
                            .to_string(),
                        entries: worst_thread(),
                        live: LiveView::default(),
                    },
                    live_thread(),
                ],
            },
            CaptainView {
                id: "jo".to_string(),
                name: "Jo".to_string(),
                // The rollup the /live route answers with: Jo's open ask outranks
                // everything, so the rail's loudest glyph belongs here.
                turn: TurnState::Waiting,
                threads: vec![ThreadView {
                    id: "empty-thread".to_string(),
                    title: "New thread".to_string(),
                    entries: Vec::new(),
                    // Jo's conversation has stopped on a question only the person can
                    // answer: the engine named it, and MONK-15 stored it as an ask.
                    live: LiveView {
                        entry: String::new(),
                        state: TurnState::Waiting,
                        context_percent: None,
                        queued: 0,
                        ..LiveView::default()
                    },
                }],
            },
            CaptainView {
                id: "foreman-ivanov".to_string(),
                name: "Вероника Павловна Смирнова-Ковалёва".to_string(),
                turn: TurnState::Idle,
                threads: vec![ThreadView {
                    id: "foreign-thread".to_string(),
                    title: "Привет, проверь ретраи очереди до пятницы".to_string(),
                    entries: vec![EntryView {
                        id: "e1".to_string(),
                        role: "person".to_string(),
                        parts: vec![PartView::Text(
                            "Привет, проверь ретраи очереди до пятницы".to_string(),
                        )],

                        route: None,
                        reply_to: None,
                        duration_ms: None,
                    }],
                    live: LiveView::default(),
                }],
            },
        ],
        issues: issues(),
        asks: asks(),
        plan: Some(PlanView {
            id: "one-plan".to_string(),
            title: "Break the window with worst-case data through the real store".to_string(),
            gate: "open".to_string(),
            markdown: "# Break the window\n\nThe window must hold together when every field a person can fill is at its realistic worst. The rail lists captains; the transcript draws parts; the composer sends.\n\n## What arrives\n\n- Thirty issues under one captain, filed oldest first\n- A captain named in Cyrillic with a very long name\n- 1,284,000,000 operations in a table cell and 1.802 s in a p99\n- An unbreakable support email inside one sentence\n\n## What must not break\n\nThe rail, the header, the transcript, and the composer keep their row heights, hairlines, and one accent.\n".to_string(),
        }),
    }
}

/// The worst thread: a person's worst sentence, and the captain's answer with a table, two
/// charts, and a report — plus the tail of an interrupted question.
fn worst_thread() -> Vec<EntryView> {
    vec![
        EntryView {
            id: "e1".to_string(),
            role: "person".to_string(),
            parts: vec![PartView::Text(
                "Please analyse the queue processor throughput before the release on Friday, including the batch pipeline, the retry backoff, the dead-letter handling, and the nightly reconciliation sweep that Vera's team keeps pinned to the shared staging cluster at bartholomew.fitzgerald@northwind-industries-holdings.example.com"
                    .to_string(),
            )],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
        EntryView {
            id: "e2".to_string(),
            role: "captain".to_string(),
            parts: vec![
                PartView::Text("Three measurements, one break, and two diagrams:".to_string()),
                PartView::Table {
                    columns: vec![
                        "Operation".to_string(),
                        "p50 (ms)".to_string(),
                        "p99 (ms)".to_string(),
                        "Requests/min".to_string(),
                        "Failure rate".to_string(),
                    ],
                    rows: vec![
                        vec![
                            "batch_pipeline_ingest_worker_v2".to_string(),
                            "12".to_string(),
                            "318".to_string(),
                            "1,284,000".to_string(),
                            "0.0003".to_string(),
                        ],
                        vec![
                            "retry_backoff_with_jitter_decay".to_string(),
                            "7".to_string(),
                            "95".to_string(),
                            "284,116".to_string(),
                            "0.0021".to_string(),
                        ],
                        vec![
                            "dead_letter_redrive_sweep".to_string(),
                            "41".to_string(),
                            "1,802".to_string(),
                            "12".to_string(),
                            "0.05".to_string(),
                        ],
                        vec![
                            "nightly_reconciliation_backlog_processor_v3_long_name".to_string(),
                            "230".to_string(),
                            "9,991".to_string(),
                            "1,284,000,000".to_string(),
                            "0.000018".to_string(),
                        ],
                    ],
                },
                PartView::Graph {
                    title: "Requests per minute by endpoint".to_string(),
                    series: vec![SeriesView {
                        label: "ingest".to_string(),
                        points: vec![
                            (1.0, 4.0),
                            (2.0, 7.0),
                            (3.0, 3.0),
                            (4.0, 9.0),
                            (5.0, 6.0),
                            (6.0, 2.0),
                            (7.0, 8.0),
                            (8.0, 5.0),
                            (9.0, 9.0),
                            (10.0, 4.0),
                            (11.0, 6.0),
                            (12.0, 7.0),
                        ],
                    }],
                },
                PartView::Graph {
                    title: "Latency delta after the fix (ms)".to_string(),
                    series: vec![
                        SeriesView {
                            label: "p50 delta".to_string(),
                            points: vec![
                                (1.0, -12.0),
                                (2.0, -30.0),
                                (3.0, 5.0),
                                (4.0, -7.0),
                                (5.0, -15.0),
                            ],
                        },
                        SeriesView {
                            label: "p99 delta".to_string(),
                            points: vec![
                                (1.0, 54.0),
                                (2.0, -120.0),
                                (3.0, -20.0),
                                (4.0, 10.0),
                                (5.0, -40.0),
                            ],
                        },
                    ],
                },
                PartView::Graph {
                    title: "Deploys".to_string(),
                    series: vec![SeriesView {
                        label: "deploys".to_string(),
                        points: vec![(1.0, 3.5)],
                    }],
                },
                PartView::Report {
                    title: "Weekly throughput review".to_string(),
                    body: "## Summary\n\nThe queue processor held p50 under 15 ms all week. p99 tells a different story: the nightly reconciliation sweep, which owns the shared staging cluster from 02:00 to 04:00, pushes p99 to 1.8 s for thirty minutes, every night.\n\n- Ingest stayed flat at 1.28 M requests per minute\n- Retry backoff now decays with jitter; no thundering herd since Tuesday\n- The dead-letter redrive sweep failed once and needs an owner\n\n```mermaid\nsequenceDiagram\n    participant Ingest\n    participant Queue\n    participant Reconcile\n    Ingest->>Queue: batch\n    Queue->>Reconcile: nightly\n```\n\nThe one number that matters: 1,284,000,000 operations, and a p99 of 1.802 s that belongs to one job.".to_string(),
                },
                PartView::Report {
                    title: "Untitled report".to_string(),
                    body: "   ".to_string(),
                },
            ],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
        EntryView {
            id: "e3".to_string(),
            role: "routine".to_string(),
            parts: vec![PartView::Text(
                "queued the nightly sweep for 02:00 with a 90-minute lease and a dead-letter cap of three"
                    .to_string(),
            )],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
        EntryView {
            id: "01m9j81scf000".to_string(),
            role: "person".to_string(),
            parts: vec![PartView::Text("What is the p99 of".to_string())],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
        EntryView {
            id: "01m9j81va8001".to_string(),
            role: "person".to_string(),
            parts: vec![PartView::Text("What is the p99 of".to_string())],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
    ]
}
/// The filings the scenes show: all thirty of the fixture's issues, oldest first, with every
/// worst case in them — the one-letter title, the emoji, the unbreakable email, and 1,284,000,000.
pub fn issues() -> Vec<IssueView> {
    vec![
IssueView {
            pull_request: None,
            id: "01m9brk0000".to_string(),
            captain: "quality-lead".to_string(),
            title: "Investigate memory pressure in the ingestion worker during the quarterly backlog reconciliation window that Vera's team pinned to staging".to_string(),
            status: Status::Todo,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: Some(FIXTURE_PULL_URL.to_string()),
            id: "01m9brk0001".to_string(),
            captain: "quality-lead".to_string(),
            title: "Incorrect 🌟 handling in the nightly sweep summary line".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0002".to_string(),
            captain: "foreman-ivanov".to_string(),
            title: "Retry backoff decays without jitter on the dead-letter path".to_string(),
            status: Status::Done,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0003".to_string(),
            captain: "foreman-ivanov".to_string(),
            title: "S".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0004".to_string(),
            captain: "quality-lead".to_string(),
            title: "p99 latency of the nightly reconciliation sweep regressed by 1,802 ms after the shared staging cluster moved".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0005".to_string(),
            captain: "jo".to_string(),
            title: "Fix é handling in titles".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0006".to_string(),
            captain: "quality-lead".to_string(),
            title: "bartholomew.fitzgerald@northwind-industries-holdings.example.com needs access to the throughput dashboard before Thursday's review with the whole team".to_string(),
            status: Status::Todo,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0007".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 7".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0008".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 8".to_string(),
            status: Status::Done,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0009".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 9".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0010".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 10".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0011".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 11".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0012".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 12".to_string(),
            status: Status::Todo,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0013".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 13".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0014".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 14".to_string(),
            status: Status::Done,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0015".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 15".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0016".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 16".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0017".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 17".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0018".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 18".to_string(),
            status: Status::Todo,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0019".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 19".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0020".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 20".to_string(),
            status: Status::Done,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0021".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 21".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0022".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 22".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0023".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 23".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0024".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 24".to_string(),
            status: Status::Todo,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0025".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 25".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0026".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 26".to_string(),
            status: Status::Done,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0027".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 27".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0028".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 28".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
            ..Default::default()
        },
        IssueView {
            pull_request: None,
            id: "01m9brk0029".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 29".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
            ..Default::default()
        },
    ]
}

/// The conversation the fixture drives live: a soak that has not been answered yet, a crew
/// member parked on the roster, and a session whose window is nearly full with three of the
/// person's messages still waiting to be delivered. The captain's streaming entry is not in
/// this data: the cues below write it, the way the engine will.
fn live_thread() -> ThreadView {
    ThreadView {
        id: LIVE_THREAD.to_string(),
        title: "Run the soak test against staging before Friday's release".to_string(),
        entries: vec![
            EntryView {
                id: "l1".to_string(),
                role: "person".to_string(),
                parts: vec![PartView::Text(
                    "Run the soak test against staging before Friday's release and tell me what breaks at 12,000 concurrent connections."
                        .to_string(),
                )],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: "l2".to_string(),
                role: "captain".to_string(),
                parts: vec![
                    PartView::Text(
                        "Taking the connection table first, then the retry path. PyLines grounded out yesterday's ingest numbers so we can hold them against the soak. It has gone quiet and I have parked it rather than keep the process awake for nothing."
                            .to_string(),
                    ),
                    PartView::Crew {
                        name: "PyLines".to_string(),
                        line: "parked at 04:12 — 12,401 lines grounded".to_string(),
                    },
                ],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ],
        live: LiveView {
            entry: String::new(),
            state: TurnState::Idle,
            context_percent: Some(94),
            queued: 3,
            ..LiveView::default()
        },
    }
}

/// MONK-15's own recorded ask, word for word: the permission dialog the engine put to the
/// host during the smoke run, still waiting on the person.
fn asks() -> Vec<AskView> {
    vec![AskView {
        id: "15f4503e91d50e6e".to_string(),
        captain: "jo".to_string(),
        thread: "empty-thread".to_string(),
        question: "Allow tool: bash".to_string(),
        detail: Some("Command: echo monkey-ask-ok".to_string()),
        options: vec![
            "Approve".to_string(),
            "Approve bash for this session".to_string(),
            "Deny".to_string(),
        ],
        approval: true,
        opened_at: "10:14".to_string(),
        resolution: AskResolution::Open,
        proposal: None,
    }]
}

/// What `bash · tail -n 200 /var/log/queue/soak.err` prints, all forty lines of it: the
/// worst case the live row must survive — counts that grow while the call runs, a line long
/// enough to wrap, and a tail that keeps its shape.
const SOAK: &[&str] = &[
    "00:04:09.102 soak-ep-45 ingest accepted conn=11_997 fd=8189 depth=373 backlog=1,284",
    "00:04:10.318 soak-ep-45 enqueue ok depth=384 leases=64 keepalive=65s",
    "00:04:11.556 soak-ep-45 retry_backoff converging jitter=0.83 pending=1",
    "00:04:12.318 soak-ep-45 ingest accepted conn=12_000 fd=8192 depth=384 backlog=1,284",
    "00:04:12.319 WARN eviction pool at 97% capacity (12,000/12,360) keepalive=65s idle=2,890",
    "00:04:13.401 soak-ep-45 p99 window open: 190ms -> 402ms -> 1.1s -> 3.8s over 9m",
    "00:04:14.220 dead_letter_redrive sweep started page=1/7 lease=90m",
    "00:04:15.001 soak-ep-45 fd 6531 set KEEPALIVE idle=0 last_recv=4.1s_ago",
    "00:04:15.338 WARN enqueue stall 1,802ms on shard=14 (borrowed 3 of 4 lanes)",
    "00:04:16.772 soak-ep-45 retry_backoff converging jitter=0.87 pending=0",
    "00:04:17.104 dead_letter_redrive page=2/7 redriven=1,284 dropped=0",
    "00:04:18.001 soak-ep-45 ingest accepted conn=12_000 fd=8193 depth=390",
    "00:04:18.663 WARN eviction pool at 99% capacity idle=3,114 (climbing 40/min)",
    "00:04:19.350 dead_letter_redrive page=3/7 redriven=2,560 dropped=12",
    "00:04:19.351 WARN redrive dropped 12 replies older than the 65s keepalive on shard=9",
    "00:04:20.002 00:04:20.002 00:04:20.002 very long log line for layout purposes",
    "00:04:20.556 soak-ep-45 p99 3.8s verified from four probes at 00:03:41.002 00:03:53.113 00:04:01.789 00:04:12.318 against the reconciliation window pinned to staging-cluster-04.northwind.example.com by Vera's team",
    "00:04:21.204 ingest depth=391 (soft cap 400 not yet reached)",
    "00:04:22.318 dead_letter_redrive page=4/7 redriven=3,840 dropped=19",
    "00:04:23.001 soak-ep-45 ensemble holds: 2,900 idle of 12,000 (24%)",
    "00:04:24.109 retry_backoff converged after 3 attempts, no thundering herd",
    "00:04:25.551 dead_letter_redrive page=5/7 redriven=5,120 dropped=24",
    "00:04:26.318 WARN keepalive reaping woke 2× more sockets than the last sweep",
    "00:04:27.880 ioctl backlog=512 on shard=14 (budget 512) — borderline",
    "00:04:28.102 soak-ep-45 ingest accepted conn=12_000 fd=8194",
    "00:04:29.338 dead_letter_redrive page=6/7 redriven=6,400 dropped=27",
    "00:04:30.001 soak-ep-45 p50 holds at 12ms through the window",
    "00:04:31.556 WARN eviction pool saturated: 12,000/12,000 idle=3,204",
    "00:04:32.104 reconnect storm from 19 clients (window 300ms)",
    "00:04:33.318 soak-ep-45 enqueue ok depth=396",
    "00:04:34.550 dead_letter_redrive page=7/7 redriven=7,680 dropped=31 totals: ok=1,284,000",
    "00:04:35.001 soak-ep-45 holding pattern: 12,000 connections, 3,204 idle",
    "00:04:36.772 retry_backoff steady state reached (decay 0.5, jitter ±30%)",
    "00:04:37.318 WARN keepalive reaper behind by 2 sweeps (14,597 candidates)",
    "00:04:38.001 ingest heartbeat loss on 2 of 64 leases",
    "00:04:39.109 soak-ep-45 p99 3.8s steady; p50 12ms; err=0.05",
    "00:04:40.556 totals after 31m: 1,284,000 requests, 12 dropped, 0 crashes",
    "00:04:41.002 reconciliation sweep expected 02:00 (owns staging 02:00-04:00)",
    "00:04:42.318 soak-ep-45 tail closed: log ends here",
    "00:04:43.001 redrive totals: 31 dropped, 19 of them past the keepalive, 12 at the cap",
];

/// The fixture's turn: every cue the stream plays, on the second a scripted `--at` names.
/// The steps before a scene's cut build its still state; the steps after it wait for a
/// script to drive them. `Open` mints the live entry; `Stream` appends into its text part
/// (the block grows downward, nothing above it reflows); `Tool` starts one line; `Out`
/// prints into its output; `EndTool` ends it; `Settle` rests the turn — keys unchanged.
fn live_steps() -> Vec<Cue> {
    vec![
        Cue { at: 0.2, act: Act::Open("Holding the soak at 12,000 connections now") },
        Cue {
            at: 0.6,
            act: Act::Stream("p99 climbed from 190 ms to 3.8 s within nine minutes, all of it inside the enqueue path"),
        },
        Cue {
            at: 1.0,
            act: Act::Stream("— the retry backoff is converging with jitter, but the connection table says the eviction pool saturates first: 12,000 fds against a 65-second keepalive, 2,900 of them idle"),
        },
        Cue { at: 1.4, act: Act::Tool("bash · tail -n 200 /var/log/queue/soak.err") },
        Cue { at: 1.8, act: Act::Out(&SOAK[..5]) },
        Cue { at: 2.6, act: Act::Out(&SOAK[5..16]) },
        Cue {
            at: 3.4,
            act: Act::Stream("The redrive sweep is dropping replies it should have kept. Reading the log to say which pool gives first"),
        },
        Cue { at: 3.8, act: Act::Out(&SOAK[16..40]) },
        Cue { at: 4.6, act: Act::EndTool },
        Cue {
            at: 4.8,
            act: Act::Stream("— one failing pool, one bad keepalive reaper, and a redrive that grew teeth. Named below in one line"),
        },
        Cue { at: 5.2, act: Act::Settle },
    ]
}

/// The turn the fixture answers a fresh message with: on the thread the fixture owns, the
/// message the person sends opens a streamed reply that mints a new live entry and settles.
/// Any other thread: nothing — Jo does not play-act.
pub fn turn(thread: &str) -> Option<(&'static str, Vec<Cue>)> {
    if thread != LIVE_THREAD {
        return None;
    }
    let steps = vec![
        Cue { at: 0.3, act: Act::Open("On it — the soak's log is already under my hand") },
        Cue { at: 0.7, act: Act::Stream("and the redrive sweep is the part I trust least, so I am reading its pages against the keepalive the connection table named") },
        Cue { at: 1.1, act: Act::Tool("bash · grep -c 'dropped=' /var/log/queue/soak.err") },
        Cue { at: 1.5, act: Act::Out(&["31 drops across 7 pages, all past the 65-second keepalive"]) },
        Cue { at: 1.9, act: Act::EndTool },
        Cue { at: 2.1, act: Act::Stream("— I will name the pool in the next line") },
        Cue { at: 2.4, act: Act::Settle },
    ];
    Some(("live-2", steps))
}

/// Arms the live thread's turn, mid-flight: the cut leaves the stream running with its tool
/// open and nothing printed yet — the row's oldest state, one line and a breathing mark.
fn arm_live(state: &mut State) {
    state.thread = LIVE_THREAD.to_string();
    state.cues = Some(Cues::new(LIVE_THREAD, LIVE_ENTRY, live_steps()));
    state.run_cues_until(1.5);
}

/// The live row: a captain mid-stream, its parked crew on the roster, the session near its
/// cap with three messages queued, the rail's half-filled ring on its captain. `--at` past
/// the cut drives the rest of the turn; a plain `--snap` holds this frame forever.
pub fn live_scene(state: &mut State) {
    arm_live(state);
    state.page = Page::Thread;
}

/// The same stream, deeper in: the tool call in flight with all forty lines of its output,
/// clamped to the window's tail and one count — and still one shape.
pub fn live_out_scene(state: &mut State) {
    state.thread = LIVE_THREAD.to_string();
    state.cues = Some(Cues::new(LIVE_THREAD, LIVE_ENTRY, live_steps()));
    state.run_cues_until(4.0);
    state.page = Page::Thread;
}

/// The settled turn: the block that streamed is the block that stays — same keys, same
/// width, the activity mark a dot gone still. Two renders side by side show the settling
/// was not a redraw.
pub fn settled_scene(state: &mut State) {
    state.thread = LIVE_THREAD.to_string();
    state.cues = Some(Cues::new(LIVE_THREAD, LIVE_ENTRY, live_steps()));
    state.run_cues_until(5.3);
    state.page = Page::Thread;
}

/// The ask, on home: Jo's question reading in the company of the plan and the filings, its
/// options inline as quiet text actions — and the rail carrying all three glyphs: the half
/// on the streaming captain, the disc on the one that waits, nothing on the one at rest.
pub fn ask_scene(state: &mut State) {
    arm_live(state);
    state.page = Page::Thread;
    if let Some(ask) = state.snapshot.asks.iter_mut().find(|ask| ask.id == "15f4503e91d50e6e") {
        ask.thread = LIVE_THREAD.to_string();
        ask.captain = "quality-lead".to_string();
    }
}

/// The record: the ask answered three ways — "Approved · bash", "Denied", and the person's
/// own typed words — each in its place, muted, with its time. The rows that answered are
/// the rows that asked.
pub fn answered_scene(state: &mut State) {
    ask_scene(state);
    if let Some(ask) = state
        .snapshot
        .asks
        .iter_mut()
        .find(|ask| ask.id == "15f4503e91d50e6e")
    {
        ask.resolution = AskResolution::Answered {
            answer: "Approve".to_string(),
            at: "10:14".to_string(),
        };
    }
    state.snapshot.asks.push(AskView {
        id: "15f45042ba150e70".to_string(),
        captain: "jo".to_string(),
        thread: "empty-thread".to_string(),
        question: "Allow tool: bash".to_string(),
        detail: Some("Command: sleep 20; echo monkey-late".to_string()),
        options: vec![
            "Approve".to_string(),
            "Approve bash for this session".to_string(),
            "Deny".to_string(),
        ],
        approval: true,
        opened_at: "10:14".to_string(),
        resolution: AskResolution::Answered {
            answer: "Deny".to_string(),
            at: "10:15".to_string(),
        },
        proposal: None,
    });
    state.snapshot.asks.push(AskView {
        id: "16a001f3c2b71e22".to_string(),
        captain: "jo".to_string(),
        thread: "empty-thread".to_string(),
        question: "Which retry cap should the redrive hold?".to_string(),
        detail: None,
        options: Vec::new(),
        approval: false,
        opened_at: "10:16".to_string(),
        resolution: AskResolution::Answered {
            answer: "Hold it at three until the soak ends".to_string(),
            at: "10:17".to_string(),
        },
        proposal: None,
    });
    if let Some(jo) = state
        .snapshot
        .captains
        .iter_mut()
        .find(|captain| captain.id == "jo")
    {
        jo.turn = TurnState::Idle;
        if let Some(thread) = jo.threads.first_mut() {
            thread.live.state = TurnState::Idle;
        }
    }
}

/// The mark's plate: the lockup, every size, both surfaces, the wordmark.
pub fn mark_scene(state: &mut State) {
    state.page = Page::Mark;
}

/// The thread page: the worst conversation, the filings open under it, and the stored plan.
pub fn thread_scene(state: &mut State) {
    state.thread = "worst-thread".to_string();
    state.page = Page::Thread;
    state.expanded = vec!["quality-lead".to_string()];
}

/// The home page: what needs the person, first.
pub fn home_scene(state: &mut State) {
    state.thread = "worst-thread".to_string();
    state.page = Page::Home;
}

pub fn home_add_project_scene(state: &mut State) {
    home_scene(state);
    state.rail_open = true;
    state.add_project_open = true;
    state.project_repo = rune::TextEdit::new("charliemartin0/monkey");
}

/// Fixture for the published /home shape; these rows are not daemon data.
pub fn home_work_fixture_scene(state: &mut State) {
    use crate::state::{AskResolution, AskView, HomeIssue, HomeProject, HomeSuggestion};
    root_conversation(state);
    state.page = Page::Work;
    state.snapshot.home.projects = vec![HomeProject {
        id: "fixture-project".into(), name: "monkey".into(),
        issues: vec![HomeIssue {
            id: "fixture-issue".into(),
            project: "fixture-project".into(),
            qualified_id: "fixture-project/fixture-issue".into(),
            title: "Fix the build".into(),
            status: "in_review".into(),
            priority: Some(crate::state::IssuePriority::High),
            labels: vec!["bug".into()],
            assignee: None,
            dispatch_running: false,
            pull_request: Some("https://github.com/example/monkey/pull/42".into()),
        }],
        recently_completed: Vec::new(),
    }];
    state.snapshot.home.suggestions = vec![
        HomeSuggestion { kind: "unworked_issue".into(), project: "fixture-project".into(), issue: "fixture-issue".into(), ask: "fixture-idle".into() },
        HomeSuggestion { kind: "failing_check".into(), project: "fixture-project".into(), issue: "fixture-issue".into(), ask: "fixture-check".into() },
    ];
    state.snapshot.asks = [
        ("fixture-idle", "Who should work on this issue?", vec!["Assign a bot", "Leave it"]),
        ("fixture-check", "The linked check failed.", vec!["Investigate", "Leave it"]),
    ].into_iter().map(|(id, question, options)| AskView {
        id: id.into(), captain: "monkey".into(), thread: "monkey-thread".into(),
        question: question.into(), detail: None, options: options.into_iter().map(str::to_string).collect(),
        approval: false, opened_at: String::new(), resolution: AskResolution::Open, proposal: None,
    }).collect();
}

pub fn home_dashboard_fixture_scene(state: &mut State) {
    home_work_fixture_scene(state);
    state.page = Page::Home;
    state.rail_open = true;
}

/// The Home mission-control fixture: real wire-shaped asks, proposals, live `works[]`,
/// settled and failed dispatch records, a project with issues, sessions and a down engine.
/// Everything is typed data, not daemon state.
pub fn home_mission_fixture_scene(state: &mut State) {
    use crate::state::{
        ConversationPull, ConversationResult, DispatchProgress, HomeIssue, HomeProject, HomeWork,
        LiveToolView, RecentlyCompletedIssue,
    };
    root_conversation(state);
    state.page = Page::Home;
    state.rail_open = false;
    state.engine = crate::engine::EngineConfig::from_config(&serde_json::json!({
        "kind": "omp",
        "label": "omp",
        "status": "error",
        "detail": "omp 19.6.1 was not found on PATH",
        "engines": []
    }));
    state.snapshot.project_names = vec![("brk1".to_string(), "monkey".to_string())];

    let open_ask = AskView {
        id: "mission-check".into(),
        captain: "monkey".into(),
        thread: "monkey-thread".into(),
        question: "The linked check failed on the release branch. Investigate it?".into(),
        detail: Some("checks / release · pnpm test".into()),
        options: vec!["Investigate".into(), "Leave it".into()],
        approval: false,
        opened_at: "14:28".into(),
        resolution: AskResolution::Open,
        proposal: None,
    };
    let proposal = proposal_ask(citations()[..2].to_vec(), None);
    let decided = AskView {
        id: "mission-decided".into(),
        captain: "monkey".into(),
        thread: "monkey-thread".into(),
        question: "Who should work on the follow-up issue?".into(),
        detail: None,
        options: vec!["Assign a bot".into(), "Leave it".into()],
        approval: false,
        opened_at: "14:12".into(),
        resolution: AskResolution::Answered {
            answer: "Leave it".into(),
            at: "14:14".into(),
        },
        proposal: None,
    };
    let proposal_view = proposal.proposal.clone().expect("the proposal the ask carries");
    state.snapshot.asks = vec![open_ask, proposal, decided];

    let active_dispatch = ConversationDispatch {
        id: "d-active".into(),
        bot: "quality-lead".into(),
        thread: Some("monkey-thread".into()),
        project: "brk1".into(),
        assignment: "Ground the retry backoff against the soak log".into(),
        state: "running".into(),
        at: "14:26".into(),
        cost: "$0.41".into(),
        progress: Some(DispatchProgress {
            text: "Reading crates/queue/src/retry.rs and the worker.".into(),
            tools: vec!["read".into(), "grep".into()],
        }),
        ..ConversationDispatch::default()
    };
    let settled_dispatch = ConversationDispatch {
        id: "d-settled".into(),
        bot: "quality-lead".into(),
        thread: Some("monkey-thread".into()),
        project: "brk1".into(),
        assignment: "Review the queue worker before release.".into(),
        state: "settled".into(),
        at: "14:21".into(),
        cost: "$0.37".into(),
        result: Some(ConversationResult {
            summary: "Reviewed the queue worker and updated the retry policy.".into(),
            changed: vec![
                "crates/queue/src/retry.rs".into(),
                "crates/queue/src/worker.rs".into(),
                "tests/retry.rs".into(),
                "docs/retries.md".into(),
                "README.md".into(),
            ],
            findings: vec![
                "Retries now use bounded jitter.".into(),
                "No messages were lost in the fixture.".into(),
            ],
            questions: vec!["Should staging use the same limit?".into()],
            report: Some("The retry path was examined from ingestion through recovery.".into()),
            evidence: Vec::new(),
        }),
        ..ConversationDispatch::default()
    };
    let failed_dispatch = ConversationDispatch {
        id: "d-failed".into(),
        bot: "py-lines".into(),
        thread: None,
        project: "brk1".into(),
        assignment: "Count the diff lines for the release note.".into(),
        state: "failed".into(),
        at: "13:58".into(),
        cost: "$0.08".into(),
        reason: Some("The engine exited before the work began.".into()),
        ..ConversationDispatch::default()
    };
    let landed_dispatch = ConversationDispatch {
        id: "d-landed".into(),
        bot: "quality-lead".into(),
        thread: Some("monkey-thread".into()),
        project: "brk1".into(),
        assignment: "Summarize the soak run.".into(),
        state: "settled".into(),
        at: "12:10".into(),
        cost: "$0.22".into(),
        applied: true,
        issue: Some("fixture-issue".into()),
        pull: Some(ConversationPull {
            url: "https://github.com/example/monkey/pull/7".into(),
            number: 7,
        }),
        result: Some(ConversationResult {
            summary: "Summarized the soak run and opened a draft.".into(),
            ..ConversationResult::default()
        }),
        ..ConversationDispatch::default()
    };
    let done_applied_dispatch = ConversationDispatch {
        id: "d-done-applied".into(),
        bot: "py-lines".into(),
        thread: Some("py-thread".into()),
        project: "brk1".into(),
        assignment: "Apply the soak summary to the release note.".into(),
        state: "settled".into(),
        at: "13:42".into(),
        cost: "$0.19".into(),
        applied: true,
        issue: Some("fixture-done-b2c4".into()),
        result: Some(ConversationResult {
            summary: "Applied the soak summary to the release note.".into(),
            ..ConversationResult::default()
        }),
        ..ConversationDispatch::default()
    };

    state.snapshot.home = HomeView {
        root_bot: "monkey".into(),
        root_catch_up: "Two asks are waiting, a dispatch is running, and one run failed to start.".into(),
        root_updated: "14:31".into(),
        needs_asks: vec!["mission-check".into(), "ask-prop-1".into()],
        proposals: vec![proposal_view],
        changed_bots: Vec::new(),
        changed_dispatches: vec![
            settled_dispatch,
            active_dispatch.clone(),
            failed_dispatch,
            landed_dispatch,
            done_applied_dispatch,
        ],
        changed_plans: Vec::new(),
        threads: vec![
            ThreadBrief {
                id: "monkey-thread".into(),
                bot: "monkey".into(),
                bot_kind: BotKind::Root,
                project: None,
                status: TurnState::Working,
                open_asks: 2,
                last_at: "14:31".into(),
                last_text: "Two asks are waiting and a dispatch is running.".into(),
            },
            ThreadBrief {
                id: "worst-thread".into(),
                bot: "quality-lead".into(),
                bot_kind: BotKind::Project,
                project: Some("brk1".into()),
                status: TurnState::Working,
                open_asks: 0,
                last_at: "14:29".into(),
                last_text: "Reading the queue worker and retry policy.".into(),
            },
            ThreadBrief {
                id: "py-thread".into(),
                bot: "py-lines".into(),
                bot_kind: BotKind::Specialist,
                project: Some("brk1".into()),
                status: TurnState::Idle,
                open_asks: 0,
                last_at: "11:48".into(),
                last_text: "Parked at 04:12 — 12,401 lines grounded.".into(),
            },
        ],
        projects: vec![HomeProject {
            id: "brk1".into(),
            name: "monkey".into(),
            issues: vec![
                HomeIssue {
                    id: "fixture-issue".into(),
                    project: "brk1".into(),
                    qualified_id: "brk1/fixture-issue".into(),
                    title: "Fix the build".into(),
                    status: "in_review".into(),
                    assignee: Some("quality-lead".into()),
                    dispatch_running: false,
                    pull_request: Some("https://github.com/example/monkey/pull/42".into()),
                    priority: Some(crate::state::IssuePriority::High),
                    labels: vec!["bug".into(), "ui".into()],
                },
                HomeIssue {
                    id: "fixture-retry".into(),
                    project: "brk1".into(),
                    qualified_id: "brk1/fixture-retry".into(),
                    title: "Bound the retry backoff".into(),
                    status: "in_progress".into(),
                    assignee: None,
                    dispatch_running: true,
                    pull_request: None,
                    priority: None,
                    labels: Vec::new(),
                },
            ],
            recently_completed: vec![
                RecentlyCompletedIssue {
                    id: "fixture-done-7f3a".into(),
                    title: "Bound the retry backoff and document the cap".into(),
                    status: "done".into(),
                    completed_at: "2026-12-18T14:18:00Z".into(),
                    assignee: Some("quality-lead".into()),
                    pull_request: Some(FIXTURE_PULL_URL.into()),
                },
                RecentlyCompletedIssue {
                    id: "fixture-done-b2c4".into(),
                    title: "Summarize the weekly soak run for the release note".into(),
                    status: "done".into(),
                    completed_at: "2026-12-18T13:42:00Z".into(),
                    assignee: Some("py-lines".into()),
                    pull_request: None,
                },
                RecentlyCompletedIssue {
                    id: "fixture-done-c9d1".into(),
                    title: "Retire the old queue flag".into(),
                    status: "done".into(),
                    completed_at: "2026-12-18T12:05:00Z".into(),
                    assignee: Some("jo".into()),
                    pull_request: None,
                },
                RecentlyCompletedIssue {
                    id: "fixture-done-d4e5".into(),
                    title: "Keep the nightly sweep under its lease".into(),
                    status: "done".into(),
                    completed_at: "2026-12-18T11:30:00Z".into(),
                    assignee: Some("quality-lead".into()),
                    pull_request: Some(FIXTURE_SECOND_PULL_URL.into()),
                },
            ],
        }],
        suggestions: Vec::new(),
    };
    state.home_pulls = home_pull_statuses_fixture();
    let turn_tools = vec![
        LiveToolView {
            call: "mission-turn-bash-1".into(),
            name: "bash".into(),
            summary: "cargo test -p queue".into(),
            tail: vec!["test result: ok. 24 passed".into()],
            lines: 12,
            done: true,
            duration_ms: None,
            exit_code: None,
            status: None,
        },
        LiveToolView {
            call: "mission-turn-read-1".into(),
            name: "read".into(),
            summary: "crates/queue/src/retry.rs".into(),
            tail: vec!["let limit = backoff_limit();".into()],
            lines: 40,
            done: false,
            duration_ms: None,
            exit_code: None,
            status: None,
        },
    ];
    state.snapshot.home_works = vec![
        HomeWork {
            thread: "worst-thread".into(),
            bot: "quality-lead".into(),
            project: Some("brk1".into()),
            entry: "live-mission-turn".into(),
            work: None,
            thinking: "The soak log shows the retry backoff saturating at the second attempt, so the limit should stay where it is.".into(),
            text: "Reading the queue worker and retry policy before I summarize the throughput run.".into(),
            tools: turn_tools,
            streaming: true,
            settled: false,
            steps: Some(4),
            last_tool: Some("read".into()),
            last_activity: Some("14:31".into()),
            dispatch: None,
            started_at: start_seconds_ago(71 * 60 + 8),
            thinking_blocks: Vec::new(),
        },
        HomeWork {
            thread: "monkey-thread".into(),
            bot: "quality-lead".into(),
            project: Some("brk1".into()),
            entry: "live-mission-dispatch".into(),
            work: Some("d-active".into()),
            thinking: "Checking the retry paths in the worker.".into(),
            text: "Reading crates/queue/src/retry.rs and the worker.".into(),
            tools: vec![
                LiveToolView {
                    call: "mission-dispatch-read".into(),
                    name: "read".into(),
                    summary: "crates/queue/src/retry.rs".into(),
                    tail: vec!["pub fn retry_limit() -> u8 { 3 }".into()],
                    lines: 21,
                    done: false,
                    duration_ms: None,
                    exit_code: None,
                    status: None,
                },
            ],
            streaming: true,
            settled: false,
            steps: Some(2),
            last_tool: Some("read".into()),
            last_activity: Some("14:31".into()),
            dispatch: Some(active_dispatch),
            started_at: None,
            thinking_blocks: Vec::new(),
        },
    ];
}

/// The same dashboard with the bots rail open, for the paired rail renders.
pub fn home_mission_open_scene(state: &mut State) {
    home_mission_fixture_scene(state);
    state.rail_open = true;
}

/// The Home inbox populated with every card kind the window draws: a proposal ask, an option
/// ask, a free-text ask (empty options), and a decided ask — each attributed to its bot and
/// carrying a clock reading, so the card renders and tests compare against the same four rows.
pub fn home_inbox_cards_fixture(state: &mut State) {
    use crate::state::AskResolution;
    home_mission_fixture_scene(state);
    state.snapshot.asks.insert(
        2,
        AskView {
            id: "mission-free".into(),
            captain: "quality-lead".into(),
            thread: "worst-thread".into(),
            question: "Which retry cap should the redrive hold?".into(),
            detail: Some("soak run · 12,000 connections".into()),
            options: Vec::new(),
            approval: false,
            opened_at: "14:24".into(),
            resolution: AskResolution::Open,
            proposal: None,
        },
    );
    if let Some(decided) = state
        .snapshot
        .asks
        .iter_mut()
        .find(|ask| ask.id == "mission-decided")
    {
        decided.captain = "jo".into();
        decided.thread = "empty-thread".into();
    }
    state.snapshot.home.needs_asks = vec![
        "ask-prop-1".into(),
        "mission-check".into(),
        "mission-free".into(),
    ];
    state.snapshot.home.root_catch_up =
        "A proposal, an option ask and a free-text ask are open; one ask is decided.".into();
}

pub fn bot_inbox_fixture_scene(state: &mut State) {
    home_mission_fixture_scene(state);
    state.rail_open = false;
    let bot = "quality-lead";
    let ask = AskView {
        id: "bot-inbox-fixture-ask".into(),
        captain: bot.into(),
        thread: "worst-thread".into(),
        question: "Which retry cap should the redrive hold?".into(),
        detail: Some("The parent bot will decide this question.".into()),
        options: vec!["Three".into(), "Five".into()],
        approval: false,
        opened_at: "14:24".into(),
        resolution: crate::state::AskResolution::Open,
        proposal: None,
    };
    state.page = crate::state::Page::BotInbox(bot.into());
    state.bot_inbox = Some((bot.into(), Some(Ok(crate::state::BotInboxView {
        bot: bot.into(),
        kind: "specialist".into(),
        completions: vec![crate::state::BotInboxCompletion {
            revision: 2,
            dispatch: crate::state::ConversationDispatch {
                id: "bot-inbox-fixture-work".into(), bot: bot.into(), state: "settled".into(),
                assignment: "Harden retry handling".into(),
                result: Some(crate::state::ConversationResult {
                    summary: "The retry test passed.".into(),
                    evidence: vec![crate::evidence::EvidenceItem {
                        index: 0, kind: crate::evidence::EvidenceKind::Note, label: "Test output".into(),
                        size: None, body: crate::evidence::EvidenceBody::Inline("The retry test passed.".into()),
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            },
            evidence: vec![crate::state::BriefingEvidence { label: "Test output".into(), available: true }],
        }],
        asks: vec![crate::state::BotInboxRow {
            bot: bot.into(),
            thread: "worst-thread".into(),
            project: Some("project".into()),
            audience: "parent".into(),
            actionable: false,
            ask,
        }],
    }))));
}

pub fn home_briefing_fixture_scene(state: &mut State) {
    use crate::state::{BriefingCompletion, BriefingEvidence, ConversationDispatch, ConversationResult, GroundedBriefing};
    home_mission_fixture_scene(state);
    state.briefing = Some(Ok(GroundedBriefing {
        generated_at: "2026-12-21T10:00:00Z".into(),
        active: vec![ConversationDispatch {
            id: "fixture-active".into(), state: "running".into(),
            assignment: "Investigate retry failures".into(), ..Default::default()
        }],
        completed: vec![BriefingCompletion {
            dispatch: ConversationDispatch {
                id: "fixture-settled".into(), state: "settled".into(),
                assignment: "Harden retry handling".into(),
                result: Some(ConversationResult {
                    summary: "The retry cap is covered by the recorded test.".into(),
                    evidence: vec![crate::evidence::EvidenceItem {
                        index: 0, kind: crate::evidence::EvidenceKind::Note, label: "Test output".into(),
                        size: None, body: crate::evidence::EvidenceBody::Inline("The retry test passed.".into()),
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            },
            issue_title: Some("Harden retry handling".into()),
            evidence: vec![BriefingEvidence { label: "Test output".into(), available: true }],
        }],
    }));
}

fn digest_fixture_record(
    bot: &str,
    scope: &str,
    lines: Vec<crate::state::DigestLine>,
    suggestions: Vec<crate::state::DigestSuggestion>,
) -> crate::state::DigestRecord {
    use crate::state::{
        DigestCoverage, DigestDropped, DigestModelCoverage, DigestPullCoverage, DigestRecord,
    };
    DigestRecord {
        digest_version: 1,
        bot: bot.into(),
        kind: if scope == "root" { "root".into() } else { "specialist".into() },
        scope: scope.into(),
        generated_at: "2026-12-21T09:00:00Z".into(),
        input_at: "2026-12-21T08:59:57Z".into(),
        input_fingerprint: "sha256-fixture".into(),
        regenerated: None,
        lines,
        suggestions,
        coverage: DigestCoverage {
            state_status: Some("ok".into()),
            state_read_at: Some("2026-12-21T08:59:57Z".into()),
            model: Some(DigestModelCoverage {
                model: "fixture-model".into(),
                generated_ms: 4210,
            }),
            github_pulls: Some(DigestPullCoverage {
                read: "cache_only".into(),
                cached_rows: 2,
                unknown_refs: 1,
            }),
            dropped: DigestDropped::default(),
            limitations: vec![
                "Recorded pull status is cache-only and never implies readiness or merge.".into(),
                "Child-addressed asks are summarized for the parent, never answerable here.".into(),
            ],
        },
    }
}

fn digest_fixture_slot(
    view: crate::state::BotDigestView,
) -> crate::state::BotDigestSlot {
    crate::state::BotDigestSlot {
        view: Some(Ok(view)),
        ..Default::default()
    }
}

fn home_digest_record() -> crate::state::DigestRecord {
    use crate::state::{DigestLine, DigestLineKind, DigestSuggestion, DigestSuggestionKind, DigestSuggestionTarget};
    digest_fixture_record(
        "monkey",
        "root",
        vec![
            DigestLine {
                kind: DigestLineKind::Attention,
                text: "The release check failed and asks whether to investigate.".into(),
                refs: vec!["ask:mission-check".into()],
            },
            DigestLine {
                kind: DigestLineKind::Fact,
                text: "The queue-worker review settled with a recorded result.".into(),
                refs: vec!["dispatch:d-settled".into()],
            },
            DigestLine {
                kind: DigestLineKind::Fact,
                text: "The soak summary opened recorded draft #7; its status is unknown here.".into(),
                refs: vec!["dispatch:d-landed".into(), "pull:https://github.com/example/monkey/pull/7".into()],
            },
        ],
        vec![
            DigestSuggestion {
                kind: DigestSuggestionKind::AnswerAsk,
                target: DigestSuggestionTarget::Ask("mission-check".into()),
                title: "Decide whether to investigate the failed check".into(),
                detail: Some("The raw ask carries the actual options below.".into()),
                refs: vec!["ask:mission-check".into()],
            },
            DigestSuggestion {
                kind: DigestSuggestionKind::ReadResult,
                target: DigestSuggestionTarget::Dispatch("d-settled".into()),
                title: "Read the queue-worker review result".into(),
                detail: None,
                refs: vec!["dispatch:d-settled".into()],
            },
            DigestSuggestion {
                kind: DigestSuggestionKind::CheckPull,
                target: DigestSuggestionTarget::Pull("https://github.com/example/monkey/pull/7".into()),
                title: "Open recorded draft #7".into(),
                detail: Some("This opens the existing pull view; status is fetched there.".into()),
                refs: vec!["pull:https://github.com/example/monkey/pull/7".into()],
            },
        ],
    )
}

fn root_digest_inbox_fixture(state: &mut State) {
    use crate::state::{
        BotInboxCompletion, BotInboxRow, BotInboxView, ConversationDispatch, ConversationResult,
    };
    let asks = state
        .snapshot
        .asks
        .iter()
        .filter(|ask| ask.captain == "monkey" && ask.resolution == crate::state::AskResolution::Open)
        .cloned()
        .map(|ask| BotInboxRow {
            bot: "monkey".into(),
            thread: "monkey-thread".into(),
            project: None,
            audience: "person".into(),
            actionable: true,
            ask,
        })
        .collect();
    state.bot_inbox = Some((
        "monkey".into(),
        Some(Ok(BotInboxView {
            bot: "monkey".into(),
            kind: "root".into(),
            asks,
            completions: vec![BotInboxCompletion {
                revision: 5,
                dispatch: ConversationDispatch {
                    id: "d-settled".into(),
                    bot: "quality-lead".into(),
                    state: "settled".into(),
                    assignment: "Review the queue worker before release.".into(),
                    result: Some(ConversationResult {
                        summary: "Reviewed the queue worker and updated the retry policy.".into(),
                        ..ConversationResult::default()
                    }),
                    ..ConversationDispatch::default()
                },
                evidence: Vec::new(),
            }],
        })),
    ));
    state.home_decision_initialized = true;
    state.home_decision = Some(("monkey".into(), "mission-check".into()));
}

pub fn home_digest_fixture_scene(state: &mut State) {
    use crate::state::{BotDigestView, DigestGeneration, DigestStaleness};
    home_mission_fixture_scene(state);
    root_digest_inbox_fixture(state);
    state.digests.insert(
        "monkey".into(),
        digest_fixture_slot(BotDigestView {
            digest: Some(home_digest_record()),
            stale: Some(DigestStaleness::Unchanged),
            generated: DigestGeneration { available: true, note: None },
        }),
    );
}

pub fn home_digest_stale_fixture_scene(state: &mut State) {
    use crate::state::{BotDigestView, DigestGeneration, DigestStaleness};
    home_mission_fixture_scene(state);
    root_digest_inbox_fixture(state);
    let mut record = home_digest_record();
    record.coverage.dropped = crate::state::DigestDropped {
        lines: 1,
        suggestions: 0,
        unresolved_refs: 2,
        kinds: vec!["fact".into()],
    };
    state.digests.insert(
        "monkey".into(),
        digest_fixture_slot(BotDigestView {
            digest: Some(record),
            stale: Some(DigestStaleness::Changed),
            generated: DigestGeneration { available: true, note: None },
        }),
    );
}

pub fn home_digest_unavailable_fixture_scene(state: &mut State) {
    use crate::state::{BotDigestView, DigestGeneration};
    home_mission_fixture_scene(state);
    root_digest_inbox_fixture(state);
    state.digests.insert(
        "monkey".into(),
        digest_fixture_slot(BotDigestView {
            digest: None,
            stale: None,
            generated: DigestGeneration {
                available: false,
                note: Some("no model endpoint configured".into()),
            },
        }),
    );
}

pub fn bot_inbox_digest_fixture_scene(state: &mut State) {
    use crate::state::{
        BotDigestView, DigestGeneration, DigestLine, DigestLineKind, DigestStaleness,
        DigestSuggestion, DigestSuggestionKind, DigestSuggestionTarget,
    };
    bot_inbox_fixture_scene(state);
    let record = digest_fixture_record(
        "quality-lead",
        "bot",
        vec![
            DigestLine {
                kind: DigestLineKind::Attention,
                text: "A parent-addressed ask is waiting for the parent bot.".into(),
                refs: vec!["ask:bot-inbox-fixture-ask".into()],
            },
            DigestLine {
                kind: DigestLineKind::Fact,
                text: "Harden retry handling settled with recorded test evidence.".into(),
                refs: vec!["dispatch:bot-inbox-fixture-work".into()],
            },
        ],
        vec![
            DigestSuggestion {
                kind: DigestSuggestionKind::AckCompletion,
                target: DigestSuggestionTarget::Dispatch("bot-inbox-fixture-work".into()),
                title: "Acknowledge the completed retry work".into(),
                detail: Some("Acknowledgement uses the fresh inbox revision, not the digest.".into()),
                refs: vec!["dispatch:bot-inbox-fixture-work".into()],
            },
            DigestSuggestion {
                kind: DigestSuggestionKind::ReadResult,
                target: DigestSuggestionTarget::Dispatch("bot-inbox-fixture-work".into()),
                title: "Read the retry test evidence".into(),
                detail: None,
                refs: vec!["dispatch:bot-inbox-fixture-work".into()],
            },
            DigestSuggestion {
                kind: DigestSuggestionKind::OpenThread,
                target: DigestSuggestionTarget::Thread("worst-thread".into()),
                title: "Open the retry conversation".into(),
                detail: None,
                refs: vec!["thread:worst-thread".into()],
            },
        ],
    );
    state.digests.insert(
        "quality-lead".into(),
        digest_fixture_slot(BotDigestView {
            digest: Some(record),
            stale: Some(DigestStaleness::Unchanged),
            generated: DigestGeneration { available: true, note: None },
        }),
    );
}

/// The attention fixture: the mission Home with the rail open, a bot working with unread
/// activity, a bot waiting with unread activity, and a bot working with nothing unread. The
/// paired render shows the old rail marks beside the new unread roll-up and both together.
pub fn attention_rail_fixture_scene(state: &mut State) {
    home_mission_fixture_scene(state);
    state.rail_open = true;
    if let Some(py) = state.snapshot.home.threads.iter_mut().find(|brief| brief.id == "py-thread") {
        py.status = TurnState::Working;
    }
    state.snapshot.unread.insert(
        "worst-thread".into(),
        crate::attention::Unread::new(true, 2),
    );
    state.snapshot.unread.insert(
        "empty-thread".into(),
        crate::attention::Unread::new(true, 1),
    );
    state.snapshot.unread.insert(
        "monkey-thread".into(),
        crate::attention::Unread::new(true, 4),
    );
}

/// The thread-row fixture: the Work page's sessions and the conversation tabs, with one
/// unread-only thread, one working-only thread and one waiting thread with unread activity.
pub fn attention_threads_fixture_scene(state: &mut State) {
    home_work_fixture_scene(state);
    state.rail_open = true;
    if let Some(py) = state.snapshot.home.threads.iter_mut().find(|brief| brief.id == "py-thread") {
        py.status = TurnState::Working;
    }
    if !state.snapshot.home.threads.iter().any(|brief| brief.id == "empty-thread") {
        state.snapshot.home.threads.push(ThreadBrief {
            id: "empty-thread".into(),
            bot: "jo".into(),
            bot_kind: BotKind::Specialist,
            project: Some("brk1".into()),
            status: TurnState::Idle,
            open_asks: 0,
            last_at: "11:12".into(),
            last_text: "Second pair of eyes on the numbers.".into(),
        });
    }
    state.conversation_tabs = vec![
        "worst-thread".into(),
        "empty-thread".into(),
        "live-thread".into(),
    ];
    state.thread = "worst-thread".into();
    state.snapshot.unread.insert(
        "worst-thread".into(),
        crate::attention::Unread::new(true, 2),
    );
    state.snapshot.unread.insert(
        "empty-thread".into(),
        crate::attention::Unread::new(true, 1),
    );
}

/// The decided-ask fixture: the Inbox cards with one answered ask and one declined ask whose
/// decision times the old wire could only approximate with the opening clock.
pub fn attention_ask_fixture_scene(state: &mut State) {
    home_inbox_cards_fixture(state);
    state.rail_open = false;
    if let Some(decided) = state
        .snapshot
        .asks
        .iter_mut()
        .find(|ask| ask.id == "mission-decided")
    {
        decided.opened_at = "14:12".into();
        decided.resolution = AskResolution::Answered {
            answer: "Leave it".into(),
            at: "2026-12-18T14:14:00.123Z".into(),
        };
    }
    state.snapshot.asks.push(AskView {
        id: "mission-declined".into(),
        captain: "monkey".into(),
        thread: "monkey-thread".into(),
        question: "Should the nightly sweep open a pull request?".into(),
        detail: None,
        options: vec!["Open a PR".into(), "Skip".into()],
        approval: false,
        opened_at: "14:16".into(),
        resolution: AskResolution::Declined {
            at: "2026-12-18T14:18:00.456Z".into(),
        },
        proposal: None,
    });
    state.snapshot.home.root_catch_up =
        "The release questions are answered; one follow-up sweep decision is declined.".into();
}

/// The Home proposal-row fixture: a proposal listed apart from the asks, with its own bot and
/// creation time in the wire's row.
pub fn attention_proposal_fixture_scene(state: &mut State) {
    home_mission_fixture_scene(state);
    state.rail_open = false;
    state.snapshot.asks.clear();
    state.snapshot.home.needs_asks.clear();
    state.snapshot.home.proposals = vec![ProposalView {
        id: "prop-home-row".into(),
        ask: "ask-detached".into(),
        bot: Some("jo".into()),
        created_at: "2026-12-18T14:26:00.123Z".into(),
        name: "Release helper".into(),
        charter: PROPOSAL_CHARTER.into(),
        evidence: citations()[..2].to_vec(),
        state: ProposalState::Open,
        pattern: "release".into(),
    }];
    state.snapshot.home.root_catch_up =
        "A bot is proposed for the release notes. Accept or decline it in the inbox.".into();
}

/// FIXTURE DATA: Home holding its last reading while monkeyd cannot be read. The window-level
/// banner says so; live work on the page reads unconfirmed instead of working.
pub fn daemon_disconnected_home_scene(state: &mut State) {
    home_mission_fixture_scene(state);
    state.daemon_offline = true;
    state.error = None;
    state.error_of_command = false;
}

/// FIXTURE DATA: a worker's live row held across a disconnect, marked unconfirmed, with the
/// failed send's words restored to the composer draft and its error still readable.
pub fn daemon_disconnected_worker_scene(state: &mut State) {
    thinking_fixture_scene(state);
    state.daemon_offline = true;
    state.error = Some("could not talk to monkeyd: Connection refused (os error 111)".into());
    state.error_of_command = true;
    state.draft = rune::TextEdit::new("Keep the soak running; tell me when the pool clears.");
}

/// FIXTURE DATA: the same conversation after monkeyd restarts and answers a settled, empty
/// live route. The banner is gone, the stale live row is cleared, and the draft is still there.
pub fn daemon_reconnected_scene(state: &mut State) {
    thinking_fixture_scene(state);
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "thinking-thread")
    {
        thread.live = LiveView::default();
    }
    if let Some(captain) = state
        .snapshot
        .captains
        .iter_mut()
        .find(|captain| captain.id == "quality-lead")
    {
        captain.turn = TurnState::Idle;
    }
    state.daemon_offline = false;
    state.error = None;
    state.error_of_command = false;
    state.draft = rune::TextEdit::new("Keep the soak running; tell me when the pool clears.");
}

/// Home with nothing waiting, nothing running, nothing settled and the engine ready.
pub fn home_mission_empty_fixture_scene(state: &mut State) {
    root_conversation(state);
    state.page = Page::Home;
    state.rail_open = false;
    state.engine = crate::engine::EngineConfig::from_config(&serde_json::json!({
        "kind": "omp",
        "label": "omp",
        "status": "ok",
        "detail": null,
        "engines": []
    }));
    state.snapshot.home = HomeView {
        root_bot: "monkey".into(),
        root_catch_up: "Nothing has changed since you were last here.".into(),
        root_updated: "14:31".into(),
        needs_asks: Vec::new(),
        proposals: Vec::new(),
        changed_bots: Vec::new(),
        changed_dispatches: Vec::new(),
        changed_plans: Vec::new(),
        threads: Vec::new(),
        projects: Vec::new(),
        suggestions: Vec::new(),
    };
    state.snapshot.asks.clear();
    state.snapshot.home_works.clear();
    state.snapshot.project_names.clear();
    state.home_pulls.clear();
}

pub fn home_mission_empty_open_scene(state: &mut State) {
    home_mission_empty_fixture_scene(state);
    state.rail_open = true;
}

/// A dispatch filed by `monkeyd dispatch new`: the daemon holds it, and no turn of the
/// conversation carries its id. It reads at the end of the thread, in the same language.
fn cli_dispatch_scene(state: &mut State, status: &str) {
    use crate::state::ConversationDispatch;
    state.page = Page::Thread;
    state.thread = "monkey-thread".into();
    state.rail_open = false;
    let dispatch = ConversationDispatch {
        id: "01m9wd0000".into(), bot: "quality-lead".into(), project: "brk1".into(),
        state: status.into(),
        reason: (status == "failed")
            .then(|| "The engine exited before the work began.".into()),
        result: None,
        ..ConversationDispatch::default()
    };
    let thread = ThreadView {
        id: "monkey-thread".into(), title: String::new(),
        entries: vec![
            EntryView { id: "person".into(), role: "person".into(),
                parts: vec![PartView::Text("Review the queue worker before release.".into())] ,
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
            EntryView { id: "turn".into(), role: "captain".into(),
                parts: vec![PartView::Text("I’ll look at it after lunch.".into())] ,
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
        ],
        live: LiveView { dispatches: [(dispatch.id.clone(), dispatch)].into_iter().collect(), ..Default::default() },
    };
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(), name: "monkey".into(), turn: TurnState::Idle, threads: vec![thread],
    });
}

pub fn dispatch_cli_running_scene(s: &mut State) { cli_dispatch_scene(s, "running"); }
pub fn dispatch_cli_failed_scene(s: &mut State) { cli_dispatch_scene(s, "failed"); }

fn dispatch_scene(state: &mut State, status: &str, long: bool) {
    use crate::state::{ConversationDispatch, ConversationResult};
    state.page = Page::Thread;
    state.thread = "monkey-thread".into();
    state.rail_open = false;
    let result = (status == "settled").then(|| ConversationResult {
        summary: "Reviewed the queue worker and updated the retry policy.".into(),
        changed: vec!["crates/queue/src/retry.rs".into(), "crates/queue/src/worker.rs".into(),
            "tests/retry.rs".into(), "docs/retries.md".into(), "README.md".into()],
        findings: if long { vec![
            "Retries now use bounded jitter.".into(), "The queue drains after reconnecting.".into(),
            "The lease remains valid during a retry.".into(), "No messages were lost in the fixture.".into(),
            "The staging limit still needs a follow-up.".into(),
        ] } else { vec!["No messages were lost in the fixture.".into()] },
        questions: vec!["Should staging use the same limit?".into()],
        report: long.then(|| "The retry path was examined from ingestion through recovery. ".repeat(30)),
        evidence: Vec::new(),
    });
    let dispatch = ConversationDispatch {
        id: "dispatch-1".into(), bot: "quality-lead".into(), thread: Some("monkey-thread".into()),
        project: "brk1".into(), assignment: "Review the queue worker before release.".into(),
        at: "14:26".into(), cost: "$0.41".into(),
        state: status.into(), result,
        branch: (status == "settled").then(|| "feat/queue-retry".into()),
        applied: false,
        issue: None,
        issue_qualified_id: None,
        pull: None,
        progress: None,
        reason: match status {
            "failed" => Some("The worker could not start in the project folder.".into()),
            "cancelled" => Some("The work was stopped before it finished.".into()),
            _ => None,
        },
        timeout_recovery: false,
        recovery_choices: Vec::new(),

        route: None,
        duration_ms: None,
    };
    let thread = ThreadView {
        id: "monkey-thread".into(), title: String::new(),
        entries: vec![
            EntryView { id: "person".into(), role: "person".into(),
                parts: vec![PartView::Text("Review the queue worker before release.".into())] ,
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
            EntryView { id: "turn".into(), role: "captain".into(),
                parts: vec![PartView::Text("I’ve asked for a review.".into()), PartView::Tool {
                    call: "call-1".into(), name: "monkey.dispatch".into(), command: String::new(),
                    output: vec![r#"{"id":"dispatch-1","state":"queued"}"#.into()], done: true,
                    exit_code: None, duration_ms: None,
                    status: None,
                }] ,
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
        ],
        live: LiveView { dispatches: [(dispatch.id.clone(), dispatch)].into_iter().collect(), ..Default::default() },
    };
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(), name: "monkey".into(), turn: TurnState::Idle, threads: vec![thread],
    });
}

pub fn dispatch_running_scene(s: &mut State) { dispatch_scene(s, "running", false); }
pub fn dispatch_settled_scene(s: &mut State) { dispatch_scene(s, "settled", false); }
pub fn dispatch_long_scene(s: &mut State) { dispatch_scene(s, "settled", true); }
pub fn dispatch_long_open_scene(s: &mut State) {
    dispatch_long_scene(s);
    s.expanded_tools.push("part-turn-1-report".into());
}
pub fn dispatch_failed_scene(s: &mut State) { dispatch_scene(s, "failed", false); }
pub fn dispatch_cancelled_scene(s: &mut State) { dispatch_scene(s, "cancelled", false); }

/// A fixture working start: the duration reads 19s on the first frame and ticks with the
/// wall clock, the same way the wire's real started_at does.
fn start_seconds_ago(seconds: u64) -> Option<u64> {
    Some(crate::state::now_ms().saturating_sub(seconds * 1000))
}

/// One stored tool entry as the engine writes it: its name, its one-line summary and the
/// output lines it kept.
fn tool_entry(id: &str, name: &str, summary: &str, output: &[&str]) -> EntryView {
    EntryView {
        id: id.into(),
        role: "captain".into(),
        parts: vec![PartView::Tool {
            call: format!("call-{id}"),
            name: name.into(),
            command: format!("{name} · {summary}"),
            output: output.iter().map(|line| line.to_string()).collect(),
            done: true,
            exit_code: Some(0), duration_ms: Some(700),
            status: None,
        }],

        route: None,
        reply_to: None,
        duration_ms: None,
    }
}

/// FIXTURE DATA, not the daemon: a settled busy turn with many bash and read calls. Before
/// the activity summary each call was its own row; the fixture is the same on both sides.
pub fn busy_tools_fixture_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "busy-tools-thread".into();
    state.rail_open = false;
    let mut entries = vec![EntryView {
        id: "busy-p1".into(),
        role: "person".into(),
        parts: vec![PartView::Text(
            "Why is the retry backoff still slipping before Friday's release?".into(),
        )],

        route: None,
        reply_to: None,
        duration_ms: None,
    }];
    for (id, name, summary, output) in [
        ("tool-1", "bash", "cargo test --workspace", &["test result: ok. 377 passed", "test result: ok. 112 passed"][..]),
        ("tool-2", "read", "crates/queue/src/retry.rs", &["fn retry_delay(attempt: u32)", "let jitter = rng.next_f64()"][..]),
        ("tool-3", "bash", "rg -n 'backoff|jitter' crates/queue", &["crates/queue/src/retry.rs:42: jitter", "crates/queue/src/worker.rs:88: backoff"][..]),
        ("tool-4", "bash", "cargo clippy --all-targets --workspace -- -D warnings", &["Finished dev profile in 1.82s"][..]),
        ("tool-5", "read", "crates/queue/src/worker.rs", &["pub fn park(&mut self)", "if self.backoff.is_zero()"][..]),
        ("tool-6", "bash", "git diff --stat", &["crates/queue/src/retry.rs | 14 ++++++----"][..]),
        ("tool-7", "bash", "cargo test -p queue-processor -- retry", &["test result: ok. 19 passed"][..]),
        ("tool-8", "read", "crates/queue/src/backoff.rs", &["pub const BASE_MS: u64 = 250;", "pub const MAX_MS: u64 = 30_000;"][..]),
        ("tool-9", "bash", "git log --oneline -8", &["9f2c1ab Fix the retry jitter", "41b8e0d Cap the backoff window"][..]),
        ("tool-10", "read", "crates/queue/tests/retry.rs", &["#[test] fn jitter_stays_below_ceiling()", "assert!(delay <= MAX_MS)"][..]),
        ("tool-11", "bash", "cargo test --workspace -- --test-threads=1", &["test result: ok. 377 passed"][..]),
        ("tool-12", "read", "crates/queue/src/lib.rs", &["pub mod backoff;", "pub mod retry;"][..]),
    ] {
        entries.push(tool_entry(id, name, summary, output));
    }
    entries.push(EntryView {
        id: "busy-answer".into(),
        role: "captain".into(),
        parts: vec![PartView::Text(
            "The jitter window is uncapped when the queue restarts, so the retry backoff converges late. The fix is a ceiling on the backoff and one test for the restart path.".into(),
        )],

        route: None,
        reply_to: None,
        duration_ms: None,
    });
    let thread = ThreadView {
        id: "busy-tools-thread".into(),
        title: String::new(),
        entries,
        live: LiveView::default(),
    };
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Idle,
        threads: vec![thread],
    });
}

/// FIXTURE DATA: the same busy turn with its tool-call detail expanded.
pub fn busy_tools_open_fixture_scene(state: &mut State) {
    busy_tools_fixture_scene(state);
    state.expanded_tools.push("tool-group-tool-1-tools".into());
    state.expanded_tools.push("part-tool-1-0-row".into());
}

/// FIXTURE DATA, not the daemon: a turn mid-stream whose tool counts are climbing — three
/// bash calls and two reads have arrived while it is still working.
pub fn tool_counting_fixture_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "counting-thread".into();
    state.rail_open = false;
    let tool = |call: &str, name: &str, summary: &str| LiveToolView {
        call: call.into(),
        name: name.into(),
        summary: summary.into(),
        tail: Vec::new(),
        lines: 0,
        done: true,
        duration_ms: None,
        exit_code: None,
        status: None,
    };
    let tools = vec![
        tool("count-1", "bash", "rg -n 'eviction|keepalive' /var/log/queue/soak.err"),
        tool("count-2", "read", "crates/queue/src/retry.rs"),
        tool("count-3", "bash", "tail -n 200 /var/log/queue/soak.err"),
        tool("count-4", "read", "crates/queue/src/worker.rs"),
        tool("count-5", "bash", "grep -c 'dropped=' /var/log/queue/soak.err"),
        tool("count-6", "read", "crates/queue/src/keepalive.rs"),
    ];
    let thread = ThreadView {
        id: "counting-thread".into(),
        title: String::new(),
        entries: vec![EntryView {
            id: "count-p1".into(),
            role: "person".into(),
            parts: vec![PartView::Text("Run the soak test against staging before Friday's release.".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        }],
        live: LiveView {
            streaming: true,
            state: TurnState::Working,
            works: vec![WorkLive {
                work: None,
                entry: "live-count".into(),
                thinking: "The soak log says the eviction pool saturates before the retry path does. I should hold the count against the keepalive before naming it.".into(),
                text: "The eviction pool gives way first: 12,000 descriptors against".into(),
                tools,
                streaming: true,
                settled: false,
                started_at: start_seconds_ago(19),
                ..WorkLive::default()
            }],
            ..LiveView::default()
        },
    };
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Working,
        threads: vec![thread],
    });
}

/// FIXTURE DATA, not the daemon: an expanded thinking block mid-stream, its thoughts still
/// arriving above the answer.
pub fn thinking_stream_fixture_scene(state: &mut State) {
    tool_counting_fixture_scene(state);
    state.thread = "counting-thread".into();
    state.expanded_tools.push("entry-live-count-thinking".into());
    let thread = state.snapshot.captains.last_mut()
        .and_then(|captain| captain.threads.last_mut())
        .expect("the counting fixture thread");
    if let Some(work) = thread.live.works.first_mut() {
        work.thinking = "The soak log says the eviction pool saturates before the retry path does. I should hold the count against the keepalive before naming it. The retry backoff is converging with jitter, but the connection table is where the eviction pool gives first, and the 65-second keepalive is what keeps 2,900 of those descriptors idle.".into();
        work.text = String::new();
    }
}

/// FIXTURE DATA, not the daemon: the shape `works[]` will have once Monkey publishes it.
/// A conversation turn is thinking before it answers, and the thinking is a field of its
/// own — bounded, muted, and gone when the turn settles. Nothing here is a value the window
/// derives, and this scene is not evidence of the wire.
pub fn thinking_fixture_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "thinking-thread".into();
    state.rail_open = false;
    let thread = ThreadView {
        id: "thinking-thread".into(),
        title: String::new(),
        entries: vec![
            EntryView {
                id: "p1".into(),
                role: "person".into(),
                parts: vec![PartView::Text(
                    "Which limit gives way first, before Friday's release?".into(),
                )],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: "c1".into(),
                role: "captain".into(),
                parts: vec![PartView::Text("Taking the connection table first.".into())],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ],
        live: LiveView {
            streaming: true,
            state: TurnState::Working,
            works: vec![WorkLive {
                work: None,
                entry: "live-answer".into(),
                thinking: "The soak log says the eviction pool saturates before the retry path does. I should hold the count against the keepalive before naming it.".into(),
                text: "The eviction pool gives way first: 12,000 descriptors against".into(),
                tools: vec![LiveToolView {
                    call: "call-soak".into(),
                    name: "bash".into(),
                    summary: "tail -n 200 /var/log/queue/soak.err".into(),
                    tail: vec![
                        "00:04:31.556 WARN eviction pool saturated: 12,000/12,000 idle=3,204".into(),
                        "00:04:32.104 reconnect storm from 19 clients (window 300ms)".into(),
                    ],
                    lines: 40,
                    done: false,
                    duration_ms: None,
                    exit_code: None,
                    status: None,
                }],
                streaming: true,
                settled: false,
                started_at: start_seconds_ago(19),
                ..WorkLive::default()
            }],
            ..LiveView::default()
        },
    };
    if let Some(captain) = state
        .snapshot
        .captains
        .iter_mut()
        .find(|captain| captain.id == "quality-lead")
    {
        captain.turn = TurnState::Working;
        captain.threads.push(thread);
    }
}

/// FIXTURE DATA, not the daemon: a conversation turn and a running dispatch as separate
/// live rows, in start order, the dispatch streaming the child's own text and tools. The
/// record's `progress` is the published shape; the work item carries the tools it is running.
/// No polling, no route and no invented values: this is a still of the wire's example.
pub fn dispatch_progress_fixture_scene(state: &mut State) {
    use crate::state::{ConversationDispatch, DispatchProgress};
    state.page = Page::Thread;
    state.thread = "dispatch-progress-thread".into();
    state.rail_open = false;
    let dispatch = ConversationDispatch {
        id: "dispatch-live".into(),
        bot: "quality-lead".into(),
        project: "brk1".into(),
        state: "running".into(),
        progress: Some(DispatchProgress {
            text: "Reading crates/queue/src/retry.rs and the worker.".into(),
            tools: vec!["read".into(), "grep".into()],
        }),
        ..ConversationDispatch::default()
    };
    let thread = ThreadView {
        id: "dispatch-progress-thread".into(),
        title: String::new(),
        entries: vec![EntryView {
            id: "p1".into(),
            role: "person".into(),
            parts: vec![PartView::Text(
                "Have the quality bot read the retry path before we ship.".into(),
            )],

            route: None,
            reply_to: None,
            duration_ms: None,
        }],
        live: LiveView {
            streaming: true,
            state: TurnState::Working,
            dispatches: [(dispatch.id.clone(), dispatch)].into_iter().collect(),
            works: vec![
                WorkLive {
                    work: None,
                    entry: "live-turn".into(),
                    thinking: String::new(),
                    text: "Asking the quality bot to read the retry path.".into(),
                    tools: Vec::new(),
                    streaming: true,
                    settled: false,
                    started_at: start_seconds_ago(19),
                    ..WorkLive::default()
                },
                WorkLive {
                    work: Some("dispatch-live".into()),
                    entry: "dispatch-live-entry".into(),
                    thinking: "I should start with the retry policy and the worker.".into(),
                    text: "Reading crates/queue/src/retry.rs and the worker.".into(),
                    tools: vec![LiveToolView {
                        call: "call-read".into(),
                        name: "read".into(),
                        summary: "crates/queue/src/retry.rs".into(),
                        tail: Vec::new(),
                        lines: 0,
                        done: false,
                        duration_ms: None,
                        exit_code: None,
                        status: None,
                    }],
                    streaming: true,
                    settled: false,
                    steps: Some(3),
                    last_tool: Some("read".into()),
                    last_activity: None,
                    started_at: None,
                    thinking_blocks: Vec::new(),
                },
            ],
            ..LiveView::default()
        },
    };
    if let Some(captain) = state
        .snapshot
        .captains
        .iter_mut()
        .find(|captain| captain.id == "quality-lead")
    {
        captain.turn = TurnState::Working;
        captain.threads.push(thread);
    }
}

/// The status sequence read from the existing local daemon's dispatch journal. The assignment
/// has been redacted; these are fixture data, not a live dispatch.
pub fn dispatch_journal_fixture_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "journal-fixture-thread".into();
    state.rail_open = false;
    let mut entries = vec![EntryView {
        id: "assignment".into(),
        role: "person".into(),
        parts: vec![PartView::Text("[Assignment redacted]".into()), PartView::WorkJournal {
            work: "journal-work".into(), state: None, result: None,
        }],

        route: None,
        reply_to: None,
        duration_ms: None,
    }];
    for (id, status, text) in [
        ("queued", "queued", "Dispatch queued"),
        ("running", "running", "Dispatch running"),
        ("failed", "failed", "Dispatch failed"),
    ] {
        entries.push(EntryView {
            id: id.into(),
            role: "system".into(),
            parts: vec![PartView::Text(text.into()), PartView::WorkJournal {
                work: "journal-work".into(), state: Some(status.into()), result: None,
            }],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
    }
    let thread = ThreadView {
        id: "journal-fixture-thread".into(),
        title: String::new(),
        entries,
        live: LiveView {
            works: vec![WorkLive {
                work: Some("journal-work".into()),
                thinking: "Stale live thinking".into(),
                streaming: true,
                ..Default::default()
            }],
            ..Default::default()
        },
    };
    if let Some(captain) = state.snapshot.captains.iter_mut()
        .find(|captain| captain.id == "quality-lead")
    {
        captain.threads.push(thread);
    }
}

fn settled_dispatch(state: &mut State) -> &mut crate::state::ConversationDispatch {
    dispatch_scene(state, "settled", false);
    state.snapshot.captains.last_mut()
        .and_then(|captain| captain.threads.last_mut())
        .and_then(|thread| thread.live.dispatches.get_mut("dispatch-1"))
        .expect("the settled scene's dispatch")
}

/// A settled result with both actions still to take.
pub fn dispatch_actions_scene(state: &mut State) {
    dispatch_scene(state, "settled", false);
}

/// Applied, and the draft still to open.
pub fn dispatch_applied_scene(state: &mut State) {
    settled_dispatch(state).applied = true;
}

/// A draft is open. Apply is still there.
pub fn dispatch_draft_scene(state: &mut State) {
    let dispatch = settled_dispatch(state);
    dispatch.issue = Some("01m9issue".into());
    dispatch.pull = Some(crate::state::ConversationPull {
        url: "https://github.com/charliemartin0/monkey/pull/7".into(),
        number: 7,
    });
}

/// Both landings done: two muted lines, no actions.
pub fn dispatch_landed_scene(state: &mut State) {
    let dispatch = settled_dispatch(state);
    dispatch.applied = true;
    dispatch.issue = Some("01m9issue".into());
    dispatch.pull = Some(crate::state::ConversationPull {
        url: "https://github.com/charliemartin0/monkey/pull/7".into(),
        number: 7,
    });
}

/// The project already changed two paths this dispatch also changes.
pub fn dispatch_apply_refused_scene(state: &mut State) {
    dispatch_scene(state, "settled", false);
    state.landing_notices.insert("dispatch-1".into(), crate::state::LandingNotice {
        apply: Some("the project has uncommitted changes on paths this dispatch also changes: src/retry.rs, docs/retries.md".into()),
        pull: None,
    });
}

/// The daemon refused the draft. The same action is the retry.
pub fn dispatch_pull_refused_scene(state: &mut State) {
    dispatch_scene(state, "settled", false);
    state.landing_notices.insert("dispatch-1".into(), crate::state::LandingNotice {
        apply: None,
        pull: Some("cannot push feat/queue: permission denied".into()),
    });
}

pub fn setup_first_boot_scene(state: &mut State) {
    state.setup = Some(crate::onboarding::Flow::new(
        &serde_json::json!({"state":"unconfigured","step":"engine"}),
        &serde_json::json!({"engine":{"key":{"path":"/state/model.key","set":false,"usable":false}},"image":{}}),
        false,
    ).expect("first boot fixture"));
}

pub fn setup_configured_boot_scene(state: &mut State) {
    state.setup = None;
    state.page = Page::Home;
}

/// The frame the live run lost: the person's new message is still in the transcript while the
/// reply streams under it.
pub fn streaming_keeps_message_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "worst-thread".to_string();
    let thread = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "worst-thread")
        .expect("the fixture thread");
    thread.entries = vec![
        EntryView {
            id: "p1".into(),
            role: "person".into(),
            parts: vec![PartView::Text("Say hello".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
        EntryView {
            id: "c1".into(),
            role: "captain".into(),
            parts: vec![PartView::Text("Hello from the live stub.".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
        EntryView {
            id: "pending-1".into(),
            role: "person".into(),
            parts: vec![PartView::Text("Say hello".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        },
    ];
    thread.live.streaming = true;
    thread.live.state = TurnState::Working;
    thread.live.entry = "live-reply".into();
    thread.live.text = "Hello from".into();
}

/// The same exchange once the store has both of the person's messages.
pub fn streaming_settled_message_scene(state: &mut State) {
    streaming_keeps_message_scene(state);
    let thread = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "worst-thread")
        .expect("the fixture thread");
    thread.entries.push(EntryView {
        id: "c2".into(),
        role: "captain".into(),
        parts: vec![PartView::Text("Hello from the live stub.".into())],

        route: None,
        reply_to: None,
        duration_ms: None,
    });
    thread.live = LiveView::default();
}

fn engine_settings_fixture(
    selected: &str,
    omp_status: &str,
    omp_detail: Option<&str>,
    key_present: bool,
    key_mode_ok: bool,
    claude_status: &str,
    claude_detail: Option<&str>,
) -> serde_json::Value {
    let caps = serde_json::json!({
        "persistent_session": true,
        "resume_by_id": true,
        "mid_turn_steering": true,
        "thinking_stream": true,
        "tool_events": true,
        "ask_person": selected == "omp",
        "subagents": selected == "omp",
        "worktree_fan_out": selected == "omp",
        "host_tools": selected == "omp"
    });
    let restricted = serde_json::json!({
        "persistent_session": true,
        "resume_by_id": true,
        "mid_turn_steering": false,
        "thinking_stream": true,
        "tool_events": true,
        "ask_person": false,
        "subagents": false,
        "worktree_fan_out": false,
        "host_tools": false
    });
    let omp_label_status = if selected == "omp" { omp_status } else { "ok" };
    let claude_label_status = if selected == "claude-code" { claude_status } else { "missing_binary" };
    let omp = serde_json::json!({
        "kind": "omp",
        "label": "omp",
        "bin": "/home/otter/.bun/bin/omp",
        "status": omp_label_status,
        "detail": if selected == "omp" { omp_detail.map(serde_json::Value::from).unwrap_or(serde_json::Value::Null) } else { serde_json::Value::Null },
        "version": if omp_label_status == "ok" { serde_json::json!("omp/19.6.1") } else { serde_json::Value::Null },
        "install_hint": "Install omp 19.6.1 and make `omp` available (`$MONKEY_OMP` or PATH).",
        "sign_in_hint": "Configure a model key with `monkeyd config key` and models.yml in the agent directory.",
        "model_required": true,
        "capabilities": caps,
        "settings": {
            "kind": "omp",
            "label": "omp",
            "bin": "/home/otter/.bun/bin/omp",
            "model": (selected == "omp").then_some("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"),
            "overlay": (selected == "omp").then_some("/home/otter/.local/share/monkey/engine/extra-overlay.yml"),
            "agent_dir": "/home/otter/.local/share/monkey/engine/managed/provider-x1y2",
            "key_present": key_present,
            "key_mode_ok": key_mode_ok
        }
    });
    let claude = serde_json::json!({
        "kind": "claude-code",
        "label": "Claude Code",
        "bin": "/home/otter/.local/bin/claude",
        "status": claude_label_status,
        "detail": if selected == "claude-code" { claude_detail.map(serde_json::Value::from).unwrap_or(serde_json::Value::Null) } else { serde_json::json!("claude was not found on PATH") },
        "version": null,
        "install_hint": "Install Claude Code so `claude` is on PATH (`$MONKEY_CLAUDE` overrides it).",
        "sign_in_hint": "Run `claude auth login`; Monkey uses the CLI's own sign-in and never stores a key.",
        "model_required": false,
        "capabilities": restricted,
        "settings": {
            "kind": "claude-code",
            "label": "Claude Code",
            "bin": "/home/otter/.local/bin/claude",
            "model": null,
            "overlay": (selected == "claude-code").then_some("/home/otter/.local/share/monkey/engine/claude-overlay.yml")
        }
    });
    let codex = serde_json::json!({
        "kind": "codex",
        "label": "Codex CLI",
        "bin": "/home/otter/.local/bin/codex",
        "status": "logged_out",
        "detail": "Codex is not signed in; run `codex login`",
        "version": null,
        "install_hint": "Install the Codex CLI so `codex` is on PATH (`$MONKEY_CODEX` overrides it).",
        "sign_in_hint": "Run `codex login`; Monkey uses the CLI's own sign-in and never stores a key.",
        "model_required": false,
        "capabilities": restricted,
        "settings": { "kind": "codex", "label": "Codex CLI", "bin": "/home/otter/.local/bin/codex", "model": null, "overlay": null }
    });
    let grok = serde_json::json!({
        "kind": "grok-build",
        "label": "Grok Build",
        "bin": "/home/otter/.local/bin/grok",
        "status": "not_supported",
        "detail": "Monkey's Grok Build adapter has not shipped yet.",
        "version": null,
        "install_hint": "Install Grok Build so `grok` is on PATH (`$MONKEY_GROK` overrides it).",
        "sign_in_hint": "Run `grok login`; Monkey uses the CLI's own sign-in and never stores a key.",
        "model_required": false,
        "capabilities": restricted,
        "settings": { "kind": "grok-build", "label": "Grok Build", "bin": "/home/otter/.local/bin/grok", "model": null, "overlay": null }
    });
    let (label, status, detail, version) = match selected {
        "omp" => ("omp", omp_status, omp_detail, (omp_status == "ok").then_some("omp/19.6.1")),
        "claude-code" => ("Claude Code", claude_status, claude_detail, None),
        "codex" => ("Codex CLI", "logged_out", Some("Codex is not signed in; run `codex login`"), None),
        _ => ("Grok Build", "not_supported", Some("Monkey's Grok Build adapter has not shipped yet."), None),
    };
    serde_json::json!({
        "kind": selected,
        "label": label,
        "status": status,
        "detail": detail,
        "version": version,
        "capabilities": if selected == "omp" { caps } else { restricted },
        "engines": [omp, claude, codex, grok],
        "model": if selected == "omp" { serde_json::json!("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017") } else { serde_json::Value::Null }
    })
}

fn engine_settings_scene(state: &mut State, engine: serde_json::Value) {
    state.engine = crate::engine::EngineConfig::from_config(&engine);
    state.engine_settings.sync(&state.engine);
    state.page = Page::Settings;
}

/// omp's settings page: model, overlay, agent directory, key present and mode 0600.
pub fn settings_engine_omp_scene(state: &mut State) {
    let engine = engine_settings_fixture("omp", "ok", None, true, true, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
}

/// omp's key file exists but its mode still needs fixing (not 0600).
pub fn settings_engine_omp_key_mode_scene(state: &mut State) {
    let engine = engine_settings_fixture("omp", "ok", None, true, false, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
}

/// A CLI engine's settings page: overlay only, while its typed missing-binary state and hints
/// stay visible and its settings stay editable.
pub fn settings_engine_cli_scene(state: &mut State) {
    let engine = engine_settings_fixture("claude-code", "ok", None, true, true, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
}

/// omp's overlay check refused with the typed `overlay_not_found` next to the overlay field;
/// the draft stays as edited.
pub fn settings_engine_overlay_error_scene(state: &mut State) {
    let engine = engine_settings_fixture("omp", "ok", None, true, true, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
    state.engine_settings.overlay = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/missing-overlay.yml");
    state.engine_settings.failed(crate::onboarding::Failure {
        field: Some("overlay".into()),
        reason: "overlay_not_found".into(),
    });
}

/// omp's agent directory refused with the typed `agent_dir_outside_state_root` next to its
/// field; nothing typed is cleared.
pub fn settings_engine_agent_dir_error_scene(state: &mut State) {
    let engine = engine_settings_fixture("omp", "ok", None, true, true, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
    state.engine_settings.agent_dir = rune::TextEdit::new("../outside-state/agents");
    state.engine_settings.failed(crate::onboarding::Failure {
        field: Some("agent_dir".into()),
        reason: "agent_dir_outside_state_root".into(),
    });
}

fn doctor_healthy_value() -> serde_json::Value {
    serde_json::json!({
        "checks": [
            { "name": "config.toml", "status": "ok", "kind": "config", "detail": "valid; engine `omp` with its managed model endpoint in [engine]" },
            { "name": "engine omp", "status": "ok", "kind": "engine", "detail": "binary found at /home/otter/.bun/bin/omp; version omp/19.6.1; the selected engine" },
            { "name": "engine claude-code", "status": "warn", "kind": "engine", "detail": "claude was not found at claude or on PATH; not the selected engine" },
            { "name": "engine codex", "status": "warn", "kind": "engine", "detail": "codex was not found at codex or on PATH; not the selected engine" },
            { "name": "engine grok-build", "status": "warn", "kind": "engine", "detail": "grok was not found at grok or on PATH; not the selected engine" },
            { "name": "omp key", "status": "ok", "kind": "engine", "detail": "/home/otter/.local/share/monkey/model.key is present with mode 0600" },
            { "name": "omp agent dir", "status": "ok", "kind": "engine", "detail": "/home/otter/.local/share/monkey/engine/omp exists" },
            { "name": "bun", "status": "ok", "kind": "tool", "detail": "found at /home/otter/.bun/bin/bun on PATH" },
            { "name": "gh", "status": "ok", "kind": "tool", "detail": "signed in, so PR tools, dispatch landing and repository cloning can act" },
            { "name": "state root", "status": "ok", "kind": "state", "detail": "/home/otter/.local/share/monkey is a readable, writable folder" },
            { "name": "bots dir", "status": "ok", "kind": "state", "detail": "/home/otter/.local/share/monkey/bots exists" },
            { "name": "projects dir", "status": "ok", "kind": "state", "detail": "/home/otter/.local/share/monkey/projects exists" },
            { "name": "daemon", "status": "ok", "kind": "daemon", "detail": "listening; monkeyd 0.1.0" }
        ],
        "summary": { "ok": true, "failed": 0 }
    })
}

fn doctor_failed_value() -> serde_json::Value {
    serde_json::json!({
        "checks": [
            { "name": "config.toml", "status": "ok", "kind": "config", "detail": "valid; engine `omp` with its managed model endpoint in [engine]" },
            { "name": "engine omp", "status": "ok", "kind": "engine", "detail": "binary found at /home/otter/.bun/bin/omp; version omp/19.6.1; the selected engine" },
            { "name": "engine claude-code", "status": "warn", "kind": "engine", "detail": "claude was not found at claude or on PATH; not the selected engine" },
            { "name": "engine codex", "status": "warn", "kind": "engine", "detail": "codex was not found at codex or on PATH; not the selected engine" },
            { "name": "engine grok-build", "status": "warn", "kind": "engine", "detail": "grok was not found at grok or on PATH; not the selected engine" },
            { "name": "omp key", "status": "fail", "kind": "engine", "detail": "/home/otter/.local/share/monkey/model.key is present with mode 0644, expected 0600; chmod 600 it" },
            { "name": "omp agent dir", "status": "ok", "kind": "engine", "detail": "/home/otter/.local/share/monkey/engine/omp exists" },
            { "name": "bun", "status": "ok", "kind": "tool", "detail": "found at /home/otter/.bun/bin/bun on PATH" },
            { "name": "gh", "status": "warn", "kind": "tool", "detail": "not usable yet, so PR tools, dispatch landing and repository cloning stay unavailable: gh is not signed in; run `gh auth login`" },
            { "name": "state root", "status": "ok", "kind": "state", "detail": "/home/otter/.local/share/monkey is a readable, writable folder" },
            { "name": "bots dir", "status": "ok", "kind": "state", "detail": "/home/otter/.local/share/monkey/bots exists" },
            { "name": "projects dir", "status": "ok", "kind": "state", "detail": "/home/otter/.local/share/monkey/projects exists" },
            { "name": "daemon", "status": "ok", "kind": "daemon", "detail": "listening; monkeyd 0.1.0" }
        ],
        "summary": { "ok": false, "failed": 1 }
    })
}

fn doctor_scene(state: &mut State, report: Option<serde_json::Value>, error: Option<&str>) {
    let engine = engine_settings_fixture("omp", "ok", None, true, true, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
    state.doctor.loading = false;
    state.doctor.report = report.map(|value| crate::doctor::Report::from_json(&value).expect("doctor fixture"));
    state.doctor.error = error.map(str::to_string);
}

/// The Settings health surface on a healthy install: every check ok or a noted warning.
pub fn doctor_healthy_fixture_scene(state: &mut State) {
    doctor_scene(state, Some(doctor_healthy_value()), None);
}

/// The Settings health surface with a failing omp key (fix hint at the end of its detail) and
/// a gh warning that stays only a note.
pub fn doctor_failed_fixture_scene(state: &mut State) {
    doctor_scene(state, Some(doctor_failed_value()), None);
}

/// The Settings health surface when the doctor read itself could not reach the daemon.
pub fn doctor_socket_down_fixture_scene(state: &mut State) {
    doctor_scene(
        state,
        None,
        Some("monkeyd is not running at /home/otter/.local/share/monkey/monkey.sock: start it with `monkeyd serve`"),
    );
}

pub fn setup_settings_rerun_scene(state: &mut State) {
    state.setup = Some(crate::onboarding::Flow::new(
        &serde_json::json!({"state":"rerun","step":"engine"}),
        &serde_json::json!({"engine":{"base_url":"http://127.0.0.1:8080/v1","model":"monkey/example",
            "limits_status":"set","context_window":32768,"max_output_tokens":4096,
            "key":{"path":"/state/model.key","set":true,"usable":true}},"image":{}}),
        true,
    ).expect("settings fixture"));
}

/// The rail of bots: the root bot first, a bot per project, specialists beside them — and one
/// specialist that was created and never spoken to, drawn like any other row.
pub fn bots_scene(state: &mut State) {
    state.thread = "monkey-thread".to_string();
    state.page = Page::Thread;
    state.expanded.clear();
}

/// A bot that has never been spoken to: its own page, and its charter is the content.
pub fn charter_scene(state: &mut State) {
    state.page = Page::Bot("release-notes".to_string());
}

/// The other end of the same page: a charter long enough to need the scroll. A page that only
/// reads well at three lines is a page that reads badly.
pub fn charter_long_scene(state: &mut State) {
    state.page = Page::Bot("long-charter".to_string());
}

/// A thousand characters of the same voice: what a real charter looks like once someone has
/// written down what they actually want.
const LONG_CHARTER: &str = "Writes the release note from what landed, not from what was planned. It \
reads the merged pull requests and the issues they closed, then drafts one paragraph a person \
would actually read: what changed, who it is for, and what to do about it. It never invents a \
fix, never repeats a changelog, and never writes more than a screen. When a change has no \
person-facing consequence it says so in one sentence instead of padding the note, and when it \
cannot tell whether a change is user-visible it names the question in the note rather than \
guessing. It keeps its own vocabulary: the words the product uses in its interface, never the \
words the code uses in its pull requests, so a note lifted out of the window still sounds like \
the thing it describes. It starts from the last note and asks what a person who read that one \
would want to know next, which is usually not the same list as what merged. If a release has \
nothing worth saying it says nothing and closes the loop with one line to the person who asked, \
because a note nobody needed is a small cost and a note nobody trusted is a large one. It will \
ask for the diff when the summary is ambiguous, ask for a name when a change has none yet, and \
ask which audience a change is for when the answer changes the sentence, but it will not ask \
twice about the same thing and it will not ask for anything it can read for itself.";

/// One conversation the rhythm is read against: two settled turns, a dispatch under the
/// bot's turn, a proposal ask for this thread, and a live turn still being written.
pub fn turns_scene(state: &mut State) {
    use crate::state::{ConversationDispatch, ConversationResult};
    state.page = Page::Thread;
    state.thread = "turns-thread".into();
    state.rail_open = false;
    state.plan_open = false;
    let dispatch = ConversationDispatch {
        id: "dispatch-turns".into(),
        bot: "jo".into(),
        thread: Some("turns-thread".into()),
        project: "queue".into(),
        assignment: "Review the queue worker and the retry limit.".into(),
        at: "14:26".into(),
        cost: "$0.41".into(),
        state: "settled".into(),
        branch: None,
        reason: None,
        timeout_recovery: false,
        recovery_choices: Vec::new(),
        applied: false,
        issue: None,
        issue_qualified_id: None,
        pull: None,
        progress: None,
        result: Some(ConversationResult {
            summary: "Reviewed the queue worker and left the retry limit where the soak put it.".into(),
            ..ConversationResult::default()
        }),

        route: None,
        duration_ms: None,
    };
    let mut thread = ThreadView {
        id: "turns-thread".into(),
        title: String::new(),
        entries: vec![
            EntryView {
                id: "person".into(),
                role: "person".into(),
                parts: vec![PartView::Text(
                    "Hold the soak at twelve thousand connections and tell me which limit gives way first, before Friday's release goes out.".into(),
                )],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: "turn".into(),
                role: "captain".into(),
                parts: vec![
                    PartView::Text(
                        "Taking the connection table first, then the retry path. The soak log from yesterday already shows the lease slipping once the table passes nine thousand, and the worker starts parking calls instead of failing them. I want the limit that moves first named in one sentence, with the count beside it, before anyone treats Friday's release as ready. PyLines grounded the ingest numbers so we can hold them against this run rather than against the plan.".into(),
                    ),
                    PartView::Tool {
                        call: "call-turns".into(),
                        name: "monkey.dispatch".into(),
                        command: String::new(),
                        output: vec![r#"{"id":"dispatch-turns","state":"settled"}"#.into()],
                        done: true,
                        exit_code: None, duration_ms: None,
                        status: None,
                    },
                ],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ],
        live: LiveView {
            entry: "live-1".into(),
            state: TurnState::Working,
            text: "The soak is past eight thousand connections, and the retry table is the first thing to move.".into(),
            streaming: true,
            ..LiveView::default()
        },
    };
    thread.live.dispatches.insert(dispatch.id.clone(), dispatch);
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Working,
        threads: vec![thread],
    });
    state.snapshot.asks.push(AskView {
        id: "ask-turns".into(),
        captain: "monkey".into(),
        thread: "turns-thread".into(),
        question: "Create a bot for the release note".into(),
        detail: None,
        options: vec!["Accept".into(), "Dismiss".into()],
        approval: false,
        opened_at: "14:08".into(),
        resolution: AskResolution::Open,
        proposal: Some(ProposalView {
            id: "prop-turns".into(),
            ask: "ask-turns".into(),
            bot: Some("monkey".into()),
            created_at: "2026-12-18T14:08:00Z".into(),
            name: "release notes".into(),
            charter: "Writes the release note from what landed, not from what was planned.".into(),
            evidence: vec![CitationView {
                line: "wrote the note by hand in this thread".into(),
                thread: "turns-thread".into(),
                at: "14:02".into(),
            }],
            state: ProposalState::Open,
            pattern: "release-notes".into(),
        }),
    });
}

/// A conversation whose only rows are groups: no turn has been said on it, but a dispatch
/// and a proposal ask sit in the column. "Nothing said yet." over them would be a lie.
pub fn groups_scene(state: &mut State) {
    use crate::state::ConversationDispatch;
    state.page = Page::Thread;
    state.thread = "groups-thread".into();
    state.rail_open = false;
    let dispatch = ConversationDispatch {
        id: "dispatch-groups".into(),
        bot: "queue".into(),
        project: "queue".into(),
        state: "running".into(),
        reason: None,
        result: None,
        ..ConversationDispatch::default()
    };
    let mut thread = ThreadView {
        id: "groups-thread".into(),
        title: String::new(),
        entries: Vec::new(),
        live: LiveView::default(),
    };
    thread.live.dispatches.insert(dispatch.id.clone(), dispatch);
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Idle,
        threads: vec![thread],
    });
    state.snapshot.asks.push(AskView {
        id: "ask-groups".into(),
        captain: "monkey".into(),
        thread: "groups-thread".into(),
        question: "Create a bot for the release note".into(),
        detail: None,
        options: vec!["Accept".into(), "Dismiss".into()],
        approval: false,
        opened_at: "14:08".into(),
        resolution: AskResolution::Open,
        proposal: Some(ProposalView {
            id: "prop-groups".into(),
            ask: "ask-groups".into(),
            bot: Some("monkey".into()),
            created_at: "2026-12-18T14:08:00Z".into(),
            name: "release notes".into(),
            charter: "Writes the release note from what landed, not from what was planned.".into(),
            evidence: vec![CitationView {
                line: "wrote the note by hand".into(),
                thread: "groups-thread".into(),
                at: "14:02".into(),
            }],
            state: ProposalState::Open,
            pattern: "release-notes".into(),
        }),
    });
}

/// The charter a proposal drafts, word for word what the bot would be created with.
const PROPOSAL_CHARTER: &str = "Writes the release note from what landed, not from what was \
planned. It reads the merged pull requests and the issues they closed, drafts the paragraph a \
person would actually read, and never invents a fix.";

/// The conversation a proposal is filed from: the root bot's own thread. Its first line is the
/// name every citation row carries as its source, because a thread is known by what was said
/// on it, never by its id.
fn root_conversation(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "monkey-thread".to_string();
    if state.snapshot.captains.iter().any(|owner| owner.id == "monkey") {
        return;
    }
    state.snapshot.captains.push(CaptainView {
        id: "monkey".to_string(),
        name: "monkey".to_string(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: "monkey-thread".to_string(),
            title: "Write Friday's release note from what landed".to_string(),
            entries: vec![
                EntryView {
                    id: "root-1".to_string(),
                    role: "person".to_string(),
                    parts: vec![PartView::Text(
                        "Write Friday's release note from what landed.".to_string(),
                    )],

                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
                EntryView {
                    id: "root-2".to_string(),
                    role: "captain".to_string(),
                    parts: vec![PartView::Text(
                        "Drafted it from the merge log. If this becomes a Friday habit, it should \
                         be a bot's job rather than mine."
                            .to_string(),
                    )],

                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
            ],
            live: LiveView::default(),
        }],
    });
}

/// The citations a proposal rests on, as the wire lists them: the words, the conversation they
/// were said in, and the clock. Five of them, so a scene can show the fold and the whole list.
fn citations() -> Vec<CitationView> {
    vec![
        CitationView {
            line: "Wrote Friday's release note by hand from the merge log.".to_string(),
            thread: "monkey-thread".to_string(),
            at: "14:02".to_string(),
        },
        CitationView {
            line: "Asked PyLines for the line count to put in the note.".to_string(),
            thread: "monkey-thread".to_string(),
            at: "11:48".to_string(),
        },
        CitationView {
            line: "Copied last week's note and changed the version numbers.".to_string(),
            thread: "monkey-thread".to_string(),
            at: "11:12".to_string(),
        },
        CitationView {
            line: "The release gate was still open when the note went out.".to_string(),
            thread: "worst-thread".to_string(),
            at: "10:58".to_string(),
        },
        CitationView {
            line: "Missed the breaking change in the queue retries.".to_string(),
            thread: "worst-thread".to_string(),
            at: "10:41".to_string(),
        },
    ]
}

/// The ask Monkey puts when it proposes a bot, as the wire carries it: an ordinary ask whose
/// `proposal` names the bot. The detail keeps the wire's own shape — the charter, then the
/// evidence rows under their thread ids — because the window draws the proposal, never that.
fn proposal_ask(
    evidence: Vec<CitationView>,
    decision: Option<(AskResolution, ProposalState)>,
) -> AskView {
    let detail = format!(
        "{PROPOSAL_CHARTER}\n\nEvidence:\n{}",
        evidence
            .iter()
            .map(|citation| format!("{}: {}", citation.thread, citation.line))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let (resolution, state_of) = decision.unwrap_or((AskResolution::Open, ProposalState::Open));
    AskView {
        id: "ask-prop-1".to_string(),
        captain: "monkey".to_string(),
        thread: "monkey-thread".to_string(),
        question: "Create a bot: Release helper".to_string(),
        detail: Some(detail),
        options: vec!["Accept".to_string()],
        approval: false,
        opened_at: "14:31".to_string(),
        resolution,
        proposal: Some(ProposalView {
            id: "prop-1".to_string(),
            ask: "ask-prop-1".to_string(),
            bot: Some("monkey".to_string()),
            created_at: "2026-12-18T14:31:00Z".to_string(),
            name: "Release helper".to_string(),
            charter: PROPOSAL_CHARTER.to_string(),
            evidence,
            state: state_of,
            pattern: "release".to_string(),
        }),
    }
}

/// The bot the accept created, as the next `/bots` read lists it: a specialist with its charter
/// and no thread yet, because nobody has spoken to it.
fn proposed_bot() -> BotView {
    BotView {
        id: "prop-1".to_string(),
        name: "Release helper".to_string(),
        kind: BotKind::Specialist,
        charter: PROPOSAL_CHARTER.to_string(),
        project: None,
        thread: None,
        catch_up: String::new(),
        updated_at: String::new(),
        avatar: None,
    }
}

/// Monkey proposes a bot in the root conversation: the name it would carry as the headline, the
/// charter under it, and two citations that make the case.
pub fn proposal_scene(state: &mut State) {
    root_conversation(state);
    state
        .snapshot
        .asks
        .push(proposal_ask(citations()[..2].to_vec(), None));
}

pub fn root_answer_fixture(state: &mut State) {
    root_answer_fixture_with_card(state, true);
}

pub fn root_answer_fallback_fixture(state: &mut State) {
    root_answer_fixture_with_card(state, false);
}

fn root_answer_fixture_with_card(state: &mut State, card: bool) {
    root_conversation(state);
    state.rail_open = false;
    state.issues_open = false;
    state.snapshot.asks.clear();
    let answer = serde_json::json!({
        "version": 1, "person_entry_id": "root-1", "status": "partial",
        "observed_at": "2026-12-21T18:00:00Z", "coverage": ["Some projects were omitted."],
        "sections": [{"kind":"status", "title":"Needs attention",
            "items":[{"text":"An issue is in review.", "refs":["issue:p1:i1"]}]}],
        "sources":[{"ref":"issue:p1:i1", "kind":"issue", "label":"Recorded issue",
            "observed_at":"2026-12-21T18:00:00Z",
            "target":{"kind":"issue","project":"p1","issue":"i1"}}],
        "actions":[{"kind":"open_issue","label":"Open issue","refs":["issue:p1:i1"],
            "target":{"kind":"issue","project":"p1","issue":"i1"}}]
    });
    if let Some(thread) = state.snapshot.captains.iter_mut().flat_map(|bot| bot.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread")
    {
        thread.entries = vec![
            EntryView { id: "root-1".into(), role: "person".into(),
                parts: vec![PartView::Text("What needs my attention?".into())], ..Default::default() },
            EntryView { id: "earlier".into(), role: "captain".into(),
                parts: vec![PartView::Text("Here is what I found.".into())], ..Default::default() },
            EntryView { id: "answer".into(), role: "captain".into(),
                parts: {
                    let mut parts = vec![PartView::Text("An issue needs attention.".into())];
                    if card && let Some(answer) = crate::root_answer::parse(&answer) {
                        parts.push(PartView::RootAnswer(Box::new(answer)));
                    }
                    parts
                }, ..Default::default() },
        ];
        thread.live = LiveView::default();
    }
}

/// The same ask with five citations: three read in the open, the rest behind one quiet count.
pub fn proposal_more_scene(state: &mut State) {
    root_conversation(state);
    state.snapshot.asks.push(proposal_ask(citations(), None));
}

/// Every citation in the open, from the same ask.
pub fn proposal_more_open_scene(state: &mut State) {
    proposal_more_scene(state);
    state
        .expanded_tools
        .push("proposal-prop-1-more".to_string());
}

/// Accepted: the ask keeps its place and says in one muted line what became of the bot, and the
/// rail carries the bot the existing bots read now lists.
pub fn proposal_accepted_scene(state: &mut State) {
    root_conversation(state);
    state.snapshot.asks.push(proposal_ask(
        citations()[..2].to_vec(),
        Some((
            AskResolution::Answered {
                answer: "Accept".to_string(),
                at: "10:14".to_string(),
            },
            ProposalState::Accepted,
        )),
    ));
    state.snapshot.bots.push(proposed_bot());
    state.rail_open = true;
}

/// Declined: the same muted record and no danger ink. Declining is a decision, not a fault.
pub fn proposal_declined_scene(state: &mut State) {
    root_conversation(state);
    state.snapshot.asks.push(proposal_ask(
        citations()[..2].to_vec(),
        Some((
            AskResolution::Answered {
                answer: "Decline".to_string(),
                at: "10:14".to_string(),
            },
            ProposalState::Dismissed,
        )),
    ));
}

/// The answer route refused: nothing was recorded, so the ask is still open and the failure is
/// the only thing on the page that wears the error ink.
pub fn proposal_failed_scene(state: &mut State) {
    proposal_scene(state);
    state.error = Some(
        "the daemon did not record that answer: POST /asks/ask-prop-1/answer: connection reset"
            .to_string(),
    );
}

/// One issue, opened from its captain: the emoji title, with a body and no body to spare.
pub fn issue_scene(state: &mut State) {
    state.thread = "worst-thread".to_string();
    state.page = Page::Issue("01m9brk0001".to_string());
    state.expanded = vec!["quality-lead".to_string()];
}

/// The rail closed: captains only, none of their work showing.
pub fn captains_closed_scene(state: &mut State) {
    state.thread = "worst-thread".to_string();
    state.page = Page::Thread;
    state.expanded.clear();
}

/// The rail open: one captain's filings under it.
pub fn captains_open_scene(state: &mut State) {
    thread_scene(state)
}

/// A project bot's conversation with the rail closed: the page names its bot. The transcript
/// is short so the heading is the first thing on the page, as it is on a new conversation.
pub fn bot_conversation_closed_scene(state: &mut State) {
    state.thread = "worst-thread".to_string();
    state.page = Page::Thread;
    state.rail_open = false;
    state.expanded.clear();
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "worst-thread")
    {
        thread.entries = vec![
            EntryView {
                id: "p1".into(),
                role: "person".into(),
                parts: vec![PartView::Text("Summarize this project in one line.".into())],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: "c1".into(),
                role: "captain".into(),
                parts: vec![PartView::Text(
                    "A queue processor holding p50 under 15 ms, with one nightly job behind the p99."
                        .into(),
                )],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ];
        thread.live = LiveView::default();
    }
}

/// The command palette, open over the conversation with the Home entry selected.
pub fn palette_scene(state: &mut State) {
    state.open_palette();
    let projects = state.palette_projects();
    let selected = state
        .palette
        .as_ref()
        .and_then(|palette| {
            palette
                .items(&state.snapshot.captains, &projects, state.places())
                .iter()
                .position(|command| command.label == "Home")
        });
    if let (Some(selected), Some(palette)) = (selected, state.palette.as_mut()) {
        palette.selected = selected;
    }
}

/// The thread with two pending attachment chips above the composer: one absolute path and
/// one relative to the project root. The fixtures are display data only; the daemon resolves
/// and validates paths at send time.
pub fn composer_attachments_fixture(state: &mut State) {
    thread_scene(state);
    state.add_attachment("/home/otter/Projects/queue-processor/docs/throughput-report.csv");
    state.add_attachment("notes/soak-summary.txt");
}

/// The composer with the inline attach path field open on a relative path.
pub fn composer_attach_field_fixture(state: &mut State) {
    composer_attachments_fixture(state);
    state.attach_open = true;
    state.attach_path = rune::TextEdit::new("docs/soak-run.log");
}

/// The composer with a reply target set: the reply bar names the captain's entry and its
/// one-line excerpt, with a Cancel control.
pub fn composer_reply_fixture(state: &mut State) {
    thread_scene(state);
    state.set_reply_target("e2");
    state.draft = rune::TextEdit::new("Which of the three is the nightly sweep?");
}

/// A settled person message carrying a file part and a reply to the captain's earlier entry:
/// the reply context line sits above the file chip.
pub fn composer_sent_fixture(state: &mut State) {
    thread_scene(state);
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "worst-thread")
    {
        thread.entries.push(EntryView {
            id: "entry-attach".to_string(),
            role: "person".to_string(),
            parts: vec![
                PartView::Text("Here is the soak summary and the replay script for the sweep.".to_string()),
                PartView::File {
                    name: "soak-summary.txt".to_string(),
                    size: 1234,
                    path: "/home/otter/.local/share/monkey/projects/queue-processor/threads/worst-thread/attachments/entry-attach/0-soak-summary.txt".to_string(),
                },
                PartView::File {
                    name: "replay-sweep.sh".to_string(),
                    size: 48213,
                    path: "/home/otter/.local/share/monkey/projects/queue-processor/threads/worst-thread/attachments/entry-attach/1-replay-sweep.sh".to_string(),
                },
            ],
            route: None,
            reply_to: Some("e2".to_string()),
            duration_ms: None,
        });
    }
}

/// A refused send: the daemon's attachment error sits near the composer while the typed
/// words, the pending chip and the reply target all remain for the fix-and-resend retry.
pub fn composer_refusal_fixture(state: &mut State) {
    thread_scene(state);
    state.set_reply_target("e2");
    state.add_attachment("/home/otter/Projects/queue-processor/missing-spec.md");
    state.draft = rune::TextEdit::new("The spec is attached for the sweep fix.");
    state.error = Some(
        "attachment \"/home/otter/Projects/queue-processor/missing-spec.md\" was not found"
            .to_string(),
    );
    state.error_of_command = true;
}

/// FIXTURE DATA: a quiet success toast on Home, the shape a copy leaves when the person is
/// back on the dashboard. The toast state is the window's own `show_toast`.
pub fn toast_home_fixture(state: &mut State) {
    home_dashboard_fixture_scene(state);
    state.show_toast(crate::state::ToastKind::Success, "Copied");
}

/// FIXTURE DATA: a quiet success toast on a conversation above the composer.
pub fn toast_thread_fixture(state: &mut State) {
    thread_scene(state);
    state.show_toast(crate::state::ToastKind::Success, "Copied");
}

/// FIXTURE DATA: an idle conversation with no live work and nothing queued, for the chip's
/// absent state.
pub fn live_chip_idle_fixture(state: &mut State) {
    composer_empty_fixture(state);
}

/// FIXTURE DATA: the live state route's working boolean and queued count with no `works[]`
/// rows, so the chip says `Working · 3 queued` and its detail invents no queue list.
pub fn live_chip_working_fixture(state: &mut State) {
    composer_running_fixture(state);
}

/// FIXTURE DATA: a conversation turn and a running dispatch as two real `works[]` rows, with
/// two queued messages: the chip reads `2 running · 2 queued` and its detail lists those rows.
pub fn live_chip_running_fixture(state: &mut State) {
    dispatch_progress_fixture_scene(state);
    composer_engine_fixture(state, true);
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "dispatch-progress-thread")
    {
        thread.live.queued = 2;
        thread.live.context_percent = Some(41);
    }
}

/// FIXTURE DATA: the running/queued chip with its real detail open above the composer.
pub fn live_chip_expanded_fixture(state: &mut State) {
    live_chip_running_fixture(state);
    state.live_chip_open = true;
}

/// FIXTURE DATA: a configured engine and model for the composer's metadata row, the same
/// shape `GET /config` answers with on a ready install.
fn composer_engine_fixture(state: &mut State, mid_turn_steering: bool) {
    state.engine = crate::engine::EngineConfig::from_config(&serde_json::json!({
        "kind": "omp",
        "label": "omp",
        "status": "ok",
        "model": "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
        "capabilities": {
            "persistent_session": true,
            "resume_by_id": true,
            "mid_turn_steering": mid_turn_steering,
            "thinking_stream": true,
            "tool_events": true,
            "ask_person": true,
            "subagents": true,
            "worktree_fan_out": true,
            "host_tools": true
        }
    }));
}

fn clear_root_thread(state: &mut State) {
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread")
    {
        thread.entries.clear();
        thread.live = LiveView::default();
    }
}

/// A new, empty conversation on the root bot: the composer is the only thing on the page.
pub fn composer_empty_fixture(state: &mut State) {
    root_conversation(state);
    clear_root_thread(state);
    state.rail_open = false;
    state.issues_open = false;
    composer_engine_fixture(state, true);
}

/// A conversation with words typed in the composer, focused by a script tap so the accent
/// ring and the enabled Send control are both visible.
pub fn composer_draft_fixture(state: &mut State) {
    root_conversation(state);
    state.rail_open = false;
    state.issues_open = false;
    composer_engine_fixture(state, true);
    state.draft = rune::TextEdit::new("What is the p99 of the nightly sweep?");
}

/// A conversation with the wire's context usage and queue count, so every metadata field the
/// window reads is present: bot, project, engine, model, context and queue.
pub fn composer_metadata_fixture(state: &mut State) {
    root_conversation(state);
    state.rail_open = false;
    state.issues_open = false;
    composer_engine_fixture(state, true);
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread")
    {
        thread.live.context_percent = Some(38);
        thread.live.queued = 2;
    }
}

/// Pending attachment chips, a reply target, typed words and a configured engine together.
pub fn composer_pending_fixture(state: &mut State) {
    root_conversation(state);
    state.rail_open = false;
    state.issues_open = false;
    composer_engine_fixture(state, true);
    state.set_reply_target("root-2");
    state.add_attachment("/home/otter/Projects/queue-processor/docs/throughput-report.csv");
    state.add_attachment("notes/soak-summary.txt");
    state.draft = rune::TextEdit::new("Here is the soak report for the sweep.");
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "monkey-thread")
    {
        thread.live.context_percent = Some(38);
        thread.live.queued = 2;
    }
}

/// A running turn on an engine that cannot take messages mid-turn: Send stays muted and the
/// no-steer line names why, while the metadata row reads the live context and queue.
pub fn composer_running_fixture(state: &mut State) {
    live_scene(state);
    state.rail_open = false;
    state.issues_open = false;
    composer_engine_fixture(state, false);
}

/// The slash suggestion list while the command word is typed in a project conversation.
pub fn slash_suggestions_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "worst-thread".to_string();
    state.rail_open = false;
    state.issues_open = false;
    state.draft = rune::TextEdit::new("/");
}

/// The slash suggestion list with the keyboard highlight on the second row.
pub fn slash_suggestions_keyboard_scene(state: &mut State) {
    slash_suggestions_scene(state);
    state.suggestion_selected = 1;
}

/// The mention suggestion list while the person types `@` in a conversation.
pub fn mention_suggestions_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "worst-thread".to_string();
    state.rail_open = false;
    state.issues_open = false;
    state.draft = rune::TextEdit::new("@");
}

/// The mention suggestion list with the keyboard highlight on a middle row.
pub fn mention_suggestions_keyboard_scene(state: &mut State) {
    mention_suggestions_scene(state);
    state.suggestion_selected = 2;
}

/// FIXTURE DATA: enough bots that the mention list scrolls, with the keyboard highlight near
/// its end so the list shows the highlighted row scrolled into view.
pub fn mention_suggestions_scroll_fixture_scene(state: &mut State) {
    mention_suggestions_scene(state);
    state.snapshot.bots.extend((1..=8).map(|index| BotView {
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
    let count = state.mention_suggestions().len();
    state.suggestion_selected = count.saturating_sub(2);
}

/// The palette with a middle row highlighted by the keyboard.
pub fn palette_keyboard_scene(state: &mut State) {
    state.open_palette();
    let projects = state.palette_projects();
    let selected = state
        .palette
        .as_ref()
        .and_then(|palette| {
            palette
                .items(&state.snapshot.captains, &projects, state.places())
                .iter()
                .position(|command| command.label == "Talk to Jo")
        });
    if let (Some(selected), Some(palette)) = (selected, state.palette.as_mut()) {
        palette.selected = selected;
    }
}

/// The palette with a typed query: only the matching Bots section remains, with the middle
/// match highlighted.
pub fn palette_search_fixture_scene(state: &mut State) {
    state.open_palette();
    if let Some(palette) = state.palette.as_mut() {
        palette.query = rune::TextEdit::new("talk to");
        palette.selected = 1;
    }
}

/// FIXTURE DATA: enough captains and projects that the palette scrolls, with the selected
/// row near the end so the list shows it scrolled into view.
pub fn palette_scroll_fixture_scene(state: &mut State) {
    state.open_palette();
    state.snapshot.captains.extend((1..=5).map(|index| CaptainView {
        id: format!("helper-{index}"),
        name: format!("Helper {index}"),
        turn: TurnState::Idle,
        threads: Vec::new(),
    }));
    state.snapshot.project_names.extend(
        (1..=6).map(|index| (format!("p{index}"), format!("Project {index}"))),
    );
    let projects = state.palette_projects();
    let count = state
        .palette
        .as_ref()
        .map(|palette| {
            palette
                .items(&state.snapshot.captains, &projects, state.places())
                .len()
        })
        .unwrap_or(0);
    if let Some(palette) = state.palette.as_mut() {
        palette.selected = count.saturating_sub(2);
    }
}

/// The typed refusal a `/dispatch` gets in a conversation with no project: the words sit in
/// the composer and the draft is preserved, nothing sent.
pub fn dispatch_refusal_scene(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "monkey-thread".to_string();
    state.rail_open = false;
    state.issues_open = false;
    let thread = ThreadView {
        id: "monkey-thread".into(),
        title: "Review the queue worker before release".into(),
        entries: vec![
            EntryView {
                id: "person".into(),
                role: "person".into(),
                parts: vec![PartView::Text(
                    "Review the queue worker before release.".into(),
                )],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
            EntryView {
                id: "turn".into(),
                role: "captain".into(),
                parts: vec![PartView::Text(
                    "The retry loop has no ceiling yet; a project dispatch can tighten it."
                        .into(),
                )],

                route: None,
                reply_to: None,
                duration_ms: None,
            },
        ],
        live: LiveView::default(),
    };
    state.snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Idle,
        threads: vec![thread],
    });
    state.draft = rune::TextEdit::new("/dispatch tighten the retry backoff");
    state.submit();
}


/// FIXTURE DATA, not the daemon: a long conversation (320 entries) with person turns, varied
/// prose replies, contiguous tool-call runs and routine lines — the shape a virtualized
/// timeline must scroll smoothly.
fn timeline_long_thread() -> ThreadView {
    let mut entries = vec![EntryView {
        id: "long-p0".into(),
        role: "person".into(),
        parts: vec![PartView::Text("Walk the soak log and tell me what breaks first at 12,000 connections.".into())],

        route: None,
        reply_to: None,
        duration_ms: None,
    }];
    for round in 0..40usize {
        entries.push(EntryView {
            id: format!("long-q-{round}"),
            role: "person".into(),
            parts: vec![PartView::Text(format!(
                "Round {round}: which limit gives way first, and what does the log say about it?"
            ))],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        let prose = match round % 4 {
            0 => format!("Round {round}. The eviction pool saturates before the retry path does, and the keepalive reaper is two sweeps behind. That is one failing pool against 12,000 descriptors."),
            1 => format!("Round {round}. Reading the redrive pages now; the drop count moved from 12 to 31 across seven pages, all of them older than the keepalive. No crash was recorded in the soak window."),
            2 => format!("Round {round}. The enqueue path is where the latency lives: p99 climbed from 190 ms to 3.8 s while p50 stayed at 12 ms. The connection table is the first ceiling the soak names."),
            _ => format!("Round {round}. Retry backoff converged with bounded jitter after three attempts, so the redrive is not the first failure; the connection table and its keepalive are."),
        };
        entries.push(EntryView {
            id: format!("long-a-{round}"),
            role: "captain".into(),
            parts: vec![PartView::Text(prose)],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        for (step, (name, summary)) in [
            ("bash", format!("tail -n 200 /var/log/queue/soak-{round}.err")),
            ("read", format!("crates/queue/src/retry-{round}.rs")),
            ("bash", format!("grep -c 'dropped=' /var/log/queue/soak-{round}.err")),
            ("read", format!("crates/queue/src/worker-{round}.rs")),
        ]
        .into_iter()
        .enumerate()
        {
            entries.push(EntryView {
                id: format!("long-tool-{round}-{step}"),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: format!("long-call-{round}-{step}"),
                    name: name.into(),
                    command: format!("{name} · {summary}"),
                    output: vec![format!("output line for round {round} step {step}")],
                    done: true,
                    exit_code: None, duration_ms: None,
                    status: None,
                }],

                route: None,
                reply_to: None,
                duration_ms: None,
            });
        }
        entries.push(EntryView {
            id: format!("long-r-{round}"),
            role: "routine".into(),
            parts: vec![PartView::Text(format!("Routine · hourly soak sample {round} recorded"))],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
    }
    ThreadView {
        id: "timeline-long".into(),
        title: String::new(),
        entries,
        live: LiveView::default(),
    }
}

/// FIXTURE DATA: the long thread pinned at its top, the first fixture render of the
/// virtualized timeline's reading position.
fn attach_long_timeline(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "timeline-long".into();
    state.rail_open = false;
    let thread = timeline_long_thread();
    if let Some(captain) = state.snapshot.captains.iter_mut().find(|captain| captain.id == "quality-lead") {
        captain.threads.push(thread);
    } else {
        state.snapshot.captains.push(CaptainView {
            id: "quality-lead".into(),
            name: "Performance Reviews Quarterly Insights".into(),
            turn: TurnState::Idle,
            threads: vec![thread],
        });
    }
}

pub fn timeline_long_top_scene(state: &mut State) {
    attach_long_timeline(state);
    state.conversation_scrolls.insert("timeline-long".into(), rune::Live::new(0.0));
}

/// FIXTURE DATA: the same long thread at its bottom, pinned to the newest entry.
pub fn timeline_long_bottom_scene(state: &mut State) {
    attach_long_timeline(state);
    state.conversation_scrolls.insert("timeline-long".into(), rune::Live::new(-1.0));
}

/// The reply text a streaming frame shows part-way through, and the settled entry keeps
/// verbatim: one fixture, two states, so the streamed-then-settled pair is the same words.
pub const REPLY_FIXTURE_TEXT: &str = "The eviction pool saturates first: 12,000 descriptors against a 65-second keepalive, 2,900 of them idle at the peak.\n\nThe retry path is not the ceiling — bounded jitter converges after three attempts — so the soak names the connection table and the keepalive reaper, not the backoff.\n\nNext I will hold the two counts against the staging window and write the limit down with its measured numbers.";

fn reply_fixture_thread(state: &mut State) {
    state.page = Page::Thread;
    state.thread = "reply-fixture".into();
    state.rail_open = false;
    let thread = ThreadView {
        id: "reply-fixture".into(),
        title: String::new(),
        entries: vec![EntryView {
            id: "reply-p".into(),
            role: "person".into(),
            parts: vec![PartView::Text("Which limit gives way first before Friday's release?".into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        }],
        live: LiveView::default(),
    };
    if let Some(captain) = state.snapshot.captains.iter_mut().find(|captain| captain.id == "quality-lead") {
        captain.turn = TurnState::Working;
        captain.threads.push(thread);
    }
}

/// FIXTURE DATA: the reply mid-stream, its paced prefix part-way through the first paragraph,
/// with the live row's attribution mark still breathing. The pace clock is pinned so a still
/// render holds this exact frame.
pub fn reply_mid_stream_scene(state: &mut State) {
    reply_fixture_thread(state);
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "reply-fixture")
    {
        thread.live = LiveView {
            entry: "reply-live".into(),
            state: TurnState::Working,
            streaming: true,
            works: vec![WorkLive {
                work: None,
                entry: "reply-live".into(),
                thinking: "Hold the eviction count against the keepalive before naming the limit.".into(),
                text: REPLY_FIXTURE_TEXT.into(),
                streaming: true,
                settled: false,
                ..WorkLive::default()
            }],
            ..LiveView::default()
        };
    }
    let chars = REPLY_FIXTURE_TEXT.chars().count();
    let shown = chars / 3;
    state.stream_pace.insert(
        ("reply-fixture".into(), "entry-reply-live".into()),
        crate::state::StreamPace {
            target: REPLY_FIXTURE_TEXT.into(),
            chars,
            shown,
            at: 1.0e9,
            acc: 0.0,
            active: true,
            last_seen: 1.0e9,
        },
    );
    state.clock = 1.0e9;
}

/// FIXTURE DATA: the same reply after settlement — the stored entry under the same id and
/// keys, with its text rendered identically to the settled transcript.
pub fn reply_settled_scene(state: &mut State) {
    reply_fixture_thread(state);
    if let Some(thread) = state
        .snapshot
        .captains
        .iter_mut()
        .flat_map(|captain| captain.threads.iter_mut())
        .find(|thread| thread.id == "reply-fixture")
    {
        thread.entries.push(EntryView {
            id: "reply-live".into(),
            role: "captain".into(),
            parts: vec![PartView::Text(REPLY_FIXTURE_TEXT.into())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        thread.live = LiveView {
            entry: "reply-live".into(),
            state: TurnState::Idle,
            ..LiveView::default()
        };
    }
    if let Some(captain) = state.snapshot.captains.iter_mut().find(|captain| captain.id == "quality-lead") {
        captain.turn = TurnState::Idle;
    }
}


/// FIXTURE DATA, not the daemon: a unified diff across three files with a long hunk whose
/// leading, middle and trailing context runs fold, a whitespace-only change beside a real one,
/// a second hunk separated by omitted lines, a new file and a small edit.
pub const DIFF_FIXTURE_PATCH: &str = r##"diff --git a/crates/monkey/src/diff.rs b/crates/monkey/src/diff.rs
index 1c4b6a0..e8f2d31 100644
--- a/crates/monkey/src/diff.rs
+++ b/crates/monkey/src/diff.rs
@@ -10,28 +10,29 @@ impl DiffState {
 //! The diff viewer: a self-contained window component for unified patches.
 //!
 //! The module owns its own parsing, view state and Rune layout so a dispatch
 //! result or a pull request can drop it in later without touching the transcript.
 //! It parses git-style unified diffs into files, hunks and lines; renders
 //! unified or side-by-side rows; folds long context runs that can be opened a
 //! step at a time; can hide whitespace-only changes; and reports file and
 //! change statistics, binary files and empty diffs.
-    let mut parts = raw.split(',');
-    let start = parts.next()?.trim().parse().ok()?;
+    let mut parts = raw.split(",");
+    let start = parts.next()?.trim().parse::<u32>().ok()?;
+    let count = parts.next().map(|v| v.trim().parse().ok()).transpose()?;
     // The first number is the start line, the second the count.
     // A range without a comma means one line.
     if raw.is_empty() {
         return None;
     }
     let text = raw.trim();
     let (start, count) = text.split_once(',')?;
     Some((start.parse().ok()?, count.parse().ok()?))
 }
-    let ready = true;
-    let count = files.len();
+  let ready = true;
+    let count = state.doc.files.len();

 /// The header as a patch writes it.
 pub fn header(&self) -> String {
     let range = |start: u32, count: u32| {
         if count == 1 { format!("{start}") } else { format!("{start},{count}") }
     };
     format!("@@ -{range} +{range} @@")
@@ -44,8 +45,8 @@ fn draw(part: &PartView, key: &str) -> El {
 fn draw(part: &PartView, key: &str) -> El {
     draw_in(part, key, theme::BODY)
 }
-
+    let pane = diff_pane::<S>(s, diff);

 /// One plain line of prose, wrapped.
 fn prose_line(key: &str, line: &str) -> El {
     text(line).key(key).w_full()
diff --git a/crates/monkey/src/theme.rs b/crates/monkey/src/theme.rs
index 2222222..3333333 100644
--- a/crates/monkey/src/theme.rs
+++ b/crates/monkey/src/theme.rs
@@ -119,5 +119,6 @@ pub fn line() -> Color {
     Color::WHITE.alpha(0.09)
 }

+/// Additions use the green-tinted diff surface.
 pub fn ground() -> Color {
     ink("#09090A")
diff --git a/docs/diff-viewer.md b/docs/diff-viewer.md
new file mode 100644
index 0000000..4444444
--- /dev/null
+++ b/docs/diff-viewer.md
@@ -0,0 +1,4 @@
+# Diff viewer
+
+Unified and side-by-side views over one virtualized row list.
+Context folds open with the lines the diff carries.
"##;

/// FIXTURE DATA: binary content and a mode-only change, appended to the main fixture and
/// marked truncated to show the large-diff notice honestly.
const DIFF_FIXTURE_EXTRA: &str = r##"diff --git a/assets/mark.png b/assets/mark.png
index 1111111..2222222 100644
Binary files a/assets/mark.png and b/assets/mark.png differ
diff --git a/scripts/deploy.sh b/scripts/deploy.sh
old mode 100644
new mode 100755
"##;

/// The fixture document the diff scenes share.
pub fn diff_fixture_doc() -> crate::diff::DiffDoc {
    crate::diff::DiffDoc::parse(DIFF_FIXTURE_PATCH)
}

fn diff_fixture(state: &mut State, doc: crate::diff::DiffDoc) -> &mut crate::diff::DiffState {
    state.rail_open = false;
    state.diff_fixture = Some(crate::diff::DiffState::new(doc));
    state.diff_fixture.as_mut().expect("the diff fixture is installed")
}

/// FIXTURE DATA: the diff viewer on its fixture route, unified view.
pub fn diff_unified_fixture_scene(state: &mut State) {
    diff_fixture(state, diff_fixture_doc());
}

/// FIXTURE DATA: the same diff in side-by-side view.
pub fn diff_side_by_side_fixture_scene(state: &mut State) {
    diff_fixture(state, diff_fixture_doc()).set_mode(crate::diff::DiffMode::SideBySide);
}

/// FIXTURE DATA: every folded context run in the first hunk opened a step at a time.
pub fn diff_context_expanded_fixture_scene(state: &mut State) {
    let diff = diff_fixture(state, diff_fixture_doc());
    for start in [0usize, 16, 29] {
        diff.reveal_gap(0, 0, start, crate::diff::CONTEXT_STEP);
    }
}

/// FIXTURE DATA: the whitespace toggle on, so the edge-whitespace pair is ignored.
pub fn diff_whitespace_fixture_scene(state: &mut State) {
    diff_fixture(state, diff_fixture_doc()).set_ignore_whitespace(true);
}

/// FIXTURE DATA: an empty diff, the honest clean state.
pub fn diff_empty_fixture_scene(state: &mut State) {
    diff_fixture(state, crate::diff::DiffDoc::parse(""));
}

/// FIXTURE DATA: a truncated large diff carrying a binary file and a mode-only change.
pub fn diff_states_fixture_scene(state: &mut State) {
    let text = format!("{DIFF_FIXTURE_PATCH}{DIFF_FIXTURE_EXTRA}");
    diff_fixture(state, crate::diff::DiffDoc::parse_read(&text, true));
}

/// FIXTURE DATA: a settled dispatch whose changed list names the diff fixture's three paths.
fn dispatch_changes_dispatch(state: &mut State) -> &mut crate::state::ConversationDispatch {
    dispatch_scene(state, "settled", false);
    let dispatch = state.snapshot.captains.last_mut()
        .and_then(|captain| captain.threads.last_mut())
        .and_then(|thread| thread.live.dispatches.get_mut("dispatch-1"))
        .expect("the settled fixture dispatch");
    dispatch.branch = Some("feat/queue-retry".into());
    if let Some(result) = &mut dispatch.result {
        result.changed = vec![
            "crates/monkey/src/diff.rs".into(),
            "crates/monkey/src/theme.rs".into(),
            "docs/diff-viewer.md".into(),
        ];
    }
    dispatch
}

/// FIXTURE DATA: the changed-files reply for the diff fixture's branch.
pub fn dispatch_files_fixture() -> crate::dispatch_diff::DispatchFiles {
    use crate::dispatch_diff::{ChangeStatus, ChangedFile, DispatchFiles};
    DispatchFiles {
        dispatch: "dispatch-1".into(),
        branch: "feat/queue-retry".into(),
        base: "9d293ab4a3558e5a04a6865965064dc1e5e75bfe".into(),
        changes: vec![
            ChangedFile {
                status: ChangeStatus::Modified,
                path: "crates/monkey/src/diff.rs".into(),
                from: None,
            },
            ChangedFile {
                status: ChangeStatus::Modified,
                path: "crates/monkey/src/theme.rs".into(),
                from: None,
            },
            ChangedFile {
                status: ChangeStatus::Added,
                path: "docs/diff-viewer.md".into(),
                from: None,
            },
        ],
    }
}

/// FIXTURE DATA: the truncated branch's five changes, including a binary and a mode-only file.
pub fn dispatch_files_truncated_fixture() -> crate::dispatch_diff::DispatchFiles {
    let mut files = dispatch_files_fixture();
    files.changes.push(crate::dispatch_diff::ChangedFile {
        status: crate::dispatch_diff::ChangeStatus::Modified,
        path: "assets/mark.png".into(),
        from: None,
    });
    files.changes.push(crate::dispatch_diff::ChangedFile {
        status: crate::dispatch_diff::ChangeStatus::Modified,
        path: "scripts/deploy.sh".into(),
        from: None,
    });
    files
}

/// FIXTURE DATA: the diff reply for the fixture's branch, cut at the wire limit when asked.
pub fn dispatch_diff_fixture(truncated: bool) -> crate::dispatch_diff::DispatchDiff {
    let text = if truncated {
        format!("{DIFF_FIXTURE_PATCH}{DIFF_FIXTURE_EXTRA}")
    } else {
        DIFF_FIXTURE_PATCH.to_string()
    };
    crate::dispatch_diff::DispatchDiff {
        dispatch: "dispatch-1".into(),
        branch: "feat/queue-retry".into(),
        base: "9d293ab4a3558e5a04a6865965064dc1e5e75bfe".into(),
        text,
        truncated,
    }
}

/// FIXTURE DATA: the settled dispatch row with its changed list, pane closed (before opening).
pub fn dispatch_changes_fixture_scene(state: &mut State) {
    dispatch_changes_dispatch(state);
}

/// FIXTURE DATA: the changes pane open beside the conversation, unified view, all files.
pub fn dispatch_diff_unified_fixture_scene(state: &mut State) {
    dispatch_changes_dispatch(state);
    state.open_dispatch_diff_fixture(
        "dispatch-1",
        dispatch_files_fixture(),
        dispatch_diff_fixture(false),
        None,
    );
}

/// FIXTURE DATA: the changes pane open in side-by-side view with one file selected.
pub fn dispatch_diff_side_by_side_fixture_scene(state: &mut State) {
    dispatch_changes_dispatch(state);
    state.open_dispatch_diff_fixture(
        "dispatch-1",
        dispatch_files_fixture(),
        dispatch_diff_fixture(false),
        Some("crates/monkey/src/diff.rs"),
    );
    if let Some(diff) = state.dispatch_diff.as_mut().and_then(|pane| pane.diff.as_mut()) {
        diff.set_mode(crate::diff::DiffMode::SideBySide);
    }
}

/// FIXTURE DATA: a branch whose diff the wire cut at 512 KiB, with binary and mode-only files.
pub fn dispatch_diff_truncated_fixture_scene(state: &mut State) {
    dispatch_changes_dispatch(state);
    state.open_dispatch_diff_fixture(
        "dispatch-1",
        dispatch_files_truncated_fixture(),
        dispatch_diff_fixture(true),
        None,
    );
}

/// FIXTURE DATA: a settled dispatch whose branch changed nothing.
pub fn dispatch_diff_empty_fixture_scene(state: &mut State) {
    let dispatch = dispatch_changes_dispatch(state);
    if let Some(result) = &mut dispatch.result {
        result.changed.clear();
    }
    let files = crate::dispatch_diff::DispatchFiles {
        dispatch: "dispatch-1".into(),
        branch: "feat/queue-retry".into(),
        base: "9d293ab4a3558e5a04a6865965064dc1e5e75bfe".into(),
        changes: Vec::new(),
    };
    let diff = crate::dispatch_diff::DispatchDiff {
        dispatch: "dispatch-1".into(),
        branch: "feat/queue-retry".into(),
        base: "9d293ab4a3558e5a04a6865965064dc1e5e75bfe".into(),
        text: String::new(),
        truncated: false,
    };
    state.open_dispatch_diff_fixture("dispatch-1", files, diff, None);
}

/// FIXTURE DATA: a failed dispatch with no branch, showing the daemon's refusal verbatim.
pub fn dispatch_diff_error_fixture_scene(state: &mut State) {
    dispatch_scene(state, "failed", false);
    state.fail_dispatch_diff_fixture(
        "dispatch-1",
        "dispatch dispatch-1 has no branch to read: it has not settled, or the engine recorded none"
            .into(),
    );
}

/// FIXTURE DATA: labelled before/after images for the dispatch evidence fixture.
pub const EVIDENCE_BEFORE_PNG: &[u8] = include_bytes!("../assets/evidence/before.png");
pub const EVIDENCE_AFTER_PNG: &[u8] = include_bytes!("../assets/evidence/after.png");

/// FIXTURE DATA: every evidence shape on one settled dispatch — an image pair, a mermaid
/// diagram pair, a proof excerpt pair and a daemon note about a missing artifact.
pub fn dispatch_evidence_fixture() -> Vec<crate::evidence::EvidenceItem> {
    use crate::evidence::{EvidenceBody, EvidenceItem, EvidenceKind};
    let diagram_before = "flowchart TD\n  A[Request] --> B{Cached?}\n  B -->|yes| C[Serve]\n  B -->|no| D[Fetch]";
    let diagram_after = "flowchart TD\n  A[Request] --> B{Cached?}\n  B -->|yes| C[Serve]\n  B -->|no| D[Fetch]\n  D --> E[Store]";
    let proof_before = "$ curl -s localhost/retry\nretry after 0ms -> 429\nretry after 0ms -> 429";
    let proof_after = "$ curl -s localhost/retry\nretry after 250ms -> 200\nretry after 750ms -> 200";
    let note = "missing: monkey-evidence/detail.png was not found on the branch or worktree";
    let inline = |index: usize, kind: EvidenceKind, label: &str, content: &str| EvidenceItem {
        index,
        kind,
        label: label.to_string(),
        size: Some(content.len() as u64),
        body: EvidenceBody::Inline(content.to_string()),
    };
    vec![
        EvidenceItem {
            index: 0,
            kind: EvidenceKind::ImageBefore,
            label: "Before".into(),
            size: Some(EVIDENCE_BEFORE_PNG.len() as u64),
            body: EvidenceBody::File {
                path: "dispatches/dispatch-1/evidence/monkey-evidence/before.png".into(),
            },
        },
        EvidenceItem {
            index: 1,
            kind: EvidenceKind::ImageAfter,
            label: "After".into(),
            size: Some(EVIDENCE_AFTER_PNG.len() as u64),
            body: EvidenceBody::File {
                path: "dispatches/dispatch-1/evidence/monkey-evidence/after.png".into(),
            },
        },
        inline(2, EvidenceKind::DiagramBefore, "Before", diagram_before),
        inline(3, EvidenceKind::DiagramAfter, "After", diagram_after),
        inline(4, EvidenceKind::ProofBefore, "Failing input", proof_before),
        inline(5, EvidenceKind::ProofAfter, "After", proof_after),
        EvidenceItem {
            index: 6,
            kind: EvidenceKind::Note,
            label: "After".into(),
            size: Some(note.len() as u64),
            body: EvidenceBody::Inline(note.to_string()),
        },
    ]
}

/// FIXTURE DATA: the settled dispatch row carrying every evidence shape, detail pane closed.
pub fn dispatch_evidence_group_fixture_scene(state: &mut State) {
    let dispatch = dispatch_changes_dispatch(state);
    if let Some(result) = &mut dispatch.result {
        result.evidence = dispatch_evidence_fixture();
    }
}

/// FIXTURE DATA: the evidence surface open beside the settled dispatch, image pair decoded.
pub fn dispatch_evidence_fixture_scene(state: &mut State) {
    let dispatch = dispatch_changes_dispatch(state);
    if let Some(result) = &mut dispatch.result {
        result.evidence = dispatch_evidence_fixture();
    }
    state.open_dispatch_evidence_fixture(
        "dispatch-1",
        dispatch_files_fixture(),
        dispatch_diff_fixture(false),
        &[
            (0, EVIDENCE_BEFORE_PNG.to_vec()),
            (1, EVIDENCE_AFTER_PNG.to_vec()),
        ],
    );
}

/// FIXTURE DATA: the pull request overview the PR pane scenes show.
pub fn pull_overview_fixture() -> crate::state::PullOverviewView {
    crate::state::PullOverviewView {
        repo: "charliemartin0/monkey".to_string(),
        number: 84,
        title: "Add the pull request pane beside the conversation".to_string(),
        state: "open".to_string(),
        draft: true,
        url: FIXTURE_PULL_URL.to_string(),
        base: "main".to_string(),
        head: "feat/pr-pane".to_string(),
        mergeable: Some("mergeable".to_string()),
        review_decision: Some("review_required".to_string()),
        approvals: 0,
        additions: 412,
        deletions: 37,
        body: "Shows a pull request beside the conversation: its state, branches, checks and comments.\n\n## What the pane carries\n\n- the title, body, base and head from the daemon\n- a checks verdict that lists failing and pending checks\n- comments in the daemon's newest-first order, with a reply composer\n\n```rust\nlet pane = state.shown_pull();\n```".to_string(),
        issues: Vec::new(),
    }
}

/// FIXTURE DATA: one failing check and two pending checks from the rollup shape.
pub fn pull_checks_fixture() -> crate::state::PullChecksView {
    crate::state::PullChecksView {
        repo: "charliemartin0/monkey".to_string(),
        number: 84,
        verdict: crate::state::PullVerdict::Failing,
        total: 6,
        failing: vec![crate::state::PullCheckView {
            name: "test".to_string(),
            status: "completed".to_string(),
            conclusion: Some("failure".to_string()),
            url: Some("https://github.com/charliemartin0/monkey/runs/9".to_string()),
        }],
        pending: vec![
            crate::state::PullCheckView {
                name: "lint".to_string(),
                status: "in_progress".to_string(),
                conclusion: None,
                url: Some("https://github.com/charliemartin0/monkey/runs/10".to_string()),
            },
            crate::state::PullCheckView {
                name: "ci/legacy".to_string(),
                status: "pending".to_string(),
                conclusion: None,
                url: None,
            },
        ],
    }
}

/// FIXTURE DATA: Home's cached linked-PR statuses, the failing #84 overview/checks and a
/// passing #81, so Home's completed list renders both verdicts without a daemon.
pub fn home_pull_statuses_fixture() -> std::collections::BTreeMap<String, crate::state::HomePullStatus> {
    let mut statuses = std::collections::BTreeMap::new();
    statuses.insert(
        FIXTURE_PULL_URL.to_string(),
        crate::state::HomePullStatus {
            url: FIXTURE_PULL_URL.to_string(),
            overview: Some(pull_overview_fixture()),
            checks: Some(pull_checks_fixture()),
            overview_error: None,
            checks_error: None,
            loading: false,
        },
    );
    statuses.insert(
        FIXTURE_SECOND_PULL_URL.to_string(),
        crate::state::HomePullStatus {
            url: FIXTURE_SECOND_PULL_URL.to_string(),
            overview: Some(crate::state::PullOverviewView {
                repo: "charliemartin0/monkey".to_string(),
                number: 81,
                title: "Keep the nightly sweep under its lease".to_string(),
                state: "open".to_string(),
                draft: false,
                url: FIXTURE_SECOND_PULL_URL.to_string(),
                base: "main".to_string(),
                head: "fix/sweep-lease".to_string(),
                mergeable: Some("mergeable".to_string()),
                review_decision: None,
                approvals: 1,
                additions: 64,
                deletions: 12,
                body: String::new(),
                issues: Vec::new(),
            }),
            checks: Some(crate::state::PullChecksView {
                repo: "charliemartin0/monkey".to_string(),
                number: 81,
                verdict: crate::state::PullVerdict::Passing,
                total: 4,
                failing: Vec::new(),
                pending: Vec::new(),
            }),
            overview_error: None,
            checks_error: None,
            loading: false,
        },
    );
    statuses
}

/// FIXTURE DATA: two inline review comments and one issue comment, newest first.
pub fn pull_comments_fixture() -> crate::state::PullCommentsView {
    crate::state::PullCommentsView {
        repo: "charliemartin0/monkey".to_string(),
        number: 84,
        comments: vec![
            crate::state::PullCommentView {
                id: "PRRC_2".to_string(),
                kind: crate::state::PullCommentKind::Review,
                author: "grace".to_string(),
                body: "Inline: the composer stays under the comments when the pane is narrow. Looks right to me.".to_string(),
                created_at: Some("2026-12-17T12:10:00Z".to_string()),
                path: Some("crates/monkey/src/view.rs".to_string()),
                line: Some(1142),
                resolved: Some(false),
            },
            crate::state::PullCommentView {
                id: "IC_1".to_string(),
                kind: crate::state::PullCommentKind::Issue,
                author: "ada".to_string(),
                body: "The checks row names the failing and the pending check without turning either into a button.".to_string(),
                created_at: Some("2026-12-17T11:40:00Z".to_string()),
                path: None,
                line: None,
                resolved: None,
            },
            crate::state::PullCommentView {
                id: "PRRC_1".to_string(),
                kind: crate::state::PullCommentKind::Review,
                author: "linus".to_string(),
                body: "The earlier title wording is fixed.".to_string(),
                created_at: Some("2026-12-17T09:05:00Z".to_string()),
                path: Some("crates/monkey/src/state.rs".to_string()),
                line: Some(1234),
                resolved: Some(true),
            },
        ],
    }
}

/// FIXTURE DATA: one loaded pull request pane.
pub fn pull_pane_fixture() -> crate::state::PullPane {
    let mut pane = crate::state::PullPane::new(FIXTURE_PULL_URL);
    pane.loading = false;
    pane.overview = Some(pull_overview_fixture());
    pane.checks = Some(pull_checks_fixture());
    pane.comments = Some(pull_comments_fixture());
    pane
}

fn pr_pane_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    state.issues_open = true;
    state.last_issue = Some("01m9brk0001".to_string());
    state.pulls = vec![pull_pane_fixture()];
    state.active_pull = Some(FIXTURE_PULL_URL.to_string());
}

/// FIXTURE DATA: the PR pane with checks, comments and the reply composer beside the conversation.
pub fn pr_detail_fixture_scene(state: &mut State) {
    pr_pane_scene(state);
}

/// FIXTURE DATA: the same pane with the reply composer typed, before posting.
pub fn pr_reply_fixture_scene(state: &mut State) {
    pr_pane_scene(state);
    if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
        pane.reply = rune::TextEdit::new(
            "The pending lint job is queued; I will re-read the check once it finishes.",
        );
    }
}

/// FIXTURE DATA: a reply the daemon refused, its words kept under the composer and the draft kept.
pub fn pr_reply_refused_fixture_scene(state: &mut State) {
    pr_reply_fixture_scene(state);
    if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
        pane.reply_error = Some("gh refused: HTTP 502: Reviews are not available for this repository".into());
    }
}

/// FIXTURE DATA: the title and description editor open on the loaded pull request.
pub fn pr_edit_fixture_scene(state: &mut State) {
    pr_pane_scene(state);
    if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
        let overview = pull_overview_fixture();
        pane.edit_title = rune::TextEdit::new(overview.title);
        pane.edit_body = rune::TextEdit::new(overview.body);
        pane.editing = true;
    }
}

/// FIXTURE DATA: GitHub not connected, in the daemon's own words, with no fake overview.
pub fn pr_not_connected_fixture_scene(state: &mut State) {
    pr_pane_scene(state);
    if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
        pane.loading = false;
        pane.overview = None;
        pane.checks = None;
        pane.comments = None;
        pane.overview_error = Some("gh is not logged in; run `gh auth login` on this machine".into());
    }
}

/// FIXTURE DATA: an issue detail carrying the linked pull request action that opens the pane.
pub fn pr_issue_link_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    state.issues_open = true;
    state.selected_issue = Some("01m9brk0001".to_string());
    state.last_issue = Some("01m9brk0001".to_string());
}

/// FIXTURE DATA: the PR pane with its Checks section folded.
pub fn pr_checks_collapsed_fixture_scene(state: &mut State) {
    pr_pane_scene(state);
    if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL) {
        pane.checks_open = false;
    }
}

/// The wire-shaped fixtures for the global pull request list: readable, unreadable and
/// empty repositories; open rows across every verdict group; a draft; closed and merged
/// rows; and null timestamps.
const PULLS_LIST_FIXTURE: &str = include_str!("../tests/fixtures/pulls-list.json");

/// FIXTURE DATA: the parsed `/pulls` answer from the checked-in JSON fixture.
pub fn pulls_list_fixture() -> crate::state::PullListView {
    serde_json::from_str::<serde_json::Value>(PULLS_LIST_FIXTURE)
        .ok()
        .and_then(|value| crate::state::parse_pull_list(&value).ok())
        .unwrap_or_default()
}

fn pulls_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    if let Some(project) = state.snapshot.project.as_mut() {
        project.name = "monkey".to_string();
    }
    state.snapshot.project_names = vec![
        ("brk1".to_string(), "monkey".to_string()),
        ("billing".to_string(), "billing".to_string()),
        ("queue".to_string(), "queue".to_string()),
    ];
    state.rail_open = true;
    state.page = Page::Pulls;
    state.issues_full = false;
    state.pulls_list = Some(pulls_list_fixture());
    state.pulls_loading = false;
    state.pulls_error = None;
    state.pulls_scope = None;
    state.pulls_closed = false;
    state.pulls_selected = None;
    state.pulls_scope_menu_open = false;
    state.pulls_folded.clear();
    state.pulls_empty_open = false;
    state.pulls_from = Some(Page::Home);
}

/// FIXTURE DATA: the global pull request list across every honest group and repo state.
pub fn pulls_list_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
}

/// FIXTURE DATA: the global list scoped to one project (`monkey`).
pub fn pulls_scoped_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    state.pulls_scope = Some("brk1".to_string());
}

/// FIXTURE DATA: the global list on its Recently closed view, with merged and closed rows.
pub fn pulls_closed_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    state.pulls_closed = true;
}

/// FIXTURE DATA: one unreadable repository beside readable ones and their rows.
pub fn pulls_unreadable_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    state.pulls_scope = Some("billing".to_string());
}

/// FIXTURE DATA: a 200 whose every repository is unreadable, with the daemon's own errors.
pub fn pulls_all_unreadable_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    let mut list = pulls_list_fixture();
    list.pulls.clear();
    list.cached = true;
    list.repos = vec![
        crate::state::PullRepoRow {
            repo: "acme/alpha".to_string(),
            projects: vec!["brk1".to_string()],
            readable: false,
            error: Some("gh is not logged in; run `gh auth login` on this machine".to_string()),
            fetched_at: Some("2026-12-19T15:58:00.000Z".to_string()),
        },
        crate::state::PullRepoRow {
            repo: "acme/beta".to_string(),
            projects: vec!["brk1".to_string(), "billing".to_string()],
            readable: false,
            error: Some("gh refused: HTTP 502: upstream rejected https://***@github.com/acme/beta.git denied ***".to_string()),
            fetched_at: Some("2026-12-19T15:58:00.000Z".to_string()),
        },
    ];
    state.pulls_list = Some(list);
}

/// FIXTURE DATA: readable repositories with no pull requests at all.
pub fn pulls_empty_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    let mut list = pulls_list_fixture();
    list.pulls.clear();
    list.repos.retain(|repo| repo.readable);
    list.repos.truncate(3);
    state.pulls_list = Some(list);
}

/// FIXTURE DATA: no repositories configured at all.
pub fn pulls_no_repos_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    let mut list = pulls_list_fixture();
    list.pulls.clear();
    list.repos.clear();
    state.pulls_list = Some(list);
}

/// FIXTURE DATA: the read in flight before any answer has landed.
pub fn pulls_loading_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    state.pulls_list = None;
    state.pulls_loading = true;
}

/// FIXTURE DATA: the project scope popover open over the list.
pub fn pulls_scope_menu_fixture_scene(state: &mut State) {
    pulls_fixture_scene(state);
    state.pulls_scope_menu_open = true;
}

/// Uses the projects' plain names in these scenes so the project tags read cleanly.
fn name_fixture_projects(state: &mut State) {
    if let Some(project) = state.snapshot.project.as_mut() {
        project.name = "monkey".to_string();
    }
    state.snapshot.project_names = vec![
        ("brk1".to_string(), "monkey".to_string()),
        ("billing".to_string(), "billing".to_string()),
    ];
}

/// Marks one fixture issue as belonging to a project, so cross-project keys resolve.
fn assign_issue_project<'a>(state: &'a mut State, id: &str, project: &str) -> &'a mut IssueView {
    let issue = state
        .snapshot
        .issues
        .iter_mut()
        .find(|known| known.id == id)
        .expect("the fixture issue");
    issue.project = project.to_string();
    issue.qualified_id = format!("{project}/{id}");
    issue
}

/// FIXTURE DATA: the compose form with every optional field set behind the disclosure open.
pub fn issue_compose_enriched_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    name_fixture_projects(state);
    state.issues_open = true;
    state.issue_pin = None;
    state.file_issue_in("brk1");
    if let Some(compose) = state.issue_compose.as_mut() {
        compose.title = rune::TextEdit::new("Keep the nightly sweep inside its lease");
        compose.body = rune::TextEdit::new(
            "The nightly reconciliation sweep can outlive its 90-minute lease when the shared staging cluster is busy. The worker should stop at the lease and hand the remainder to the dead-letter path.",
        );
        compose.priority = Some(crate::state::IssuePriority::High);
        compose.labels = vec!["bug".to_string(), "queue".to_string(), "nightly".to_string()];
        compose.assignee = Some("quality-lead".to_string());
        compose.pull_request = rune::TextEdit::new(FIXTURE_PULL_URL);
        compose.dispatch = Some("d-1".to_string());
        compose.thread = Some("worst-thread".to_string());
        compose.details_open = true;
        compose.picker = None;
    }
}

/// FIXTURE DATA: an enriched issue detail with readable and unreadable PR chips, dispatches
/// and threads, plus its priority and labels.
pub fn issue_detail_chips_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    name_fixture_projects(state);
    if !state.snapshot.captains.iter().any(|captain| captain.id == "py-lines") {
        state.snapshot.captains.push(crate::state::CaptainView {
            id: "py-lines".into(),
            name: "PyLines".into(),
            turn: crate::state::TurnState::Idle,
            threads: vec![crate::state::ThreadView {
                id: "py-thread".into(),
                title: "Line count".into(),
                entries: Vec::new(),
                live: crate::state::LiveView::default(),
            }],
        });
    }
    state.issues_open = true;
    state.issue_pin = None;
    state.issue_detail_error = None;
    let issue = assign_issue_project(state, "01m9brk0001", "brk1");
    issue.priority = Some(crate::state::IssuePriority::High);
    issue.labels = vec!["bug".into(), "nightly".into()];
    issue.assignee = Some("quality-lead".into());
    issue.dispatch = Some("dispatch-1".into());
    issue.thread = Some("worst-thread".into());
    issue.pulls = vec![
        crate::state::IssuePullChip {
            url: FIXTURE_PULL_URL.to_string(),
            repo: Some("charliemartin0/monkey".into()),
            number: Some(84),
            title: Some("Add the pull request pane beside the conversation".into()),
            state: Some("open".into()),
            draft: Some(true),
            verdict: Some(crate::state::PullVerdict::Failing),
            readable: true,
            error: None,
        },
        crate::state::IssuePullChip {
            url: "https://github.com/acme/private/pull/9".into(),
            repo: Some("acme/private".into()),
            number: Some(9),
            title: None,
            state: None,
            draft: None,
            verdict: None,
            readable: false,
            error: Some("gh is not logged in; run `gh auth login` on this machine".into()),
        },
    ];
    issue.dispatches = vec![
        crate::state::IssueDispatchChip {
            id: "dispatch-1".into(),
            issue: Some("01m9brk0001".into()),
            project: Some("brk1".into()),
            bot: "quality-lead".into(),
            thread: Some("worst-thread".into()),
            state: "settled".into(),
            summary: Some("Bound the retry backoff and documented the cap".into()),
            pull: Some(crate::state::ConversationPull {
                url: "https://github.com/charliemartin0/monkey/pull/81".into(),
                number: 81,
            }),
            at: "14:26".into(),
            duration_ms: None,
        },
        crate::state::IssueDispatchChip {
            id: "d-1".into(),
            issue: Some("01m9brk0001".into()),
            project: Some("brk1".into()),
            bot: "quality-lead".into(),
            thread: Some("worst-thread".into()),
            state: "running".into(),
            summary: None,
            pull: None,
            at: "14:31".into(),
            duration_ms: None,
        },
    ];
    issue.threads = vec![
        crate::state::IssueThreadChip {
            id: "worst-thread".into(),
            bot: Some("quality-lead".into()),
            project: Some("brk1".into()),
            session: Some("session-1".into()),
            unread: true,
            unread_count: 2,
        },
        crate::state::IssueThreadChip {
            id: "py-thread".into(),
            bot: Some("py-lines".into()),
            project: Some("brk1".into()),
            session: None,
            unread: false,
            unread_count: 0,
        },
    ];
    let qualified = issue.qualified();
    state.selected_issue = Some(qualified.clone());
    state.last_issue = Some(qualified);
}

/// FIXTURE DATA: the enriched detail with one property popover open, for paired renders.
fn issue_detail_popover_scene(state: &mut State, kind: crate::state::PropertyKind) {
    issue_detail_chips_fixture_scene(state);
    if let Some(key) = state.selected_issue.clone() {
        state.toggle_property_popover(crate::state::PropertyTarget::Issue(key), kind);
    }
}

pub fn issue_detail_status_fixture_scene(state: &mut State) {
    issue_detail_popover_scene(state, crate::state::PropertyKind::Status);
}

pub fn issue_detail_priority_fixture_scene(state: &mut State) {
    issue_detail_popover_scene(state, crate::state::PropertyKind::Priority);
}

pub fn issue_detail_assignee_fixture_scene(state: &mut State) {
    issue_detail_popover_scene(state, crate::state::PropertyKind::Assignee);
}

pub fn issue_detail_labels_fixture_scene(state: &mut State) {
    issue_detail_popover_scene(state, crate::state::PropertyKind::Labels);
}

/// FIXTURE DATA: the enriched detail with real comment cards and a draft in the pinned
/// composer, one comment produced by a dispatch.
pub fn issue_detail_comments_fixture_scene(state: &mut State) {
    issue_detail_chips_fixture_scene(state);
    let captain = state
        .snapshot
        .issues
        .iter()
        .find(|issue| issue.id == "01m9brk0001")
        .map(|issue| issue.captain.clone())
        .unwrap_or_else(|| "quality-lead".to_string());
    if let Some(issue) = state.snapshot.issues.iter_mut().find(|issue| issue.id == "01m9brk0001") {
        issue.body = "The nightly reconciliation sweep can outlive its 90-minute lease when the shared staging cluster is busy.".into();
        issue.pull_request = None;
        issue.pulls.clear();
        issue.dispatches.clear();
        issue.threads.clear();
        issue.comments = vec![
            crate::state::IssueCommentView {
                id: "c1".into(),
                bot: captain.clone(),
                at: "14:32".into(),
                body: "The sweep can outlive its lease when the staging cluster is busy. I can bound it and add a regression test.".into(),
                dispatch: None,
            },
            crate::state::IssueCommentView {
                id: "c2".into(),
                bot: "monkey".into(),
                at: "14:40".into(),
                body: "A dispatch settled with a proposed cap. Review the changed worker before it lands.".into(),
                dispatch: Some("dispatch-1".into()),
            },
        ];
    }
    state.issue_comment = rune::TextEdit::new("I'll bound the sweep and add a lease test.");
}

/// FIXTURE DATA: the issues surface opened full-width beside the rail.
pub fn issues_full_fixture_scene(state: &mut State) {
    issues_rows_fixture_scene(state);
    state.rail_open = true;
    state.issues_open = true;
    state.issues_full = true;
}

/// FIXTURE DATA: the PR pane with the reverse `issues[]` links back to the issues it serves.
pub fn pr_issues_fixture_scene(state: &mut State) {
    pr_pane_scene(state);
    name_fixture_projects(state);
    assign_issue_project(state, "01m9brk0001", "brk1");
    state.snapshot.issues.push(IssueView {
        id: "01m9other001".into(),
        project: "billing".into(),
        qualified_id: "billing/01m9other001".into(),
        captain: "quality-lead".into(),
        title: "Send the receipt after the retry settles".into(),
        status: Status::Todo,
        body: String::new(),
        pull_request: Some("https://github.com/charliemartin0/monkey/pull/84".into()),
        priority: Some(crate::state::IssuePriority::Urgent),
        labels: vec!["billing".into()],
        ..Default::default()
    });
    state.snapshot.project_names.push(("billing".into(), "billing".into()));
    if let Some(pane) = state.pull_mut(FIXTURE_PULL_URL)
        && let Some(overview) = pane.overview.as_mut()
    {
        overview.issues = vec![
            crate::state::PrIssueRef {
                id: "01m9brk0001".into(),
                project: "brk1".into(),
                qualified_id: "brk1/01m9brk0001".into(),
                title: "Incorrect 🌟 handling in the nightly sweep summary line".into(),
                status: Status::InProgress,
            },
            crate::state::PrIssueRef {
                id: "01m9other001".into(),
                project: "billing".into(),
                qualified_id: "billing/01m9other001".into(),
                title: "Send the receipt after the retry settles".into(),
                status: Status::Todo,
            },
        ];
    }
}

/// FIXTURE DATA: the cross-project issue list: rows from two projects, keyed by qualified id.
pub fn issues_cross_project_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    name_fixture_projects(state);
    state.issues_open = true;
    state.issue_pin = None;
    state.selected_issue = None;
    state.last_issue = None;
    for issue in &mut state.snapshot.issues {
        if issue.project.trim().is_empty() {
            issue.project = "brk1".to_string();
            issue.qualified_id = format!("brk1/{}", issue.id);
        }
    }
    state.snapshot.issues.push(IssueView {
        id: "01m9other001".into(),
        project: "billing".into(),
        qualified_id: "billing/01m9other001".into(),
        captain: "quality-lead".into(),
        title: "Send the receipt after the retry settles".into(),
        status: Status::Todo,
        body: String::new(),
        priority: Some(crate::state::IssuePriority::Urgent),
        labels: vec!["billing".into(), "bug".into()],
        ..Default::default()
    });
    state.snapshot.issues.push(IssueView {
        id: "01m9other002".into(),
        project: "billing".into(),
        qualified_id: "billing/01m9other002".into(),
        captain: "quality-lead".into(),
        title: "Reconcile the invoice totals after a failed charge".into(),
        status: Status::InProgress,
        body: String::new(),
        ..Default::default()
    });
    state.snapshot.project_names.push(("billing".into(), "billing".into()));
}

/// FIXTURE DATA: an issue detail opened from another project through its qualified id.
pub fn issue_cross_project_detail_fixture_scene(state: &mut State) {
    issues_cross_project_fixture_scene(state);
    state.selected_issue = Some("billing/01m9other001".into());
    state.last_issue = Some("billing/01m9other001".into());
}

/// FIXTURE DATA: the issues list with every metadata shape the wire can carry: priority plus a
/// readable checks-passing PR pill and assignee, an urgent row with an unreadable PR pill, a
/// labeled row, a done row, a canceled row and a legacy row with no metadata at all. All five
/// groups start open so the row set reads together.
pub fn issues_rows_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    name_fixture_projects(state);
    state.issues_open = true;
    state.issue_pin = None;
    state.selected_issue = None;
    state.last_issue = None;
    state.closed_issue_groups.clear();
    state.issue_assignee_filter = None;
    state.issue_assignee_menu_open = false;
    state.issue_search = rune::TextEdit::default();
    state.snapshot.issues = vec![
        IssueView {
            id: "01m9rws0001".into(),
            project: "brk1".into(),
            qualified_id: "brk1/01m9rws0001".into(),
            captain: "quality-lead".into(),
            title: "Bound the retry backoff on the dead-letter path".into(),
            status: Status::InReview,
            body: "The worker retries without a cap; bound it and document the ceiling.".into(),
            priority: Some(crate::state::IssuePriority::High),
            labels: vec!["bug".into(), "retry".into()],
            assignee: Some("quality-lead".into()),
            pulls: vec![crate::state::IssuePullChip {
                url: FIXTURE_PULL_URL.into(),
                repo: Some("charliemartin0/monkey".into()),
                number: Some(84),
                title: Some("Add the pull request pane beside the conversation".into()),
                state: Some("open".into()),
                draft: Some(false),
                verdict: Some(crate::state::PullVerdict::Passing),
                readable: true,
                error: None,
            }],
            ..Default::default()
        },
        IssueView {
            id: "01m9rws0002".into(),
            project: "brk1".into(),
            qualified_id: "brk1/01m9rws0002".into(),
            captain: "quality-lead".into(),
            title: "Reconcile the nightly sweep after a failed charge".into(),
            status: Status::InProgress,
            priority: Some(crate::state::IssuePriority::Urgent),
            labels: vec!["nightly".into()],
            assignee: Some("jo".into()),
            pulls: vec![crate::state::IssuePullChip {
                url: "https://github.com/acme/private/pull/9".into(),
                repo: Some("acme/private".into()),
                number: Some(9),
                title: None,
                state: None,
                draft: None,
                verdict: None,
                readable: false,
                error: Some("gh is not logged in; run `gh auth login` on this machine".into()),
            }],
            ..Default::default()
        },
        IssueView {
            id: "01m9rws0003".into(),
            project: "billing".into(),
            qualified_id: "billing/01m9rws0003".into(),
            captain: "quality-lead".into(),
            title: "Retry the invoice settlement after a failed charge".into(),
            status: Status::InReview,
            priority: Some(crate::state::IssuePriority::Low),
            labels: vec!["billing".into()],
            assignee: Some("quality-lead".into()),
            ..Default::default()
        },
        IssueView {
            id: "01m9rws0004".into(),
            project: "brk1".into(),
            qualified_id: "brk1/01m9rws0004".into(),
            captain: "quality-lead".into(),
            title: "Ship the dead-letter runbook".into(),
            status: Status::Done,
            priority: Some(crate::state::IssuePriority::Medium),
            labels: vec!["docs".into()],
            assignee: Some("py-lines".into()),
            ..Default::default()
        },
        IssueView {
            id: "01m9rws0005".into(),
            project: "brk1".into(),
            qualified_id: "brk1/01m9rws0005".into(),
            captain: "quality-lead".into(),
            title: "Superseded by the new sweep worker".into(),
            status: Status::Canceled,
            ..Default::default()
        },
        IssueView {
            id: "01m9leg0006".into(),
            captain: "quality-lead".into(),
            title: "S".into(),
            status: Status::Todo,
            ..Default::default()
        },
    ];
}

/// FIXTURE DATA: the row set narrowed by both the bot-assignee filter and the local search.
pub fn issues_filtered_fixture_scene(state: &mut State) {
    issues_rows_fixture_scene(state);
    state.issue_assignee_filter = Some("quality-lead".into());
    state.issue_search = rune::TextEdit::new("retry");
}

/// FIXTURE DATA: the bot-assignee filter popover open over the row set, All bots current.
pub fn issues_bot_menu_fixture_scene(state: &mut State) {
    issues_rows_fixture_scene(state);
    state.issue_assignee_filter = None;
    state.issue_assignee_menu_open = true;
}

/// FIXTURE DATA: the row set with no row matching a search, so the no-match card shows.
pub fn issues_no_match_fixture_scene(state: &mut State) {
    issues_rows_fixture_scene(state);
    state.issue_search = rune::TextEdit::new("no-such-issue");
}

/// FIXTURE DATA: the pane with no issues at all, so the honest empty card shows.
pub fn issues_empty_fixture_scene(state: &mut State) {
    bot_conversation_closed_scene(state);
    name_fixture_projects(state);
    state.issues_open = true;
    state.issue_pin = None;
    state.selected_issue = None;
    state.last_issue = None;
    state.issue_assignee_filter = None;
    state.issue_assignee_menu_open = false;
    state.issue_search = rune::TextEdit::default();
    state.snapshot.issues.clear();
}

/// A daemon that is not a daemon: the fixture's data, and a send that only echoes.
#[derive(Default)]
pub struct DemoBackend {
    snapshot: Mutex<Snapshot>,
}

impl DemoBackend {
    pub fn new() -> DemoBackend {
        DemoBackend {
            snapshot: Mutex::new(snapshot()),
        }
    }
}

impl Backend for DemoBackend {
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().expect("demo snapshot").clone())
    }

    fn send(&self, text: &str) -> Result<(), String> {
        let mut snapshot = self.snapshot.lock().expect("demo snapshot");
        let thread = snapshot
            .captains
            .first_mut()
            .and_then(|captain| captain.threads.first_mut())
            .ok_or_else(|| "no thread to answer on".to_string())?;
        let next = thread.entries.len();
        thread.entries.push(EntryView {
            id: format!("sent-{next}"),
            role: "person".to_string(),
            parts: vec![PartView::Text(text.to_string())],

            route: None,
            reply_to: None,
            duration_ms: None,
        });
        Ok(())
    }

    fn set_issue_status(&self, project: &str, issue: &str, status: &str) -> Result<(), String> {
        let mut snapshot = self.snapshot.lock().expect("demo snapshot");
        let found = snapshot
            .issues
            .iter_mut()
            .find(|known| {
                known.matches_key(issue)
                    && (project.is_empty() || known.project.is_empty() || known.project == project)
            })
            .ok_or_else(|| format!("no issue {issue}"))?;
        found.status = Status::parse(status);
        Ok(())
    }

    fn file_issue(
        &self,
        project: &str,
        bot: Option<&str>,
        fields: &crate::state::IssueCreate,
    ) -> Result<IssueView, String> {
        let mut snapshot = self.snapshot.lock().expect("demo snapshot");
        let id = format!("01m9demo{:04}", snapshot.issues.len());
        let issue = IssueView {
            id: id.clone(),
            project: project.to_string(),
            qualified_id: format!("{project}/{id}"),
            captain: bot.unwrap_or("monkey").to_string(),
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
        snapshot.issues.push(issue.clone());
        Ok(issue)
    }

    fn poll_live(&self, fetch_asks: bool) -> Result<crate::state::LiveReply, String> {
        let snapshot = self.snapshot.lock().expect("demo snapshot").clone();
        let mut threads = Vec::new();
        let mut captains = Vec::new();
        for captain in &snapshot.captains {
            captains.push((captain.id.clone(), captain.turn));
            for thread in &captain.threads {
                threads.push(crate::state::ThreadLive {
                    unread: None,
                    thread: thread.id.clone(),
                    status: thread.live.state,
                    open_asks: snapshot
                        .asks
                        .iter()
                        .filter(|ask| {
                            ask.thread == thread.id
                                && ask.resolution == AskResolution::Open
                        })
                        .count(),
                    entry: thread.live.entry.clone(),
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
                    thinking_blocks: Vec::new(),
                });
            }
        }
        Ok(crate::state::LiveReply {
            threads,
            captains,
            asks: fetch_asks.then_some(snapshot.asks),
        })
    }

    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        let mut snapshot = self.snapshot.lock().expect("demo snapshot");
        let found = snapshot
            .asks
            .iter_mut()
            .find(|known| known.id == ask)
            .ok_or_else(|| format!("no ask {ask}"))?;
        found.resolution = AskResolution::Answered {
            answer: answer.unwrap_or(if decline { "Decline" } else { "" }).to_string(),
            at: "10:14".to_string(),
        };
        Ok(())
    }

    /// A scene's tool calls carry no output behind them: the fixture draws the tail it
    /// already has, and nothing in a scene asks for the rest.
    fn tool_output(&self, call: &str) -> Result<crate::state::ToolOutput, String> {
        Err(format!("a scene has no output for {call}"))
    }
}

/// FIXTURE DATA: the non-degraded route decision a settled dispatch carries: the chosen model
/// and the daemon's own reason, whole.
pub fn route_fixture() -> crate::route::WorkRoute {
    crate::route::WorkRoute {
        model: Some("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017".into()),
        reason: "prefer_subscription: usage 12.3% leaves 47.7% above the 40.0% reserve; chose the strongest subscription-eligible model (burn 0.80)".into(),
        backend: "rules".into(),
        degraded: None,
        abilities_version: Some("aa-coding-agents-2026-12-18".into()),
        prices_version: Some("prices-2026-12-18".into()),
    }
}

/// FIXTURE DATA: a degraded route decision: the daemon left the engine default and said why.
pub fn degraded_route_fixture() -> crate::route::WorkRoute {
    crate::route::WorkRoute {
        model: None,
        reason: "quota_unknown: no budget snapshot; left to the engine default".into(),
        backend: "rules".into(),
        degraded: Some("quota_unknown".into()),
        ..crate::route::WorkRoute::default()
    }
}

/// FIXTURE DATA: the `GET /config/route` body as the daemon writes it for an enabled
/// subscription rules route with a readable quota.
pub fn route_view_fixture() -> serde_json::Value {
    serde_json::json!({
        "config_version": 1,
        "route": {
            "enabled": true,
            "mode": "subscription",
            "backend": "rules",
            "modes": ["subscription", "priced"],
            "backends": ["rules", "jev"],
            "reserve_pct": 40.0,
            "spend_down_hours": 24.0,
            "allow_overage": false,
            "models": [
                {
                    "model": "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
                    "strength": 0.7,
                    "burn": 0.8,
                    "subscription_eligible": true,
                    "context_tokens": 128000,
                    "ability": 0.72
                }
            ],
            "ability_floor": 0.6,
            "price_overrides": [],
            "abilities": {
                "snapshot_version": "aa-coding-agents-2026-12-18",
                "source": "fixture",
                "index_version": "1",
                "fetched_at": "2026-12-18T00:00:00Z"
            },
            "prices": {
                "snapshot_version": "prices-2026-12-18",
                "source": "fixture",
                "fetched_at": "2026-12-18T00:00:00Z"
            },
            "subscription": {
                "provider": "synthetic",
                "quota_base_url": "https://api.synthetic.new",
                "key_file": "/home/otter/.local/share/monkey/model.key",
                "key": "present",
                "refresh_secs": 60
            }
        },
        "quota": {
            "state": "ok",
            "budget": {
                "usage_pct": 12.3,
                "renews_at": "2027-01-01T00:00:00Z",
                "limit": 100,
                "source": "subscription",
                "fetched_at": "2026-12-18T12:00:00Z"
            },
            "reason": null
        }
    })
}

/// Adds a fixture thread to the quality-lead bot and opens it, with the rail collapsed so the
/// centred conversation column carries the scene.
fn push_trace_thread(state: &mut State, id: &str, entries: Vec<EntryView>, live: LiveView) {
    state.page = Page::Thread;
    state.thread = id.to_string();
    state.rail_open = false;
    if let Some(captain) = state.snapshot.captains.iter_mut().find(|captain| captain.id == "quality-lead") {
        captain.threads.push(ThreadView {
            id: id.to_string(),
            title: String::new(),
            entries,
            live,
        });
    }
}

/// FIXTURE DATA, not the daemon: a settled assistant turn whose wire entry carries the
/// measured elapsed time (`duration_ms`) and a routing decision, so the settled line shows
/// `Worked for 2m 14s` beside the whole route reason.
pub fn trace_worked_fixture_scene(state: &mut State) {
    push_trace_thread(
        state,
        "trace-worked-thread",
        vec![
            EntryView {
                id: "trace-worked-person".into(),
                role: "person".into(),
                parts: vec![PartView::Text("Can the retry ceiling land before Friday's release?".into())],
                ..Default::default()
            },
            EntryView {
                id: "trace-worked-answer".into(),
                role: "captain".into(),
                parts: vec![PartView::Text(
                    "Yes — the ceiling is capped at thirty seconds, the restart path is covered, and the workspace suite is green.".into(),
                )],
                route: Some(route_fixture()),
                duration_ms: Some(134_000),
                ..Default::default()
            },
        ],
        LiveView::default(),
    );
}

/// FIXTURE DATA, not the daemon: two stored tool calls expanded to their terminal blocks —
/// a successful call with `exit 0 · 0.7s` and a failed call with `exit 3 · 1.2s` in the
/// danger tone, its row label also quiet danger.
pub fn trace_tool_footer_fixture_scene(state: &mut State) {
    push_trace_thread(
        state,
        "trace-tools-thread",
        vec![
            EntryView {
                id: "trace-tools-person".into(),
                role: "person".into(),
                parts: vec![PartView::Text("Run the suite and show me the failing run.".into())],
                ..Default::default()
            },
            EntryView {
                id: "trace-tool-ok".into(),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: "call-ok".into(),
                    name: "bash".into(),
                    command: "bash · cargo test --workspace".into(),
                    output: vec!["test result: ok. 377 passed".into(), "test result: ok. 112 passed".into()],
                    done: true,
                    exit_code: Some(0),
                    duration_ms: Some(700),
                    status: Some("ok".into()),
                }],
                ..Default::default()
            },
            EntryView {
                id: "trace-tool-failed".into(),
                role: "captain".into(),
                parts: vec![PartView::Tool {
                    call: "call-failed".into(),
                    name: "bash".into(),
                    command: "bash · cargo test -p queue-processor -- retry".into(),
                    output: vec!["error: retry delay exceeded the ceiling".into(), "test result: FAILED. 18 passed; 1 failed".into()],
                    done: true,
                    exit_code: Some(3),
                    duration_ms: Some(1200),
                    status: Some("failed".into()),
                }],
                ..Default::default()
            },
        ],
        LiveView::default(),
    );
    state.expanded_tools.push("tool-group-trace-tool-ok-tools".into());
    state.expanded_tools.push("part-trace-tool-ok-0-row".into());
    state.expanded_tools.push("part-trace-tool-failed-0-row".into());
}

/// FIXTURE DATA, not the daemon: a live thinking block whose engine reported a measured
/// 19-second duration, rendering the settled `Thought for 19s` row wording.
pub fn trace_thought_fixture_scene(state: &mut State) {
    let thought = "The soak log says the eviction pool saturates before the retry path does. I should hold the count against the keepalive before naming it.";
    push_trace_thread(
        state,
        "trace-thought-thread",
        vec![EntryView {
            id: "trace-thought-person".into(),
            role: "person".into(),
            parts: vec![PartView::Text("Which limit gives way first?".into())],
            ..Default::default()
        }],
        LiveView {
            streaming: true,
            state: TurnState::Working,
            works: vec![WorkLive {
                work: None,
                entry: "trace-thought-live".into(),
                thinking: thought.into(),
                thinking_blocks: vec![ThinkingBlockView {
                    id: "msg-3".into(),
                    text: thought.into(),
                    started_at: None,
                    duration_ms: Some(19_000),
                }],
                text: String::new(),
                tools: Vec::new(),
                streaming: true,
                settled: false,
                started_at: start_seconds_ago(19),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
}

/// FIXTURE DATA, not the daemon: a live turn whose tools detail is open — one finished call
/// carrying its measured 0.7s duration and `exit 0`, beside a call still running with every
/// metric still null.
pub fn trace_live_tool_fixture_scene(state: &mut State) {
    push_trace_thread(
        state,
        "trace-live-tools-thread",
        vec![EntryView {
            id: "trace-live-tools-person".into(),
            role: "person".into(),
            parts: vec![PartView::Text("Check the soak log against the retry path.".into())],
            ..Default::default()
        }],
        LiveView {
            streaming: true,
            state: TurnState::Working,
            works: vec![WorkLive {
                work: None,
                entry: "trace-live-tools".into(),
                thinking: String::new(),
                thinking_blocks: Vec::new(),
                text: "Reading the soak log now.".into(),
                tools: vec![
                    LiveToolView {
                        call: "call-soak".into(),
                        name: "bash".into(),
                        summary: "tail -n 200 /var/log/queue/soak.err".into(),
                        tail: vec!["00:04:31.556 WARN eviction pool saturated: 12,000/12,000".into()],
                        lines: 1,
                        done: true,
                        duration_ms: Some(700),
                        exit_code: Some(0),
                        status: Some("ok".into()),
                    },
                    LiveToolView {
                        call: "call-retry".into(),
                        name: "bash".into(),
                        summary: "rg -n 'backoff|jitter' crates/queue".into(),
                        tail: Vec::new(),
                        lines: 0,
                        done: false,
                        duration_ms: None,
                        exit_code: None,
                        status: None,
                    },
                ],
                streaming: true,
                settled: false,
                started_at: start_seconds_ago(19),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    state.expanded_tools.push("entry-trace-live-tools-tools".into());
    state.expanded_tools.push("live-tool-call-soak-row".into());
    state.expanded_tools.push("live-tool-call-retry-row".into());
}

/// FIXTURE DATA, not the daemon: the per-engine null honesty of Claude Code / Grok Build —
/// a settled turn with a route but no `duration_ms` shows only the route line, a thinking
/// block with no measured duration keeps the live word-count wording, and a tool with
/// `status: "ok"` but null duration and exit code draws no duration and no footer.
pub fn trace_null_engine_fixture_scene(state: &mut State) {
    let thought = "Comparing the two retry implementations before naming the difference.";
    push_trace_thread(
        state,
        "trace-null-thread",
        vec![
            EntryView {
                id: "trace-null-person".into(),
                role: "person".into(),
                parts: vec![PartView::Text("Explain the retry path briefly.".into())],
                ..Default::default()
            },
            EntryView {
                id: "trace-null-answer".into(),
                role: "captain".into(),
                parts: vec![PartView::Text(
                    "The retry waits 250ms, doubles, and stops at the ceiling.".into(),
                )],
                route: Some(route_fixture()),
                duration_ms: None,
                ..Default::default()
            },
        ],
        LiveView {
            streaming: true,
            state: TurnState::Working,
            works: vec![WorkLive {
                work: None,
                entry: "trace-null-live".into(),
                thinking: thought.into(),
                thinking_blocks: vec![ThinkingBlockView {
                    id: "msg-claude".into(),
                    text: thought.into(),
                    started_at: None,
                    duration_ms: None,
                }],
                text: String::new(),
                tools: vec![LiveToolView {
                    call: "call-claude".into(),
                    name: "read".into(),
                    summary: "crates/queue/src/retry.rs".into(),
                    tail: vec!["fn retry_delay(attempt: u32)".into()],
                    lines: 1,
                    done: true,
                    duration_ms: None,
                    exit_code: None,
                    status: Some("ok".into()),
                }],
                streaming: true,
                settled: false,
                started_at: start_seconds_ago(7),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    state.expanded_tools.push("entry-trace-null-live-tools".into());
    state.expanded_tools.push("live-tool-call-claude-row".into());
}

/// FIXTURE DATA, not the daemon: a settled dispatch whose wire record carries a route
/// decision and a measured 2m 3s duration.
pub fn trace_dispatch_fixture_scene(state: &mut State) {
    route_dispatch_fixture_scene(state);
    if let Some(dispatch) = state
        .snapshot
        .captains
        .last_mut()
        .and_then(|captain| captain.threads.last_mut())
        .and_then(|thread| thread.live.dispatches.get_mut("dispatch-1"))
    {
        dispatch.duration_ms = Some(123_000);
    }
}

/// FIXTURE DATA: a settled dispatch whose wire record carries a route decision.
pub fn route_dispatch_fixture_scene(state: &mut State) {
    dispatch_changes_dispatch(state).route = Some(route_fixture());
}

/// FIXTURE DATA: a settled dispatch whose route degraded to the engine default.
pub fn route_degraded_fixture_scene(state: &mut State) {
    dispatch_changes_dispatch(state).route = Some(degraded_route_fixture());
}

/// FIXTURE DATA: Settings with the read-only Route section showing the `/config/route` body.
pub fn settings_route_fixture_scene(state: &mut State) {
    let engine = engine_settings_fixture("omp", "ok", None, true, true, "missing_binary", Some("claude was not found on PATH"));
    engine_settings_scene(state, engine);
    state.route = crate::route::Model {
        loading: false,
        reading: crate::route::RouteReading::from_json(&route_view_fixture()).ok(),
        error: None,
    };
}

/// Settings with no engine read yet; the render script scrolls to the Shortcuts section at
/// the foot of the page.
pub fn settings_shortcuts_fixture_scene(state: &mut State) {
    state.page = Page::Settings;
    state.thread = "worst-thread".to_string();
}
