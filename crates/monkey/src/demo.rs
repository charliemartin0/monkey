//! The named states the window can be rendered in: a project with a captain who has already
//! answered with a table, a graph and a report.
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
            id: "01m9scene0000".to_string(),
            name: "monkey".to_string(),
            roots: vec!["/home/otter/Projects/monkey".to_string()],
        }),
        captains: vec![
            CaptainView {
                id: "c1".to_string(),
                name: "monkey".to_string(),
                threads: vec![ThreadView {
                    id: "t1".to_string(),
                    title: "Draw the table, the graph and the report. No labels.".to_string(),
                    entries: vec![
            EntryView {
                id: "e1".to_string(),
                role: "person".to_string(),
                parts: vec![PartView::Text(
                    "Draw the table, the graph and the report. No labels."
                        .to_string(),
                )],
            },
            EntryView {
                id: "e2".to_string(),
                role: "captain".to_string(),
                parts: vec![
                    PartView::Text(
                        "Three layers are green. The window draws every part it is given now."
                            .to_string(),
                    ),
                    PartView::Table {
                        columns: vec![
                            "Layer".to_string(),
                            "Crates".to_string(),
                            "State".to_string(),
                        ],
                        rows: vec![
                            vec!["domain".to_string(), "1".to_string(), "green".to_string()],
                            vec!["app".to_string(), "1".to_string(), "green".to_string()],
                            vec!["fs".to_string(), "1".to_string(), "green".to_string()],
                        ],
                    },
                    PartView::Graph {
                        title: "Tests per layer".to_string(),
                        series: vec![SeriesView {
                            label: "tests".to_string(),
                            points: vec![
                                (1.0, 21.0),
                                (2.0, 14.0),
                                (3.0, 9.0),
                                (4.0, 7.0),
                                (5.0, 12.0),
                            ],
                        }],
                    },
                    PartView::Graph {
                        title: "Turns per day".to_string(),
                        series: vec![
                            SeriesView {
                                label: "reads".to_string(),
                                points: vec![(1.0, 4.0), (2.0, 7.0), (3.0, 3.0), (4.0, 9.0), (5.0, 6.0)],
                            },
                            SeriesView {
                                label: "writes".to_string(),
                                points: vec![(1.0, 5.0), (2.0, 6.0), (3.0, 8.0), (4.0, 4.0), (5.0, 7.0)],
                            },
                        ],
                    },
                    PartView::Report {
                        title: "What landed".to_string(),
                        body: "\
## Parts

A part is data the daemon stores; drawing it is the window's job.

- A table is a grid, with a header that reads apart from its rows
- A graph is bars for one series and lines for several
- A report is its title and its prose, headings and lists included

```mermaid
graph TD
  A[monkeyd] --> B[parts]
  B --> C[table]
  B --> D[graph]
  B --> E[report]
```
"
                        .to_string(),
                    },
                ],
            },
            EntryView {
                id: "e3".to_string(),
                role: "routine".to_string(),
                parts: vec![PartView::Text("read the notes".to_string())],
            },
                    ],
                }],
            },
            CaptainView {
                id: "c2".to_string(),
                name: "reviewer".to_string(),
                threads: vec![
                    ThreadView {
                        id: "t2".to_string(),
                        title: "Read the drawing pass".to_string(),
                        entries: vec![EntryView {
                            id: "r1".to_string(),
                            role: "person".to_string(),
                            parts: vec![PartView::Text(
                                "Read the drawing pass and say what is wrong with it."
                                    .to_string(),
                            )],
                        }],
                    },
                    ThreadView {
                        id: "t3".to_string(),
                        title: "Open the diff gate".to_string(),
                        entries: vec![],
                    },
                ],
            },
        ],
        issues: issues(),
        plan: Some(PlanView {
            id: "pl1".to_string(),
            title: "Draw the parts".to_string(),
            gate: "open".to_string(),
            markdown: "\
# Draw the parts

The transcript stops naming a part and starts drawing it.

## Shape

- A table is a grid, never a string
- A graph is drawn from its series
- A report keeps its headings and lists

## Not yet

Annotations on the plan, and the diff gate.
"
            .to_string(),
        }),
    }
}

/// The issues the scenes show, oldest first.
pub fn issues() -> Vec<IssueView> {
    vec![
        IssueView {
            id: "01m9scn0001".to_string(),
            captain: "c1".to_string(),
            title: "Draw a table, a graph and a report in the window".to_string(),
            status: Status::InProgress,
            body: "A part is data the daemon stores. A label is not drawing it.

- A table is a grid with a header that reads apart from its rows
- A graph is bars for one series and lines for several
- A report keeps its headings and its lists
"
            .to_string(),
        },
        IssueView {
            id: "01m9scn0002".to_string(),
            captain: "c1".to_string(),
            title: "A rail of captains, with their work under them".to_string(),
            status: Status::Done,
            body: "The window is the product surface: a narrow rail, a dense page, one accent."
                .to_string(),
        },
        IssueView {
            id: "01m9scn0003".to_string(),
            captain: "c2".to_string(),
            title: "Open the diff gate on a crew thread's change".to_string(),
            status: Status::Todo,
            body: String::new(),
        },
    ]
}

/// One issue, opened from its captain.
pub fn issue_scene(state: &mut State) {
    state.page = Page::Issue("01m9scn0001".to_string());
    state.expanded = vec!["c1".to_string()];
}

/// The command palette, open over a conversation.
pub fn palette_scene(state: &mut State) {
    state.open_palette();
}

/// The thread page: the transcript, the parts and the plan.
pub fn thread_scene(state: &mut State) {
    state.thread = "t1".to_string();
    state.page = Page::Thread;
    state.expanded = vec!["c1".to_string()];
}

/// The rail closed: captains only, none of their work showing.
pub fn captains_closed_scene(state: &mut State) {
    state.thread = "t2".to_string();
    state.page = Page::Thread;
    state.expanded.clear();
}

/// The rail open: one captain's issues under it, and nothing thread-shaped anywhere.
pub fn captains_open_scene(state: &mut State) {
    state.thread = "t1".to_string();
    state.page = Page::Thread;
    state.expanded = vec!["c1".to_string()];
}

/// A daemon that is not a daemon: the scenes' data, and a send that only echoes.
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
