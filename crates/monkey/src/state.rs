//! The window's state: what the daemon last said, what the person is typing, where they are,
//! and the worker thread that keeps the daemon off the frame.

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

/// One line on a graph: its name and the points it joins.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesView {
    pub label: String,
    pub points: Vec<(f64, f64)>,
}

/// One part of an entry, as the daemon said it. The data is the daemon's; drawing it is the
/// window's.
#[derive(Debug, Clone, PartialEq)]
pub enum PartView {
    Text(String),
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    Graph { title: String, series: Vec<SeriesView> },
    Report { title: String, body: String },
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

/// The page the window is on. The rail is the only way between the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Issues,
    Thread,
}

impl Page {
    /// Whether this page belongs under Issues in the rail.
    pub fn is_issues(&self) -> bool {
        matches!(self, Page::Issues)
    }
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
                    Ok(Command::Send(text)) => branch(&*backend, || backend.send(&text)),
                    Ok(Command::Refresh) | Err(RecvTimeoutError::Timeout) => read(&*backend),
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

/// A command that changes something: run it, then read the project again.
fn branch(
    backend: &dyn Backend,
    command: impl FnOnce() -> Result<(), String>,
) -> Option<Message> {
    match command() {
        Ok(()) => read(backend),
        Err(error) => Some(Message::Failed(error)),
    }
}

fn read(backend: &dyn Backend) -> Option<Message> {
    Some(match backend.snapshot() {
        Ok(snapshot) => Message::Snapshot(snapshot),
        Err(error) => Message::Failed(error),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_knows_whether_it_belongs_under_issues() {
        assert!(Page::Issues.is_issues());
        assert!(!Page::Thread.is_issues());
    }
}
