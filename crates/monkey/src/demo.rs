//! The named states the window can be rendered in: the MONK-5 worst-case fixture, copied
//! faithfully from `handoffs/MONK-5-fixture` — three captains at their worst names, one
//! thread that carries every part, thirty filings under one captain, and a stored plan.
//!
//! `monkey --scene thread --snap thread.png` draws this without a daemon and without a model,
//! which is how the window is proven headless. Nothing here runs unless `--scene` names it.

use std::sync::Mutex;

use crate::state::{
    Backend, CaptainView, EntryView, IssueView, Page, PartView, PlanView, ProjectView, SeriesView,
    Snapshot, State, Status, ThreadView,
};

/// The project the scenes show.
pub fn snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "brk1".to_string(),
            name: "Aleksandra Wiśniewska-Kowalczyk".to_string(),
            roots: vec!["/home/otter/Projects/queue-processor".to_string()],
        }),
        captains: vec![
            CaptainView {
                id: "quality-lead".to_string(),
                name: "Performance Reviews Quarterly Insights".to_string(),
                threads: vec![ThreadView {
                    id: "worst-thread".to_string(),
                    title: "Analyse the queue processor throughput before the release"
                        .to_string(),
                    entries: worst_thread(),
                }],
            },
            CaptainView {
                id: "jo".to_string(),
                name: "Jo".to_string(),
                threads: vec![ThreadView {
                    id: "empty-thread".to_string(),
                    title: "New thread".to_string(),
                    entries: Vec::new(),
                }],
            },
            CaptainView {
                id: "foreman-ivanov".to_string(),
                name: "Вероника Павловна Смирнова-Ковалёва".to_string(),
                threads: vec![ThreadView {
                    id: "foreign-thread".to_string(),
                    title: "Привет, проверь ретраи очереди до пятницы".to_string(),
                    entries: vec![EntryView {
                        id: "e1".to_string(),
                        role: "person".to_string(),
                        parts: vec![PartView::Text(
                            "Привет, проверь ретраи очереди до пятницы".to_string(),
                        )],
                    }],
                }],
            },
        ],
        issues: issues(),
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
        },
        EntryView {
            id: "e3".to_string(),
            role: "routine".to_string(),
            parts: vec![PartView::Text(
                "queued the nightly sweep for 02:00 with a 90-minute lease and a dead-letter cap of three"
                    .to_string(),
            )],
        },
        EntryView {
            id: "01m9j81scf000".to_string(),
            role: "person".to_string(),
            parts: vec![PartView::Text("What is the p99 of".to_string())],
        },
        EntryView {
            id: "01m9j81va8001".to_string(),
            role: "person".to_string(),
            parts: vec![PartView::Text("What is the p99 of".to_string())],
        },
    ]
}
/// The filings the scenes show: all thirty of the fixture's issues, oldest first, with every
/// worst case in them — the one-letter title, the emoji, the unbreakable email, and 1,284,000,000.
pub fn issues() -> Vec<IssueView> {
    vec![
IssueView {
            id: "01m9brk0000".to_string(),
            captain: "quality-lead".to_string(),
            title: "Investigate memory pressure in the ingestion worker during the quarterly backlog reconciliation window that Vera's team pinned to staging".to_string(),
            status: Status::Todo,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0001".to_string(),
            captain: "quality-lead".to_string(),
            title: "Incorrect 🌟 handling in the nightly sweep summary line".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0002".to_string(),
            captain: "foreman-ivanov".to_string(),
            title: "Retry backoff decays without jitter on the dead-letter path".to_string(),
            status: Status::Done,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0003".to_string(),
            captain: "foreman-ivanov".to_string(),
            title: "S".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0004".to_string(),
            captain: "quality-lead".to_string(),
            title: "p99 latency of the nightly reconciliation sweep regressed by 1,802 ms after the shared staging cluster moved".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0005".to_string(),
            captain: "jo".to_string(),
            title: "Fix é handling in titles".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0006".to_string(),
            captain: "quality-lead".to_string(),
            title: "bartholomew.fitzgerald@northwind-industries-holdings.example.com needs access to the throughput dashboard before Thursday's review with the whole team".to_string(),
            status: Status::Todo,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0007".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 7".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0008".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 8".to_string(),
            status: Status::Done,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0009".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 9".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0010".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 10".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0011".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 11".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0012".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 12".to_string(),
            status: Status::Todo,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0013".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 13".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0014".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 14".to_string(),
            status: Status::Done,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0015".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 15".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0016".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 16".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0017".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 17".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0018".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 18".to_string(),
            status: Status::Todo,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0019".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 19".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0020".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 20".to_string(),
            status: Status::Done,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0021".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 21".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0022".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 22".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0023".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 23".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0024".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 24".to_string(),
            status: Status::Todo,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0025".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 25".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0026".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 26".to_string(),
            status: Status::Done,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0027".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 27".to_string(),
            status: Status::Todo,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
        IssueView {
            id: "01m9brk0028".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 28".to_string(),
            status: Status::InProgress,
            body: "".to_string(),
        },
        IssueView {
            id: "01m9brk0029".to_string(),
            captain: "quality-lead".to_string(),
            title: "Follow up on the retry backoff tuning from the weekly throughput review, batch 29".to_string(),
            status: Status::Done,
            body: "A part is data the daemon stores.\n\n- measured at 1,284,000 requests per minute\n- owner: Aleksandra Wiśniewska-Kowalczyk".to_string(),
        },
    ]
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

/// The command palette, open over the conversation.
pub fn palette_scene(state: &mut State) {
    state.open_palette();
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
        });
        Ok(())
    }

    fn set_issue_status(&self, issue: &str, status: &str) -> Result<(), String> {
        let mut snapshot = self.snapshot.lock().expect("demo snapshot");
        let found = snapshot
            .issues
            .iter_mut()
            .find(|known| known.id == issue)
            .ok_or_else(|| format!("no issue {issue}"))?;
        found.status = Status::parse(status);
        Ok(())
    }
}
