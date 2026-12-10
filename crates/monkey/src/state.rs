//! The window's state: what the daemon last said, what the person is typing, and
//! the worker thread that keeps both apart.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rune::{TextEdit, Waker};

/// A project as the window shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectView {
    pub id: String,
    pub name: String,
    pub roots: Vec<String>,
}

/// One part of an entry, as the daemon said it. The window draws text; a table,
/// a graph and a report are named until the slice that draws them.
#[derive(Debug, Clone, PartialEq)]
pub enum PartView {
    Text(String),
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    Graph { title: String, series: usize },
    Report { title: String, body: String },
}

impl PartView {
    /// How a part reads when the window does not draw it.
    pub fn label(&self) -> Option<String> {
        match self {
            PartView::Text(_) => None,
            PartView::Table { columns, rows } => {
                Some(format!("[table: {} columns, {} rows]", columns.len(), rows.len()))
            }
            PartView::Graph { title, series } => {
                Some(format!("[graph: {title}, {series} series]"))
            }
            PartView::Report { title, .. } => Some(format!("[report: {title}]")),
        }
    }

    /// The prose this part shows as text, if any.
    pub fn text(&self) -> Option<&str> {
        match self {
            PartView::Text(text) => Some(text),
            PartView::Report { body, .. } => Some(body),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntryView {
    pub id: String,
    pub role: String,
    pub parts: Vec<PartView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanView {
    pub id: String,
    pub title: String,
    pub gate: String,
    pub markdown: String,
}

/// One reading of the project: who it is, what was said, and the plan on file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub project: Option<ProjectView>,
    pub entries: Vec<EntryView>,
    pub plan: Option<PlanView>,
}

/// The page the window is on. The rail is the only way between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    Issues,
    #[default]
    Thread,
}

/// Everything the window needs from the daemon.
pub trait Backend: Send + Sync {
    fn snapshot(&self) -> Result<Snapshot, String>;
    fn send(&self, text: &str) -> Result<(), String>;
}

enum Command {
    Send(String),
    Refresh,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Snapshot(Snapshot),
    Failed(String),
}

/// The daemon link: a worker thread, so a turn never blocks a frame.
pub struct Link {
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<Option<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    commands: Sender<Command>,
}

impl Link {
    pub fn new(backend: Arc<dyn Backend>) -> Link {
        let (commands, receiver) = channel();
        let inbox = Arc::new(Mutex::new(None));
        let wake = Arc::new(Mutex::new(None));
        let link = Link {
            backend,
            inbox,
            wake,
            commands,
        };
        link.start_worker(receiver);
        link
    }

    /// Wakes the UI when a reading lands.
    pub fn set_waker(&self, waker: Waker) {
        *self.wake.lock().expect("wake lock") = Some(waker);
    }

    pub fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    pub fn send(&self, text: String) {
        let _ = self.commands.send(Command::Send(text));
    }

    /// Takes the newest reading, if one landed since the last frame.
    pub fn take(&self) -> Option<Message> {
        self.inbox.lock().expect("inbox lock").take()
    }

    /// Runs the daemon calls off the UI thread. Dropping the link ends it.
    fn start_worker(&self, receiver: Receiver<Command>) {
        let backend = Arc::clone(&self.backend);
        let inbox = Arc::clone(&self.inbox);
        let wake = Arc::clone(&self.wake);
        let _worker = thread::spawn(move || {
            let mut last: Option<Snapshot> = None;
            loop {
                let command = receiver.recv_timeout(Duration::from_secs(1));
                let message = match command {
                    Ok(Command::Send(text)) => match backend.send(&text) {
                        Ok(()) => match backend.snapshot() {
                            Ok(snapshot) => Some(Message::Snapshot(snapshot)),
                            Err(error) => Some(Message::Failed(error)),
                        },
                        Err(error) => Some(Message::Failed(error)),
                    },
                    Ok(Command::Refresh) | Err(RecvTimeoutError::Timeout) => {
                        match backend.snapshot() {
                            Ok(snapshot) => Some(Message::Snapshot(snapshot)),
                            Err(error) => Some(Message::Failed(error)),
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let Some(message) = message else { continue };
                let unchanged = matches!((&message, &last), (Message::Snapshot(now), Some(previous)) if now == previous);
                last = match &message {
                    Message::Snapshot(snapshot) => Some(snapshot.clone()),
                    Message::Failed(_) => None,
                };
                if unchanged {
                    continue;
                }
                *inbox.lock().expect("inbox lock") = Some(message);
                if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                    wake();
                }
            }
        });
    }
}

/// The window state.
pub struct State {
    pub link: Link,
    pub snapshot: Snapshot,
    pub draft: TextEdit,
    pub error: Option<String>,
    pub page: Page,
}

impl State {
    pub fn new(link: Link) -> State {
        State {
            link,
            snapshot: Snapshot::default(),
            draft: TextEdit::default(),
            error: None,
            page: Page::default(),
        }
    }

    /// Moves to a page. The window keeps no history: the rail is always one click away.
    pub fn goto(&mut self, page: Page) {
        self.page = page;
    }

    /// Applies whatever the daemon last said. True when anything changed.
    pub fn apply(&mut self) -> bool {
        match self.link.take() {
            Some(Message::Snapshot(snapshot)) => {
                let changed = snapshot != self.snapshot;
                self.snapshot = snapshot;
                let had_error = self.error.take().is_some();
                changed || had_error
            }
            Some(Message::Failed(error)) => {
                let changed = self.error.as_deref() != Some(error.as_str());
                self.error = Some(error);
                changed
            }
            None => false,
        }
    }

    /// Sends what is in the box, if anything is.
    pub fn submit(&mut self) {
        let text = self.draft.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.draft = TextEdit::default();
        self.link.send(text);
    }
}
