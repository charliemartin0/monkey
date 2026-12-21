//! A bot's thread: everything said in one conversation, oldest first.
//!
//! An entry is a sequence of parts. Text is one kind; a table, a graph and a
//! report are others. The data belongs to the entry; drawing it belongs to the
//! window.

use crate::{DispatchResult, DomainError, Id, RootAnswer, RouteRecord, SessionId, Timestamp};

/// Who wrote an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The person.
    Person,
    /// The project captain, including every model reply.
    Captain,
    /// A routine waking the captain. No model call is behind it.
    Routine,
    /// monkeyd itself, for events the person should see.
    System,
}

/// One point in a graph series.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }
}

/// One series in a graph: a label and its points.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    label: String,
    points: Vec<Point>,
}

impl Series {
    pub fn new(label: impl Into<String>, points: Vec<Point>) -> Result<Series, DomainError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(DomainError::invalid("a graph series needs a label"));
        }
        if points.is_empty() {
            return Err(DomainError::invalid(format!(
                "graph series {label:?} needs at least one point"
            )));
        }
        if points.iter().any(|point| !point.x.is_finite() || !point.y.is_finite()) {
            return Err(DomainError::invalid(format!(
                "graph series {label:?} has a point that is not a number"
            )));
        }
        Ok(Series { label, points })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }
}

/// How a finished tool call ended, as the engine reported it. Separate from an
/// exit code: a call without a process still reports whether it succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Ok,
    Failed,
}

impl ToolStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolStatus::Ok => "ok",
            ToolStatus::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<ToolStatus> {
        match value.trim() {
            "ok" => Some(ToolStatus::Ok),
            "failed" => Some(ToolStatus::Failed),
            _ => None,
        }
    }
}

/// One part of a transcript entry.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Prose.
    Text { text: String },
    /// Columns and rows of values.
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    /// Numbers to draw as a graph, and the series they belong to.
    Graph { title: String, series: Vec<Series> },
    /// A written report: a title and its body.
    Report { title: String, body: String },
    /// One tool call the captain made: which call it was, what ran, and every
    /// line it printed. A tool part is written when the call ends, so it is
    /// always finished. Duration, exit code and completion status are optional:
    /// engines that do not report them, and rows written before they were
    /// recorded, leave them unset.
    Tool {
        call: String,
        name: String,
        command: String,
        output: Vec<String>,
        duration_ms: Option<u64>,
        exit_code: Option<i32>,
        status: Option<ToolStatus>,
    },
    /// A file the person attached to their message: its display name, size in
    /// bytes, and where the daemon copied it inside durable state.
    File {
        name: String,
        size: u64,
        path: String,
    },
}

impl Part {
    pub fn text(text: impl Into<String>) -> Part {
        Part::Text { text: text.into() }
    }

    /// A table whose rows all have a value for every column.
    pub fn table(
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    ) -> Result<Part, DomainError> {
        if columns.is_empty() {
            return Err(DomainError::invalid("a table needs at least one column"));
        }
        if rows.iter().any(|row| row.len() != columns.len()) {
            return Err(DomainError::invalid(format!(
                "every table row needs {} values",
                columns.len()
            )));
        }
        Ok(Part::Table { columns, rows })
    }

    /// A graph needs a title and at least one series with points.
    pub fn graph(title: impl Into<String>, series: Vec<Series>) -> Result<Part, DomainError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(DomainError::invalid("a graph needs a title"));
        }
        if series.is_empty() {
            return Err(DomainError::invalid("a graph needs at least one series"));
        }
        Ok(Part::Graph { title, series })
    }

    pub fn report(title: impl Into<String>, body: impl Into<String>) -> Result<Part, DomainError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(DomainError::invalid("a report needs a title"));
        }
        Ok(Part::Report {
            title,
            body: body.into(),
        })
    }

    /// An attached file needs a display name and the durable path it was copied
    /// to. The size is the bytes actually stored.
    pub fn file(
        name: impl Into<String>,
        size: u64,
        path: impl Into<String>,
    ) -> Result<Part, DomainError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DomainError::invalid("an attached file needs a name"));
        }
        let path = path.into();
        if path.trim().is_empty() {
            return Err(DomainError::invalid("an attached file needs a stored path"));
        }
        Ok(Part::File { name, size, path })
    }

    /// How the part reads to anything that only takes text: the model, a log, a
    /// window that does not draw graphs yet.
    pub fn summary(&self) -> String {
        match self {
            Part::Text { text } => text.clone(),
            Part::Table { columns, rows } => {
                format!("[table: {} columns, {} rows]", columns.len(), rows.len())
            }
            Part::Graph { title, series } => {
                format!("[graph: {title}, {} series]", series.len())
            }
            Part::Report { title, .. } => format!("[report: {title}]"),
            Part::Tool { name, output, .. } => {
                format!("[tool: {name}, {} lines]", output.len())
            }
            Part::File { name, size, path } => {
                format!("[the person attached a file: {name} ({size} bytes), stored at {path}]")
            }
        }
    }

    fn is_blank(&self) -> bool {
        match self {
            Part::Text { text } => text.trim().is_empty(),
            Part::Table { rows, .. } => rows.is_empty(),
            Part::Tool { .. } | Part::File { .. } => false,
            _ => false,
        }
    }
}

/// One line of a transcript: identity, time, who wrote it, and its parts.
///
/// It may also name the work it belongs to and, for a journal row, the state
/// that work reached and the typed result it yielded. That is not part of the
/// entry's identity: a thread holds more than one live turn, and the work id is
/// how a reader tells which one an entry came from. An entry written outside any
/// such work, or before entries named it, carries none of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    id: Id,
    at: Timestamp,
    role: Role,
    parts: Vec<Part>,
    work: Option<Id>,
    work_state: Option<String>,
    dispatch_result: Option<DispatchResult>,
    route: Option<RouteRecord>,
    reply_to: Option<Id>,
    duration_ms: Option<u64>,
    root_answer: Option<RootAnswer>,
}

impl Entry {
    /// An entry of one text part.
    pub fn new(
        id: Id,
        at: Timestamp,
        role: Role,
        text: impl Into<String>,
    ) -> Result<Entry, DomainError> {
        Entry::from_parts(id, at, role, vec![Part::text(text)])
    }

    /// An entry of several parts.
    pub fn from_parts(
        id: Id,
        at: Timestamp,
        role: Role,
        parts: Vec<Part>,
    ) -> Result<Entry, DomainError> {
        if parts.is_empty() {
            return Err(DomainError::invalid("an entry needs at least one part"));
        }
        if parts.iter().all(Part::is_blank) {
            return Err(DomainError::invalid("an entry cannot be empty"));
        }
        Ok(Entry {
            id,
            at,
            role,
            parts,
            work: None,
            work_state: None,
            dispatch_result: None,
            route: None,
            reply_to: None,
            duration_ms: None,
            root_answer: None,
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn at(&self) -> Timestamp {
        self.at
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// The work this entry belongs to, when it belongs to one. It is minted by
    /// the caller that starts the work, never by the entry.
    pub fn work(&self) -> Option<&Id> {
        self.work.as_ref()
    }

    /// Names the work the entry belongs to. `None` leaves it outside any work,
    /// which is the same as an entry read from a file that stored none.
    pub fn with_work(mut self, work: Option<Id>) -> Entry {
        self.work = work;
        self
    }

    /// The state the work reached when this entry is its journal row, as the
    /// caller wrote it: a machine-readable token such as `running`. The entry
    /// never reads a rule into it.
    pub fn work_state(&self) -> Option<&str> {
        self.work_state.as_deref()
    }

    /// Records the work's state on the entry. Surrounding whitespace is dropped,
    /// and an empty state is the same as none.
    pub fn with_work_state(mut self, state: Option<String>) -> Entry {
        self.work_state = state
            .map(|state| state.trim().to_string())
            .filter(|state| !state.is_empty());
        self
    }

    /// The full typed result the work yielded, when this entry is the row that
    /// ends it. The summary is in the parts; this is the record itself.
    pub fn dispatch_result(&self) -> Option<&DispatchResult> {
        self.dispatch_result.as_ref()
    }

    /// Carries the work's typed yield on the entry. `None` leaves it a line
    /// with only its own parts.
    pub fn with_dispatch_result(mut self, result: Option<DispatchResult>) -> Entry {
        self.dispatch_result = result;
        self
    }

    /// How routing chose the model for this turn, when routing produced a
    /// decision. `None` on entries written before routing recorded anything.
    pub fn route(&self) -> Option<&RouteRecord> {
        self.route.as_ref()
    }

    /// Carries the turn's route decision on the entry. `None` leaves it an
    /// ordinary entry with no route metadata.
    pub fn with_route(mut self, route: Option<RouteRecord>) -> Entry {
        self.route = route;
        self
    }

    /// The earlier entry in the same thread this one replies to, when it
    /// replies to one. `None` on entries written before replies existed.
    pub fn reply_to(&self) -> Option<&Id> {
        self.reply_to.as_ref()
    }

    /// Names the earlier entry this one replies to. `None` leaves it an
    /// ordinary entry that replies to nothing.
    pub fn with_reply_to(mut self, reply_to: Option<Id>) -> Entry {
        self.reply_to = reply_to;
        self
    }

    /// How long the turn or work took, when this entry completes it. `None` on
    /// ordinary entries, non-terminal journal rows and rows written before
    /// durations were recorded.
    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Carries the elapsed milliseconds on the entry that completes a turn or
    /// work. `None` leaves it an ordinary entry.
    pub fn with_duration_ms(mut self, duration_ms: Option<u64>) -> Entry {
        self.duration_ms = duration_ms;
        self
    }

    /// The optional typed root answer carried by a settled root person turn's
    /// final assistant entry. `None` on ordinary entries and old rows.
    pub fn root_answer(&self) -> Option<&RootAnswer> {
        self.root_answer.as_ref()
    }

    /// Carries the validated root answer on the entry. `None` leaves an
    /// ordinary entry.
    pub fn with_root_answer(mut self, root_answer: Option<RootAnswer>) -> Entry {
        self.root_answer = root_answer;
        self
    }

    /// Every text part, joined. Non-text parts are not invented into text.
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|part| match part {
                Part::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The bot's thread. Created with a bot, never on its own.
///
/// It is bound to one engine session for its whole life: the session id is minted
/// with the thread and has no setter, because the engine's history is addressed by
/// it and a second id would be a second conversation. It belongs to exactly one
/// bot, and names the project folder it runs in when it has one; both are minted
/// with it and never moved.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    id: Id,
    bot: Id,
    project: Option<Id>,
    session: SessionId,
    entries: Vec<Entry>,
    /// How many trailing entries the person has seen: a journal cursor. `None`
    /// is a thread read from storage before seen state was recorded; its
    /// existing entries count as seen.
    seen: Option<usize>,
}

impl Thread {
    pub fn start(id: Id, bot: Id, project: Option<Id>, session: SessionId) -> Thread {
        Thread {
            id,
            bot,
            project,
            session,
            entries: Vec::new(),
            seen: Some(0),
        }
    }

    /// Rebuilds a thread read from storage. A thread has no meaning without the
    /// bot it belongs to, so the caller passes both back in.
    pub fn restore(
        id: Id,
        bot: Id,
        project: Option<Id>,
        session: SessionId,
        entries: Vec<Entry>,
    ) -> Thread {
        Thread {
            id,
            bot,
            project,
            session,
            entries,
            seen: None,
        }
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The bot this thread belongs to. No thread exists without one.
    pub fn bot(&self) -> &Id {
        &self.bot
    }

    /// The project folder the thread runs in, when it runs in one.
    pub fn project(&self) -> Option<&Id> {
        self.project.as_ref()
    }

    /// The engine session this thread speaks through, minted at creation.
    pub fn session_id(&self) -> &SessionId {
        &self.session
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// One entry by id, when the thread holds it.
    pub fn entry(&self, id: &Id) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id() == id)
    }

    /// Adds one entry to the thread it belongs to.
    pub fn record(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    /// The journal cursor: how many entries the person has seen, when known.
    pub fn seen(&self) -> Option<usize> {
        self.seen
    }

    /// Rebuilds the cursor read from storage. A cursor past the journal is
    /// clamped to what the thread holds.
    pub fn with_seen(mut self, seen: Option<usize>) -> Thread {
        self.seen = seen.map(|seen| seen.min(self.entries.len()));
        self
    }

    /// How many entries have landed since the person last saw this thread.
    pub fn unread_count(&self) -> usize {
        match self.seen {
            Some(seen) => self.entries.len().saturating_sub(seen),
            None => 0,
        }
    }

    pub fn is_unread(&self) -> bool {
        self.unread_count() > 0
    }

    /// Moves the journal cursor through the named entry, or through the whole
    /// journal when none is named. The cursor never moves backwards.
    pub fn mark_seen(&mut self, entry: Option<&Id>) -> Result<(), DomainError> {
        let through = match entry {
            Some(entry) => self
                .entries
                .iter()
                .position(|known| known.id() == entry)
                .map(|index| index + 1)
                .ok_or_else(|| {
                    DomainError::invalid(format!("entry {entry} is not in this thread"))
                })?,
            None => self.entries.len(),
        };
        self.advance_seen(through);
        Ok(())
    }

    /// Advances the cursor to at least `seen` entries, clamped to the journal
    /// and never moving backwards.
    pub fn advance_seen(&mut self, seen: usize) {
        let seen = seen.min(self.entries.len());
        self.seen = Some(self.seen.unwrap_or(0).max(seen));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread_with_entries() -> (Thread, Id, Id) {
        let bot = Id::parse("bot1").unwrap();
        let mut thread = Thread::start(
            Id::parse("t1").unwrap(),
            bot,
            None,
            SessionId::parse("23557197-b940-4ce3-9c74-aa101cb9e431").unwrap(),
        );
        let first = Entry::new(
            Id::parse("e1").unwrap(),
            Timestamp::from_millis(1),
            Role::Person,
            "hello",
        )
        .unwrap();
        let second = Entry::new(
            Id::parse("e2").unwrap(),
            Timestamp::from_millis(2),
            Role::Captain,
            "hi",
        )
        .unwrap();
        let first_id = first.id().clone();
        let second_id = second.id().clone();
        thread.record(first);
        thread.record(second);
        (thread, first_id, second_id)
    }

    #[test]
    fn a_new_thread_reads_every_entry_as_unread() {
        let (thread, _, second) = thread_with_entries();
        assert_eq!(thread.seen(), Some(0));
        assert_eq!(thread.unread_count(), 2);
        assert!(thread.is_unread());
        let mut thread = thread;
        thread.mark_seen(Some(&second)).unwrap();
        assert_eq!(thread.seen(), Some(2));
        assert_eq!(thread.unread_count(), 0);
        assert!(!thread.is_unread());
    }

    #[test]
    fn the_cursor_stops_at_a_named_entry_and_never_moves_back() {
        let (mut thread, first, _) = thread_with_entries();
        thread.mark_seen(Some(&first)).unwrap();
        assert_eq!(thread.seen(), Some(1));
        assert_eq!(thread.unread_count(), 1);
        thread.mark_seen(None).unwrap();
        assert_eq!(thread.seen(), Some(2));
        thread.mark_seen(Some(&first)).unwrap();
        assert_eq!(thread.seen(), Some(2), "an old mark does not unread entries");
        let stray = Id::parse("nope").unwrap();
        assert!(thread.mark_seen(Some(&stray)).is_err());
    }

    #[test]
    fn a_restored_thread_without_a_cursor_reads_none_unread() {
        let (thread, _, _) = thread_with_entries();
        let restored = Thread::restore(
            thread.id().clone(),
            thread.bot().clone(),
            None,
            thread.session_id().clone(),
            thread.entries().to_vec(),
        );
        assert_eq!(restored.seen(), None);
        assert_eq!(restored.unread_count(), 0);
        assert!(!restored.is_unread());
        assert_eq!(restored.clone().with_seen(Some(99)).seen(), Some(2));
        assert_eq!(restored.with_seen(Some(1)).unread_count(), 1);
    }
}
