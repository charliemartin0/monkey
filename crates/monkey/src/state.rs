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

/// Where an issue stands, as the window draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Todo,
    InProgress,
    Done,
}

impl Status {
    /// The three states, in the order a person moves through them.
    pub const ALL: [Status; 3] = [Status::Todo, Status::InProgress, Status::Done];

    pub fn label(self) -> &'static str {
        match self {
            Status::Todo => "Todo",
            Status::InProgress => "In progress",
            Status::Done => "Done",
        }
    }

    /// The wire's word for it, which is the domain's word too.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Status {
        match value {
            "in_progress" => Status::InProgress,
            "done" => Status::Done,
            _ => Status::Todo,
        }
    }
}

/// One issue, as the daemon said it.
#[derive(Debug, Clone, PartialEq)]
pub struct IssueView {
    pub id: String,
    pub captain: String,
    pub title: String,
    pub status: Status,
    pub body: String,
}

impl IssueView {
    /// The id a row shows: four characters, in capitals. An id is a time-ordered prefix followed
    /// by what tells one issue from another, so the tail is the part worth showing.
    pub fn short_id(&self) -> String {
        let id = self.id.to_uppercase();
        let count = id.chars().count();
        id.chars().skip(count.saturating_sub(4)).collect()
    }

    /// The body as prose, when there is one.
    pub fn body(&self) -> Option<&str> {
        let body = self.body.trim();
        (!body.is_empty()).then_some(body)
    }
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

/// One thread a captain owns: its id, the line it is known by, and what was said on it.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadView {
    pub id: String,
    pub title: String,
    pub entries: Vec<EntryView>,
}

impl ThreadView {
    /// The line a thread is known by: the first thing said on it, one line long.
    pub fn title_of(entries: &[EntryView]) -> String {
        let first = entries
            .iter()
            .find_map(|entry| match entry.parts.first() {
                Some(PartView::Text(text)) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let line = first.lines().next().unwrap_or_default().trim();
        if line.is_empty() {
            return "New thread".to_string();
        }
        let mut title: String = line.chars().take(48).collect();
        if line.chars().count() > 48 {
            title.push('…');
        }
        title
    }
}

/// A persistent agent, as the window draws it: its name and its threads.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptainView {
    pub id: String,
    pub name: String,
    pub threads: Vec<ThreadView>,
}

/// One reading of the project: who it is, its captains and their threads, the plan on file,
/// and its issues.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub project: Option<ProjectView>,
    pub captains: Vec<CaptainView>,
    pub plan: Option<PlanView>,
    pub issues: Vec<IssueView>,
}

/// The page the window is on: what needs the person first, or a captain's conversation, or
/// one of the issues that captain filed. There is no page that lists issues, and none that
/// writes one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Home,
    Thread,
    Issue(String),
    /// The mark's own page: the lockup the empty state draws, and the plate every size and
    /// both surfaces are proven on. Nothing a person reaches by clicking.
    Mark,
}

/// One thing the palette can do: open the conversation with a captain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteCommand {
    pub captain: String,
    pub label: String,
}

/// The palette's commands, in the order the captains arrived.
pub fn commands(captains: &[CaptainView]) -> Vec<PaletteCommand> {
    captains
        .iter()
        .map(|captain| PaletteCommand {
            captain: captain.id.clone(),
            label: format!("Talk to {}", captain.name),
        })
        .collect()
}

/// The commands whose label holds what was typed, in palette order.
pub fn matching(query: &str, captains: &[CaptainView]) -> Vec<PaletteCommand> {
    let query = query.trim().to_lowercase();
    commands(captains)
        .into_iter()
        .filter(|command| query.is_empty() || command.label.to_lowercase().contains(&query))
        .collect()
}

/// The palette: what was typed and which row is under the key.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub query: TextEdit,
    pub selected: usize,
}

impl Palette {
    fn open() -> Palette {
        Palette {
            query: TextEdit::default(),
            selected: 0,
        }
    }

    /// The rows to draw, and which of them is selected after the query changed.
    pub fn items(&self, captains: &[CaptainView]) -> Vec<PaletteCommand> {
        matching(&self.query.text, captains)
    }
}

/// Everything the window needs from the daemon.
pub trait Backend: Send + Sync {
    fn snapshot(&self) -> Result<Snapshot, String>;
    fn send(&self, text: &str) -> Result<(), String>;
    fn set_issue_status(&self, issue: &str, status: &str) -> Result<(), String>;
}

enum Command {
    Send(String),
    Refresh,
    SetStatus(String, String),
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

    pub fn set_status(&self, issue: String, status: String) {
        let _ = self.commands.send(Command::SetStatus(issue, status));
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
                    Ok(Command::SetStatus(issue, status)) => {
                        branch(&*backend, || backend.set_issue_status(&issue, &status))
                    }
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

/// The passage under a `## heading`, up to the next heading or fence.
fn summary_after(body: &str, heading: &str) -> Option<String> {
    let mut seen = false;
    let mut held = String::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("## ") {
            if seen {
                break;
            }
            seen = rest == heading;
            continue;
        }
        if !seen {
            continue;
        }
        if trimmed.starts_with("```") {
            break;
        }
        held.push_str(line);
        held.push(' ');
    }
    (!held.trim().is_empty()).then_some(held.trim().to_string())
}

/// How much of the captain's own words home shows: two short sentences, or one whole one
/// when the first already fills the line.
const CATCHUP_MAX: usize = 180;

/// The catch-up home shows: the first one or two sentences of what the captain wrote, cut
/// only where speech actually rests — a full stop that ends a word and is followed by a space
/// or the end of the passage, so `1.8 s` and `1,284,000,000` are never split. Never a
/// fragment: when even the first sentence runs past the block, that whole sentence is the
/// catch-up.
fn catchup_of(whole: &str) -> String {
    let trimmed = whole.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut ends: Vec<usize> = Vec::new();
    for (at, mark) in trimmed.char_indices() {
        let rests = matches!(mark, '.' | '!' | '?');
        if rests {
            let after = at + mark.len_utf8();
            let ends_word = trimmed[..at]
                .chars()
                .next_back()
                .is_some_and(|before| !before.is_ascii_digit());
            let space_follows = trimmed[after..].is_empty()
                || trimmed[after..].starts_with(char::is_whitespace);
            if ends_word && space_follows {
                ends.push(after);
            }
        }
    }
    let Some(first) = ends.first().copied() else {
        return trimmed.to_string();
    };
    let mut held = trimmed[..first].trim_end().to_string();
    if held.chars().count() >= CATCHUP_MAX {
        return held;
    }
    if let Some(second) = ends.get(1).copied() {
        let together = trimmed[..second].trim_end();
        if together.chars().count() <= CATCHUP_MAX {
            held = together.to_string();
        }
    }
    held
}

/// The window state.
pub struct State {
    pub link: Link,
    pub snapshot: Snapshot,
    pub draft: TextEdit,
    pub error: Option<String>,
    pub page: Page,
    /// The palette, when it is open over the page.
    pub palette: Option<Palette>,
    /// Whether an issue's status menu is open.
    pub status_menu: bool,
    /// The thread on screen, and the captains whose threads are showing in the rail.
    pub thread: String,
    pub expanded: Vec<String>,
}

impl State {
    pub fn new(link: Link) -> State {
        State {
            link,
            snapshot: Snapshot::default(),
            draft: TextEdit::default(),
            error: None,
            page: Page::default(),
            palette: None,
            status_menu: false,
            thread: String::new(),
            expanded: Vec::new(),
        }
    }

    /// The thread on screen, once the daemon has named its captains.
    pub fn shown_thread(&self) -> Option<&ThreadView> {
        self.snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|thread| thread.id == self.thread)
            .or_else(|| self.snapshot.captains.first()?.threads.first())
    }

    /// The captain a thread belongs to.
    pub fn captain_of(&self, thread: &str) -> Option<&CaptainView> {
        self.snapshot
            .captains
            .iter()
            .find(|captain| captain.threads.iter().any(|known| known.id == thread))
    }

    /// Goes back to what needs the person.
    pub fn go_home(&mut self) {
        self.goto(Page::Home);
    }

    /// The window's front door.
    pub fn home(&mut self) {
        self.goto(Page::Home);
    }

    /// The captain's catch-up for home: one or two lines the captain already wrote. The
    /// summary of the captain's last real report is preferred to a passing remark, and what
    /// there is gets cut at two sentences.
    pub fn catchup(&self) -> String {
        let Some(thread) = self.shown_thread() else {
            return String::new();
        };
        let mut report_summary = String::new();
        let mut last_text = String::new();
        for entry in &thread.entries {
            if entry.role != "captain" {
                continue;
            }
            for part in &entry.parts {
                match part {
                    PartView::Report { title, body } if title != "Untitled report" => {
                        if let Some(summary) = summary_after(body, "Summary") {
                            report_summary = catchup_of(&summary);
                        }
                    }
                    PartView::Text(line) if !line.trim().is_empty() => {
                        last_text = line.clone();
                    }
                    _ => {}
                }
            }
        }
        if report_summary.is_empty() {
            catchup_of(&last_text)
        } else {
            report_summary
        }
    }

    /// Everything the shown captain is waiting on the person for: the stored plan at its gate,
    /// then every filing that still needs the person's eyes.
    pub fn waiting(&self) -> Vec<(&'static str, String)> {
        let mut rows = Vec::new();
        if let Some(plan) = &self.snapshot.plan
            && !plan.gate.trim().is_empty()
        {
            rows.push(("plan", plan.title.clone()));
        }
        let Some(captain) = self.shown_captain() else {
            return rows;
        };
        for issue in self.issues_of(&captain.id) {
            if issue.status == Status::Todo {
                rows.push(("issue", issue.title.clone()));
            }
        }
        rows
    }

    /// Everything still running under the shown captain: its filings in progress.
    pub fn running(&self) -> Vec<(String, Status)> {
        let Some(captain) = self.shown_captain() else {
            return Vec::new();
        };
        self.issues_of(&captain.id)
            .filter(|issue| issue.status == Status::InProgress)
            .map(|issue| (issue.title.clone(), issue.status))
            .collect()
    }

    /// Answers a waiting row in place: the row's own words quoted into the composer, on the
    /// captain's conversation, ready to send.
    pub fn answer(&mut self, what: &str) {
        let quote: String = what.chars().take(64).collect();
        self.draft = TextEdit::new(format!("On “{quote}” — "));
        if let Some(captain) = self.shown_captain() {
            let id = captain.id.clone();
            self.open_captain(&id);
        }
    }

    /// Opens the conversation with a captain: its oldest thread is the page.
    pub fn open_captain(&mut self, id: &str) {
        if let Some(thread) = self
            .snapshot
            .captains
            .iter()
            .find(|captain| captain.id == id)
            .and_then(|captain| captain.threads.first())
        {
            self.thread = thread.id.clone();
        }
        self.goto(Page::Thread);
    }

    /// The captain whose conversation is on screen.
    pub fn shown_captain(&self) -> Option<&CaptainView> {
        self.shown_thread()
            .and_then(|thread| self.captain_of(&thread.id))
    }

    /// Shows or hides the issues a captain filed. A captain's work is the only thing a row
    /// opens onto.
    pub fn toggle_captain(&mut self, id: &str) {
        if self.expanded.iter().any(|known| known == id) {
            self.expanded.retain(|known| known != id);
        } else {
            self.expanded.push(id.to_string());
        }
    }

    /// The issues one captain filed, oldest first.
    pub fn issues_of<'a>(&'a self, captain: &str) -> impl Iterator<Item = &'a IssueView> {
        self.snapshot
            .issues
            .iter()
            .filter(move |issue| issue.captain == captain)
    }

    /// Moves to a page. The window keeps no history: the rail is always one click away.
    pub fn goto(&mut self, page: Page) {
        self.page = page;
        self.status_menu = false;
    }

    /// Opens one issue.
    pub fn open_issue(&mut self, id: &str) {
        self.goto(Page::Issue(id.to_string()));
    }

    /// The issue the page is on, if it is on one.
    pub fn open(&self) -> Option<&IssueView> {
        let Page::Issue(id) = &self.page else {
            return None;
        };
        self.snapshot.issues.iter().find(|issue| &issue.id == id)
    }

    /// Applies whatever the daemon last said. True when anything changed.
    pub fn apply(&mut self) -> bool {
        match self.link.take() {
            Some(Message::Snapshot(snapshot)) => {
                let changed = snapshot != self.snapshot;
                let known = snapshot
                    .captains
                    .iter()
                    .flat_map(|captain| captain.threads.iter())
                    .any(|thread| thread.id == self.thread);
                if !known {
                    self.thread = snapshot
                        .captains
                        .first()
                        .and_then(|captain| captain.threads.first())
                        .map(|thread| thread.id.clone())
                        .unwrap_or_default();
                }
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

    /// Opens the palette over whatever page is showing.
    pub fn open_palette(&mut self) {
        self.palette = Some(Palette::open());
        self.status_menu = false;
    }

    pub fn close_palette(&mut self) {
        self.palette = None;
    }

    /// Ctrl+K: open the palette, or close it if it is already open.
    pub fn toggle_palette(&mut self) {
        if self.palette.is_some() {
            self.close_palette();
        } else {
            self.open_palette();
        }
    }

    /// What to do next about the error, when the daemon's own words give no instruction.
    pub fn error_hint(&self) -> Option<&'static str> {
        let error = self.error.as_deref()?.to_lowercase();
        let says_what_to_do = [
            "run ", "start ", "write ", "create ", "config", "check ", "add ", "install ",
            "connect", "set ",
        ]
        .iter()
        .any(|word| error.contains(word));
        (!says_what_to_do).then_some("Check that monkeyd is running, then try again.")
    }

    /// Opens or closes the menu under an issue's status.
    pub fn toggle_status_menu(&mut self) {
        self.status_menu = !self.status_menu;
    }

    /// Moves an issue between Todo, In progress and Done, and closes the menu it came from.
    pub fn set_status(&mut self, id: &str, status: Status) {
        if let Some(issue) = self.snapshot.issues.iter_mut().find(|issue| issue.id == id) {
            issue.status = status;
        }
        self.status_menu = false;
        self.link.set_status(id.to_string(), status.as_str().to_string());
    }

    /// Moves the palette's selection by `step`, clamped to the rows there are.
    pub fn move_palette(&mut self, step: isize) {
        let captains = self.snapshot.captains.clone();
        let Some(palette) = &mut self.palette else {
            return;
        };
        let count = palette.items(&captains).len();
        if count == 0 {
            palette.selected = 0;
            return;
        }
        let last = count - 1;
        let next = palette.selected as isize + step;
        palette.selected = next.clamp(0, last as isize) as usize;
    }

    /// The command under the palette's selection, if the palette is open.
    pub fn chosen(&self) -> Option<PaletteCommand> {
        let palette = self.palette.as_ref()?;
        let items = palette.items(&self.snapshot.captains);
        items
            .get(palette.selected.min(items.len().saturating_sub(1)))
            .cloned()
    }

    /// Runs the command under the palette's selection and closes it.
    pub fn run_palette(&mut self) {
        let Some(command) = self.chosen() else {
            return;
        };
        self.palette = None;
        self.open_captain(&command.captain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_offers_a_captain_per_row_and_nothing_else() {
        let captains = vec![
            CaptainView {
                id: "c1".to_string(),
                name: "monkey".to_string(),
                threads: Vec::new(),
            },
            CaptainView {
                id: "c2".to_string(),
                name: "reviewer".to_string(),
                threads: Vec::new(),
            },
        ];
        let labels: Vec<String> = matching("", &captains)
            .into_iter()
            .map(|command| command.label)
            .collect();
        assert_eq!(labels, ["Talk to monkey", "Talk to reviewer"]);
        assert_eq!(matching("review", &captains).len(), 1);
        assert!(matching("nothing like this", &captains).is_empty());
    }

    #[test]
    fn a_status_reads_its_wire_word_and_writes_it_back() {
        for status in Status::ALL {
            assert_eq!(Status::parse(status.as_str()), status);
        }
        assert_eq!(Status::parse("todo"), Status::Todo);
        assert_eq!(Status::parse("in_progress").label(), "In progress");
    }

    #[test]
    fn a_short_id_is_the_tail_of_the_id_in_capitals() {
        let issue = IssueView {
            id: "01m9gbfrtk000".to_string(),
            captain: "c1".to_string(),
            title: "Draw the parts".to_string(),
            status: Status::Todo,
            body: String::new(),
        };
        assert_eq!(issue.short_id(), "K000");
        assert_eq!(issue.body(), None);
    }
}
