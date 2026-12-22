//! The window's state: what the daemon last said, what the person is typing, where they are,
//! and the worker thread that keeps the daemon off the frame.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::{TextEdit, Waker};

/// The bounded daemon wait for one bot's inbox changes. The daemon caps this at 30 s; the
/// socket read timeout is set above it in the client, so a timeout response lands normally.
const INBOX_WAIT_TIMEOUT_MS: u64 = 8_000;
/// Backoff after a malformed, unknown-bot, capacity or transport wait failure.
const INBOX_WAIT_RETRY_START: Duration = Duration::from_millis(250);
const INBOX_WAIT_RETRY_MAX: Duration = Duration::from_secs(4);
/// How often the window reads the live route while a turn streams: 400 ms is fast enough
/// that text lands in the rhythm it is written, and slow enough that a laptop on battery
/// never notices.
const POLL_STREAMING: Duration = Duration::from_millis(400);
/// How often it reads the live route when nothing is in flight: one small request a second.
/// That request is the live projection alone — the store is read on a slower beat, below —
/// so a still window costs one JSON reply per second and no frames at all, because an
/// unchanged reading never wakes it.
const POLL_QUIET: Duration = Duration::from_secs(1);
/// How many quiet live reads pass between full store reads: every eight seconds the window
/// re-reads the project, so a filing or a transcript changed by something else still lands.
const STORE_EVERY: usize = 8;
/// Decoded animation bytes above which a pool portrait streams its frames instead of keeping
/// every frame in memory: Rune retains frame 0, the encoded GIF and at most two decoded frames.
const PORTRAIT_ANIMATION_STREAM_OVER: u64 = 1024 * 1024;

/// Streaming reply text is revealed a character at a time, never as the whole poll chunk: a
/// steady reader's pace when the backlog is small, accelerating only enough to drain a chunk
/// within half a second so the live row keeps up with the wire without snapping.
const STREAM_PACE_CPS: f64 = 60.0;
const STREAM_DRAIN_SECS: f64 = 0.5;
const STREAM_PACE_CAP: f64 = 720.0;
/// The longest clock step a single tick may turn into characters, so a thread left hidden for
/// seconds does not burst its whole backlog onto one frame when the view returns.
const STREAM_TICK_DELTA_MAX: f64 = 0.05;

/// The wall clock in epoch milliseconds: the working header ticks against the wire's
/// `started_at` with it and pull rows read their age against it. A clock before the epoch
/// reads as zero rather than panicking. `MONKEY_NOW_MS` pins the clock for the
/// render-regression harness; unset, it reads the wall clock.
pub fn now_ms() -> u64 {
    static PINNED: OnceLock<Option<u64>> = OnceLock::new();
    if let Some(ms) = *PINNED.get_or_init(|| {
        std::env::var("MONKEY_NOW_MS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
    }) {
        return ms;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// An RFC3339 stamp as epoch milliseconds. The daemon writes UTC with milliseconds
/// (`2026-12-19T01:05:46.593Z`); offsets, a bare `Z` and up to nine fractional digits also read.
/// Anything else is `None` so the window never invents a start time.
pub fn parse_epoch_ms(stamp: &str) -> Option<u64> {
    let stamp = stamp.trim();
    let (date, rest) = stamp.split_once('T').or_else(|| stamp.split_once(' '))?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (time, offset_secs) = if let Some(time) = rest.strip_suffix('Z') {
        (time, 0i64)
    } else if let Some(index) = rest.rfind(['+', '-']) {
        let (time, zone) = rest.split_at(index);
        let sign = if zone.starts_with('-') { -1i64 } else { 1i64 };
        let mut zone_parts = zone[1..].split(':');
        let hours: i64 = zone_parts.next()?.parse().ok()?;
        let minutes: i64 = zone_parts.next()?.parse().ok()?;
        if zone_parts.next().is_some() || hours > 23 || minutes > 59 {
            return None;
        }
        (time, sign * (hours * 3600 + minutes * 60))
    } else {
        (rest, 0)
    };
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second_part = time_parts.next()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 {
        return None;
    }
    let (second_text, fraction) = match second_part.split_once('.') {
        Some((seconds, fraction)) => (seconds, Some(fraction)),
        None => (second_part, None),
    };
    let second: i64 = second_text.parse().ok()?;
    if second > 60 {
        return None;
    }
    let millis = match fraction {
        None => 0i64,
        Some(digits) => {
            if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let first = digits.as_bytes().iter().take(3).map(|byte| *byte as char).collect::<String>();
            let padded = format!("{first:0<3}");
            padded.parse::<i64>().ok()?
        }
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second.min(59) - offset_secs;
    u64::try_from(seconds * 1000 + millis).ok()
}

/// Days from 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's civil calendar).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let doy = (153 * shifted_month + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A running span as a person reads it: `0s`, `19s`, `1m 8s`, `1h 11m`. Whole seconds only.
pub fn elapsed_label(ms: u64) -> String {
    let secs = ms / 1000;
    if secs >= 3600 {
        let hours = secs / 3600;
        let minutes = (secs % 3600) / 60;
        if minutes == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {minutes}m")
        }
    } else if secs >= 60 {
        let minutes = secs / 60;
        let seconds = secs % 60;
        if seconds == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {seconds}s")
        }
    } else {
        format!("{secs}s")
    }
}

/// A measured duration as the window writes it: `0.7s`, `1.2s`, `19s`, `1m 3s`, `2m 14s`.
/// Used for the terminal footer, tool rows, thought rows, the settled turn line and the
/// dispatch metadata; a running timer keeps the whole-second `elapsed_label`.
pub fn duration_label(ms: u64) -> String {
    if ms == 0 {
        return "0s".to_string();
    }
    if ms < 1000 {
        return format!("{:.1}s", ms as f64 / 1000.0);
    }
    if ms < 60_000 {
        if ms.is_multiple_of(1000) {
            return format!("{}s", ms / 1000);
        }
        return format!("{:.1}s", ms as f64 / 1000.0);
    }
    elapsed_label(ms)
}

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
    InReview,
    Done,
    Canceled,
}

/// The mark a state draws at the head of a row or strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateGlyph {
    /// A quiet outline ring: todo.
    Ring,
    /// A half-filled ring: work in progress.
    HalfRing,
    /// A heavier outline ring: in review.
    ThickRing,
    /// A check mark: done.
    Check,
    /// A cross: canceled.
    Cross,
}

/// One state's whole presentation in the window: the word it is called, the glyph it draws
/// and the ink it wears on the token ladder. The five domain states are defined here once so
/// the list, detail, Home and pull-request surfaces cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IssueStateStyle {
    pub status: Status,
    pub label: &'static str,
    pub glyph: StateGlyph,
    pub color: rune::Color,
}

impl Status {
    pub const ALL: [Status; 5] = [Status::Todo, Status::InProgress, Status::InReview, Status::Done, Status::Canceled];

    /// The state's word, glyph and ink on the measured token ladder: Todo grey ring,
    /// In progress amber half-ring, In review green ring, Done purple check, Canceled grey
    /// cross. Every ink clears WCAG AA for readable labels on every dark surface.
    pub fn style(self) -> IssueStateStyle {
        match self {
            Status::Todo => IssueStateStyle {
                status: Status::Todo,
                label: "Todo",
                glyph: StateGlyph::Ring,
                color: crate::theme::muted(),
            },
            Status::InProgress => IssueStateStyle {
                status: Status::InProgress,
                label: "In progress",
                glyph: StateGlyph::HalfRing,
                color: crate::theme::warning(),
            },
            Status::InReview => IssueStateStyle {
                status: Status::InReview,
                label: "In review",
                glyph: StateGlyph::ThickRing,
                color: crate::theme::success(),
            },
            Status::Done => IssueStateStyle {
                status: Status::Done,
                label: "Done",
                glyph: StateGlyph::Check,
                color: crate::theme::purple(),
            },
            Status::Canceled => IssueStateStyle {
                status: Status::Canceled,
                label: "Canceled",
                glyph: StateGlyph::Cross,
                color: crate::theme::muted_2(),
            },
        }
    }

    pub fn label(self) -> &'static str {
        self.style().label
    }

    /// The wire's word for it, which is the domain's word too.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::InReview => "in_review",
            Status::Done => "done",
            Status::Canceled => "canceled",
        }
    }

    pub fn parse(value: &str) -> Status {
        match value {
            "in_progress" => Status::InProgress,
            "in_review" => Status::InReview,
            "done" => Status::Done,
            "canceled" => Status::Canceled,
            _ => Status::Todo,
        }
    }
}

/// How urgent an issue is. Unset is not a level: an issue without one reads
/// `priority: null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssuePriority {
    Urgent,
    High,
    Medium,
    Low,
}

impl IssuePriority {
    pub const ALL: [IssuePriority; 4] = [
        IssuePriority::Urgent,
        IssuePriority::High,
        IssuePriority::Medium,
        IssuePriority::Low,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            IssuePriority::Urgent => "urgent",
            IssuePriority::High => "high",
            IssuePriority::Medium => "medium",
            IssuePriority::Low => "low",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IssuePriority::Urgent => "Urgent",
            IssuePriority::High => "High",
            IssuePriority::Medium => "Medium",
            IssuePriority::Low => "Low",
        }
    }

    pub fn parse(value: &str) -> Option<IssuePriority> {
        match value.trim().to_ascii_lowercase().as_str() {
            "urgent" => Some(IssuePriority::Urgent),
            "high" => Some(IssuePriority::High),
            "medium" => Some(IssuePriority::Medium),
            "low" => Some(IssuePriority::Low),
            _ => None,
        }
    }
}

/// One linked pull request chip on an issue payload (`pulls[]`). Every field the
/// daemon may redact reads as `None`; an unreadable pull keeps its chip and error.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssuePullChip {
    pub url: String,
    pub repo: Option<String>,
    pub number: Option<u64>,
    pub title: Option<String>,
    pub state: Option<String>,
    pub draft: Option<bool>,
    pub verdict: Option<PullVerdict>,
    pub readable: bool,
    pub error: Option<String>,
}

impl IssuePullChip {
    /// The chip's short label: `repo#number`, else the URL, else a plain word.
    pub fn label(&self) -> String {
        match (self.repo.as_deref(), self.number) {
            (Some(repo), Some(number)) if !repo.is_empty() => format!("{repo}#{number}"),
            (_, Some(number)) => format!("#{number}"),
            _ => {
                let url = self.url.trim();
                if url.is_empty() {
                    "Pull request".to_string()
                } else {
                    url.to_string()
                }
            }
        }
    }

    /// The state word a person reads, when the wire gave one.
    pub fn state_label(&self) -> Option<String> {
        let state = self.state.as_deref()?.trim();
        if state.is_empty() {
            return None;
        }
        if self.draft == Some(true) && state == "open" {
            return Some("Draft".to_string());
        }
        match state {
            "open" => Some("Open".to_string()),
            "closed" => Some("Closed".to_string()),
            "merged" => Some("Merged".to_string()),
            other => Some(other.to_string()),
        }
    }

    /// The checks verdict word, when the wire gave one.
    pub fn verdict_label(&self) -> Option<&'static str> {
        match self.verdict? {
            PullVerdict::Passing => Some("Checks passing"),
            PullVerdict::Failing => Some("Checks failing"),
            PullVerdict::Pending => Some("Checks pending"),
            PullVerdict::None => Some("No checks"),
        }
    }
}

/// One linked dispatch chip on an issue payload (`dispatches[]`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueDispatchChip {
    pub id: String,
    pub issue: Option<String>,
    pub project: Option<String>,
    pub bot: String,
    pub thread: Option<String>,
    pub state: String,
    pub summary: Option<String>,
    pub pull: Option<ConversationPull>,
    pub at: String,
    /// The terminal dispatch's elapsed time when the payload carries it.
    pub duration_ms: Option<u64>,
}

/// One linked thread chip on an issue payload (`threads[]`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueThreadChip {
    pub id: String,
    pub bot: Option<String>,
    pub project: Option<String>,
    pub session: Option<String>,
    pub unread: bool,
    pub unread_count: usize,
}

/// One comment on an issue payload's `comments[]`: a bot's words, when it wrote them, and
/// the dispatch that produced them when there was one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueCommentView {
    pub id: String,
    pub bot: String,
    pub at: String,
    pub body: String,
    pub dispatch: Option<String>,
}

/// One issue, as the daemon said it.
#[derive(Debug, Clone, PartialEq)]
pub struct IssueView {
    pub id: String,
    pub project: String,
    pub qualified_id: String,
    pub captain: String,
    pub title: String,
    pub status: Status,
    pub body: String,
    /// The linked pull request URL, when the issue carries one.
    pub pull_request: Option<String>,
    pub priority: Option<IssuePriority>,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    pub dispatch: Option<String>,
    pub thread: Option<String>,
    pub pulls: Vec<IssuePullChip>,
    pub dispatches: Vec<IssueDispatchChip>,
    pub threads: Vec<IssueThreadChip>,
    pub comments: Vec<IssueCommentView>,
}

/// The id a row shows: four characters, in capitals. An id is a time-ordered prefix followed
/// by what tells one issue from another, so the tail is the part worth showing.
pub fn short_issue_id(id: &str) -> String {
    let id = id.to_uppercase();
    let count = id.chars().count();
    id.chars().skip(count.saturating_sub(4)).collect()
}

impl Default for IssueView {
    fn default() -> Self {
        IssueView {
            id: String::new(),
            project: String::new(),
            qualified_id: String::new(),
            captain: String::new(),
            title: String::new(),
            status: Status::Todo,
            body: String::new(),
            pull_request: None,
            priority: None,
            labels: Vec::new(),
            assignee: None,
            dispatch: None,
            thread: None,
            pulls: Vec::new(),
            dispatches: Vec::new(),
            threads: Vec::new(),
            comments: Vec::new(),
        }
    }
}

impl IssueView {
    /// The id a row shows: four characters, in capitals.
    pub fn short_id(&self) -> String {
        short_issue_id(&self.id)
    }

    /// The canonical cross-project key: `qualified_id` when the wire named one,
    /// else `project/id`, else the bare id for a legacy record.
    pub fn qualified(&self) -> String {
        if !self.qualified_id.trim().is_empty() {
            return self.qualified_id.clone();
        }
        if !self.project.trim().is_empty() {
            return format!("{}/{}", self.project, self.id);
        }
        self.id.clone()
    }

    /// Whether a selection key names this issue: its qualified id, its project/id
    /// pair, or (for a legacy selection) its bare id when ids are unique.
    pub fn matches_key(&self, key: &str) -> bool {
        self.id == key
            || self.qualified() == key
            || (!self.project.trim().is_empty() && format!("{}/{}", self.project, self.id) == key)
    }

    /// The body as prose, when there is one.
    pub fn body(&self) -> Option<&str> {
        let body = self.body.trim();
        (!body.is_empty()).then_some(body)
    }
}

/// What the compose form sends to `POST /projects/{project}/issues`: the three
/// existing fields plus the optional enrichment, each present only when the person set it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueCreate {
    pub title: String,
    pub description: String,
    pub status: Option<Status>,
    pub priority: Option<IssuePriority>,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    pub pull_request: Option<String>,
    pub dispatch: Option<String>,
    pub thread: Option<String>,
}

/// A partial edit sent to `POST /issues/{project}/{issue}/edit`. `None` leaves a field
/// alone; `Some(None)` clears a nullable field; `Some(vec![])` clears labels.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueChanges {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub assignee: Option<Option<String>>,
    pub priority: Option<Option<IssuePriority>>,
    pub labels: Option<Vec<String>>,
    pub pull_request: Option<Option<String>>,
    pub dispatch: Option<Option<String>>,
    pub thread: Option<Option<String>>,
    pub external_ticket: Option<Option<String>>,
}

/// One issue linked from a pull request payload's `issues[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrIssueRef {
    pub id: String,
    pub project: String,
    pub qualified_id: String,
    pub title: String,
    pub status: Status,
}

impl Default for PrIssueRef {
    fn default() -> Self {
        PrIssueRef {
            id: String::new(),
            project: String::new(),
            qualified_id: String::new(),
            title: String::new(),
            status: Status::Todo,
        }
    }
}

impl PrIssueRef {
    pub fn short_id(&self) -> String {
        short_issue_id(&self.id)
    }

    pub fn qualified(&self) -> String {
        if !self.qualified_id.trim().is_empty() {
            return self.qualified_id.clone();
        }
        if !self.project.trim().is_empty() {
            return format!("{}/{}", self.project, self.id);
        }
        self.id.clone()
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
    RootAnswer(Box<crate::root_answer::RootAnswer>),
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    Graph { title: String, series: Vec<SeriesView> },
    Report { title: String, body: String },
    /// One tool call: the command on one line, and what it printed, kept whole. While the call
    /// is in flight `done` is false and `output` is what has arrived so far. Exit code,
    /// duration and completion status are read when the wire carries them; absent fields
    /// stay absent and the terminal footer is drawn only for a real exit code or duration.
    Tool {
        call: String,
        name: String,
        command: String,
        output: Vec<String>,
        done: bool,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
        status: Option<String>,
    },
    /// One crew member on the roster, one line: its name and where its life stands.
    Crew { name: String, line: String },
    /// One file stored with the person's message: its display name, stored size and durable
    /// absolute path on the daemon's machine.
    File { name: String, size: u64, path: String },
    WorkJournal {
        work: String,
        state: Option<String>,
        result: Option<ConversationResult>,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EntryView {
    pub id: String,
    pub role: String,
    pub parts: Vec<PartView>,
    /// The route decision the daemon recorded with this entry, when routing ran for the turn.
    pub route: Option<crate::route::WorkRoute>,
    /// The entry in this thread this one replies to, when it replies.
    pub reply_to: Option<String>,
    /// The settled turn's elapsed time when the wire carries it: set only on the entry that
    /// completes a turn or terminal dispatch work, null on ordinary and legacy rows.
    pub duration_ms: Option<u64>,
}

/// One file waiting in the composer, before the daemon stores its own copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAttachment {
    /// The path the person gave: absolute, or relative to the thread's project root.
    pub path: String,
    /// The name the chip shows: the source path's basename.
    pub name: String,
}

/// One message as the composer sends it: the text, the files to attach and the entry it
/// replies to. The wire accepts the text empty or omitted when files are attached.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutgoingMessage {
    pub text: String,
    pub attachments: Vec<PendingAttachment>,
    pub reply_to: Option<String>,
}

/// Everything a refused send puts back in the composer: what was typed, the pending files
/// and the reply target, all kept for the retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentDraft {
    key: String,
    text: String,
    attachments: Vec<PendingAttachment>,
    reply_to: Option<String>,
}

/// One send in flight, as the identity a second press would repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SendKey {
    key: String,
    text: String,
    attachments: Vec<String>,
    reply_to: Option<String>,
}

impl SentDraft {
    fn send_key(&self) -> SendKey {
        SendKey {
            key: self.key.clone(),
            text: self.text.clone(),
            attachments: self.attachments.iter().map(|file| file.path.clone()).collect(),
            reply_to: self.reply_to.clone(),
        }
    }
}

fn send_key_of(key: &str, text: &str) -> SendKey {
    SendKey {
        key: key.to_string(),
        text: text.to_string(),
        attachments: Vec::new(),
        reply_to: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ComposerExtras {
    attachments: Vec<PendingAttachment>,
    reply_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanView {
    pub id: String,
    pub title: String,
    pub gate: String,
    pub markdown: String,
}

/// Where a conversation stands with the engine, in the wire's own words: `waiting` when an
/// open ask outranks everything, `working` while a turn runs, `idle` otherwise.
///
/// The glyph order is loudness: `Waiting` draws the most ink of the three because it is the
/// only state the machine cannot finish by itself — an open ask outranks a running turn, so
/// the rollup says `waiting` even while work streams; `Working` draws half because work is
/// underway and the person need only watch; `Idle` draws nothing — a resting conversation
/// stays as quiet as it was before the engine ever ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TurnState {
    #[default]
    Idle,
    Working,
    Waiting,
}

impl TurnState {
    /// The wire's word for it, the `/live` route's `status`.
    pub fn as_str(self) -> &'static str {
        match self {
            TurnState::Idle => "idle",
            TurnState::Working => "working",
            TurnState::Waiting => "waiting",
        }
    }

    /// The wire's word, read back.
    pub fn parse(value: &str) -> TurnState {
        match value {
            "working" | "running" => TurnState::Working,
            "waiting" => TurnState::Waiting,
            _ => TurnState::Idle,
        }
    }
}

/// The engine's last word on one thread's turn: which entry is in flight (the id joins the
/// streaming block to the entry the daemon later stores under it), the state the rail reads,
/// and how much of the session's window and inbox are in use.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveView {
    /// The entry the stream is writing into. It stays set after the turn settles — the
    /// block keeps its keys through the settling — and clears when the next turn opens.
    pub entry: String,
    pub state: TurnState,
    /// `contextUsage.percent`, when the engine has said it: shown beside the composer.
    pub context_percent: Option<u8>,
    /// Messages waiting to be delivered to the captain on the next turn.
    pub queued: usize,
    /// What the engine is writing right now, as `/live` carries it. Empty when the
    /// daemon has nothing in flight or nothing yet said.
    pub text: String,
    pub thinking: String,
    /// The thinking blocks in stream order, each with its measured duration when reported.
    pub thinking_blocks: Vec<ThinkingBlockView>,
    /// The tool calls in flight, in the order they opened.
    pub tools: Vec<LiveToolView>,
    /// The daemon's own words for the turn: it is writing, and it has come to rest.
    pub streaming: bool,
    pub settled: bool,
    /// The turn's start as epoch milliseconds, from the wire's `started_at`; the working
    /// header ticks against it. Absent on a payload that does not carry one.
    pub started_at: Option<u64>,
    /// Every work item in flight, in start order. A conversation turn and a dispatch are
    /// separate rows; the top-level fields above are the most recently begun work, kept so
    /// a daemon that predates `works` still draws its turn.
    pub works: Vec<WorkLive>,
    pub dispatches: std::collections::BTreeMap<String, ConversationDispatch>,
}

/// One work item in flight, as `works[]` names it: the ordinary conversation turn (`work`
/// is `None`) or one dispatch (`work` is its id). Thinking is separate from the answer and
/// empty once the turn settles. `progress` is the daemon's small live snapshot, never a
/// count the window derives.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorkLive {
    /// `None` for the conversation turn, the dispatch id for a dispatch.
    pub work: Option<String>,
    /// The entry this work writes into, when the daemon names one.
    pub entry: String,
    pub text: String,
    /// What the model is thinking, bounded by the daemon and cleared when it settles.
    pub thinking: String,
    /// The thinking blocks in stream order, each with its measured duration when reported.
    pub thinking_blocks: Vec<ThinkingBlockView>,
    pub tools: Vec<LiveToolView>,
    pub streaming: bool,
    pub settled: bool,
    /// `progress.steps` and `progress.last_tool`, as the daemon snapshots them.
    pub steps: Option<u64>,
    pub last_tool: Option<String>,
    pub last_activity: Option<String>,
    /// This work item's start as epoch milliseconds, from the wire's `started_at`.
    pub started_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConversationDispatch {
    pub id: String,
    pub bot: String,
    pub thread: Option<String>,
    pub project: String,
    pub assignment: String,
    pub state: String,
    /// The branch the dispatch left its work on, once settled; the diff route reads it.
    pub branch: Option<String>,
    /// The clock reading the route stamps: "14:26".
    pub at: String,
    /// The dispatch's spend as the route sends it.
    pub cost: String,
    pub reason: Option<String>,
    pub timeout_recovery: bool,
    pub recovery_choices: Vec<String>,
    pub result: Option<ConversationResult>,
    /// Whether the branch's changes were copied into the project folder. An old
    /// record that never carried the field reads as not applied.
    pub applied: bool,
    /// The issue the draft belongs to, once one has been tied.
    pub issue: Option<String>,
    /// The canonical `<project>/<issue>` key the dispatch payload carries, when tied.
    pub issue_qualified_id: Option<String>,
    /// The draft, once one is open. The url is kept and never drawn: the column
    /// shows the number.
    pub pull: Option<ConversationPull>,
    /// A running dispatch's streamed text and the tools it is running, from the record
    /// itself. `None` once the run is no longer held; it never becomes the typed result.
    pub progress: Option<DispatchProgress>,
    /// The route decision the daemon recorded for this dispatch, when routing ran.
    pub route: Option<crate::route::WorkRoute>,
    /// The terminal dispatch's elapsed time when the wire carries it, null while queued or
    /// running and on legacy or reconciled records.
    pub duration_ms: Option<u64>,
}

/// A running dispatch's progress, as a dispatch record carries it: the child's text and
/// the tool identities it is running, never arguments or output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DispatchProgress {
    pub text: String,
    pub tools: Vec<String>,
}

/// How one captured evidence artifact's raw read stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawState {
    Pending,
    Loaded,
    Failed(String),
}

/// The per-dispatch evidence cache: created only when the evidence surface is opened, and
/// kept so reopening never refetches the same bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EvidenceCache {
    pub fingerprint: String,
    pub items: Vec<crate::evidence::EvidenceItem>,
    pub raw: std::collections::BTreeMap<usize, RawState>,
}

/// A draft the daemon opened. The number is the forge's. The url is not drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConversationPull {
    pub url: String,
    pub number: u64,
}

impl ConversationDispatch {
    /// Landing is offered on a settled result only. Running, failed and cancelled
    /// have nothing to land. A missing branch is not a reason to hide the actions:
    /// the daemon refuses, and that refusal is what the window shows.
    pub fn offers_landing(&self) -> bool {
        self.state == "settled" && self.result.is_some()
    }

    /// Whether a settlement is still waiting on a person: it can land, and at least one
    /// of the two landings (apply or draft) has not happened yet.
    pub fn awaiting_landing(&self) -> bool {
        self.offers_landing() && (!self.applied || self.pull.is_none())
    }

    /// A dispatch with a terminal state: settled, failed or cancelled.
    pub fn terminal(&self) -> bool {
        matches!(self.state.as_str(), "settled" | "failed" | "cancelled")
    }

    /// A dispatch whose run failed.
    pub fn failed(&self) -> bool {
        self.state == "failed"
    }

    /// The canonical issue key a dispatch links back to: the wire's `issue_qualified_id`
    /// first, else `project/issue` when both are present.
    pub fn issue_link_key(&self) -> Option<String> {
        if let Some(key) = self
            .issue_qualified_id
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            return Some(key.to_string());
        }
        let issue = self.issue.as_deref()?.trim();
        if issue.is_empty() {
            return None;
        }
        let project = self.project.trim();
        if project.is_empty() {
            None
        } else {
            Some(format!("{project}/{issue}"))
        }
    }

    /// The issue id and the draft's number, never the url.
    pub fn draft_line(&self) -> Option<String> {
        let pull = self.pull.as_ref()?;
        let number = format!("#{}", pull.number);
        match self.issue.as_deref().filter(|issue| !issue.is_empty()) {
            Some(issue) => Some(format!("{issue} · {number}")),
            None => Some(number),
        }
    }
}

/// Which landing the person asked for. The two are independent: doing one does
/// not do the other, and neither runs on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandingKind {
    Apply,
    Draft,
}

/// Why a landing did not happen, in the daemon's words and the status it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingRefusal {
    pub status: u16,
    pub error: String,
}

/// A refusal the column is still showing. Already applied is not one of these:
/// that answer is the Applied line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LandingNotice {
    pub apply: Option<String>,
    pub pull: Option<String>,
}

/// The daemon's overlapping-paths sentence, split so only the path list is danger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlapSentence {
    pub text: String,
    pub paths_at: usize,
}

const OVERLAP_LEAD: &str =
    "the project has uncommitted changes on paths this dispatch also changes: ";

/// The overlapping-paths refusal, when the daemon's sentence is that one.
/// Anything else is shown whole, in the daemon's words.
pub fn overlap_sentence(error: &str) -> Option<OverlapSentence> {
    let paths = error.strip_prefix(OVERLAP_LEAD)?;
    if paths.is_empty() {
        return None;
    }
    Some(OverlapSentence {
        text: error.to_string(),
        paths_at: OVERLAP_LEAD.len(),
    })
}

fn already_applied(error: &str) -> bool {
    error.contains("was already applied")
}

/// What the column draws under a settled result. The view does not decide which
/// dispatch gets it; this is that decision, already made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingPaint {
    pub apply: bool,
    pub draft: bool,
    pub applied: bool,
    pub draft_line: Option<String>,
    /// The draft's URL when one exists, so the muted draft line can open the PR pane.
    pub pull_url: Option<String>,
    pub overlap: Option<OverlapSentence>,
    pub apply_error: Option<String>,
    pub pull_error: Option<String>,
}

/// One pull request's overview, in the daemon's `POST /pulls/get` shape.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullOverviewView {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub url: String,
    pub base: String,
    pub head: String,
    pub mergeable: Option<String>,
    pub review_decision: Option<String>,
    pub approvals: usize,
    pub additions: u64,
    pub deletions: u64,
    pub body: String,
    /// Every issue whose `pull_request` is this PR or whose tied dispatch opened it.
    pub issues: Vec<PrIssueRef>,
}

impl PullOverviewView {
    /// The state word the pane draws: a draft open pull request reads as `Draft`, anything
    /// else is the daemon's own state word.
    pub fn state_label(&self) -> String {
        if self.draft && self.state == "open" {
            return "Draft".to_string();
        }
        match self.state.as_str() {
            "open" => "Open".to_string(),
            "closed" => "Closed".to_string(),
            "merged" => "Merged".to_string(),
            "" => "State not reported".to_string(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            }
        }
    }
}

/// The check rollup's verdict, exactly the daemon's four words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullVerdict {
    Passing,
    Failing,
    Pending,
    #[default]
    None,
}

impl PullVerdict {
    pub fn parse(value: &str) -> Option<PullVerdict> {
        match value {
            "passing" => Some(PullVerdict::Passing),
            "failing" => Some(PullVerdict::Failing),
            "pending" => Some(PullVerdict::Pending),
            "none" => Some(PullVerdict::None),
            _ => None,
        }
    }
}

/// One check run or commit status on a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullCheckView {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub url: Option<String>,
}

impl PullCheckView {
    /// The check's outcome as the wire names it: its conclusion when completed, else its
    /// status. Nothing invented when both are empty.
    pub fn detail(&self) -> String {
        self.conclusion
            .as_deref()
            .filter(|text| !text.is_empty())
            .or_else(|| (!self.status.is_empty()).then_some(self.status.as_str()))
            .unwrap_or_default()
            .to_string()
    }
}

/// A pull request's checks, in the daemon's `POST /pulls/checks` shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullChecksView {
    pub repo: String,
    pub number: u64,
    pub verdict: PullVerdict,
    pub total: usize,
    pub failing: Vec<PullCheckView>,
    pub pending: Vec<PullCheckView>,
}

impl PullChecksView {
    /// The one verdict row's words, derived from the daemon's verdict and its lists.
    pub fn verdict_line(&self) -> String {
        match self.verdict {
            PullVerdict::Failing => format!(
                "Failing · {} of {} {}",
                self.failing.len(),
                self.total,
                if self.total == 1 { "check" } else { "checks" }
            ),
            PullVerdict::Pending => format!(
                "Pending · {} of {} {}",
                self.pending.len(),
                self.total,
                if self.total == 1 { "check" } else { "checks" }
            ),
            PullVerdict::Passing => format!(
                "Passing · {} {}",
                self.total,
                if self.total == 1 { "check" } else { "checks" }
            ),
            PullVerdict::None => "No checks".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullCommentKind {
    Issue,
    Review,
}

/// One comment on a pull request: an issue comment or an inline review comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullCommentView {
    pub id: String,
    pub kind: PullCommentKind,
    pub author: String,
    pub body: String,
    pub created_at: Option<String>,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub resolved: Option<bool>,
}

/// A pull request's comments, in the daemon's `POST /pulls/comments` shape and order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullCommentsView {
    pub repo: String,
    pub number: u64,
    pub comments: Vec<PullCommentView>,
}

/// The lifecycle word on a global list row, exactly the daemon's three values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullState {
    #[default]
    Open,
    Closed,
    Merged,
}

impl PullState {
    pub fn parse(value: &str) -> Option<PullState> {
        match value {
            "open" => Some(PullState::Open),
            "closed" => Some(PullState::Closed),
            "merged" => Some(PullState::Merged),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PullState::Open => "Open",
            PullState::Closed => "Closed",
            PullState::Merged => "Merged",
        }
    }
}

/// One row of `GET /pulls`'s `pulls[]`: every field the wire carries, optional ones kept
/// absent rather than invented.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullListRow {
    pub repo: String,
    pub projects: Vec<String>,
    pub number: u64,
    pub title: String,
    pub state: PullState,
    pub draft: bool,
    pub url: String,
    pub author: String,
    pub base: String,
    pub head: String,
    pub additions: u64,
    pub deletions: u64,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub verdict: PullVerdict,
    pub checks_total: u64,
    pub readable: bool,
    pub error: Option<String>,
}

impl PullListRow {
    /// The row's stable identity: `repo#number`.
    pub fn key(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }

    /// The state word a row shows: an open draft reads `Draft`, anything else its own state.
    pub fn state_label(&self) -> &'static str {
        if self.draft && self.state == PullState::Open {
            "Draft"
        } else {
            self.state.label()
        }
    }

    /// The timestamp the row's age reads: `updated_at` when it parses, else `created_at`.
    pub fn age_stamp(&self) -> Option<&str> {
        self.updated_at
            .as_deref()
            .filter(|stamp| parse_epoch_ms(stamp).is_some())
            .or_else(|| {
                self.created_at
                    .as_deref()
                    .filter(|stamp| parse_epoch_ms(stamp).is_some())
            })
    }

    /// The row's age in milliseconds against `now_ms`, absent when both stamps are absent
    /// or unreadable.
    pub fn age_ms(&self, now_ms: u64) -> Option<u64> {
        self.age_stamp()
            .and_then(parse_epoch_ms)
            .map(|stamp| now_ms.saturating_sub(stamp))
    }
}

/// One row of `GET /pulls`'s `repos[]`: one per discovered repository, readable or not.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullRepoRow {
    pub repo: String,
    pub projects: Vec<String>,
    pub readable: bool,
    pub error: Option<String>,
    pub fetched_at: Option<String>,
}

/// `GET /pulls`'s exact response shape, as the window reads it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullListView {
    pub pulls: Vec<PullListRow>,
    pub repos: Vec<PullRepoRow>,
    pub cached: bool,
    pub fetched_at: Option<String>,
    pub ttl_secs: u64,
    pub open_per_repo: u64,
    pub closed_per_repo: u64,
}

/// The honest sections the global list groups rows under: what the wire's verdict, draft
/// flag and state can prove, never a merge or review claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PullGroup {
    Draft,
    ChecksFailing,
    ChecksPending,
    ChecksPassing,
    NoChecks,
    Merged,
    Closed,
}

impl PullGroup {
    pub const OPEN_ORDER: [PullGroup; 5] = [
        PullGroup::Draft,
        PullGroup::ChecksFailing,
        PullGroup::ChecksPending,
        PullGroup::ChecksPassing,
        PullGroup::NoChecks,
    ];
    pub const CLOSED_ORDER: [PullGroup; 2] = [PullGroup::Merged, PullGroup::Closed];

    pub fn label(self) -> &'static str {
        match self {
            PullGroup::Draft => "Draft",
            PullGroup::ChecksFailing => "Checks failing",
            PullGroup::ChecksPending => "Checks pending",
            PullGroup::ChecksPassing => "Checks passing",
            PullGroup::NoChecks => "No checks",
            PullGroup::Merged => "Merged",
            PullGroup::Closed => "Closed",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            PullGroup::Draft => "draft",
            PullGroup::ChecksFailing => "checks-failing",
            PullGroup::ChecksPending => "checks-pending",
            PullGroup::ChecksPassing => "checks-passing",
            PullGroup::NoChecks => "no-checks",
            PullGroup::Merged => "merged",
            PullGroup::Closed => "closed",
        }
    }
}

/// The one section a row belongs to. Precedence: a closed or merged row by its state; an
/// open draft is Draft whatever its checks say; otherwise the wire's verdict picks the group.
pub fn pull_group(row: &PullListRow) -> PullGroup {
    match row.state {
        PullState::Merged => PullGroup::Merged,
        PullState::Closed => PullGroup::Closed,
        PullState::Open => {
            if row.draft {
                PullGroup::Draft
            } else {
                match row.verdict {
                    PullVerdict::Failing => PullGroup::ChecksFailing,
                    PullVerdict::Pending => PullGroup::ChecksPending,
                    PullVerdict::Passing => PullGroup::ChecksPassing,
                    PullVerdict::None => PullGroup::NoChecks,
                }
            }
        }
    }
}

/// Whether a row belongs to the current state view and project scope. The wire already
/// scopes its answer; this keeps a stale answer or a fixture honest.
pub fn pull_matches_view(row: &PullListRow, scope: Option<&str>, closed_view: bool) -> bool {
    let in_view = if closed_view {
        matches!(row.state, PullState::Closed | PullState::Merged)
    } else {
        row.state == PullState::Open
    };
    let in_scope = scope.is_none_or(|project| row.projects.iter().any(|id| id == project));
    in_view && in_scope
}

/// Whether a repository row belongs to the current project scope.
pub fn pull_repo_matches_scope(repo: &PullRepoRow, scope: Option<&str>) -> bool {
    scope.is_none_or(|project| repo.projects.iter().any(|id| id == project))
}

/// The non-empty sections for the current view, in group order, keeping the wire's row
/// order inside each section. Empty groups disappear.
pub fn pull_groups<'a>(
    rows: &[&'a PullListRow],
    closed_view: bool,
) -> Vec<(PullGroup, Vec<&'a PullListRow>)> {
    let order: &[PullGroup] = if closed_view {
        &PullGroup::CLOSED_ORDER
    } else {
        &PullGroup::OPEN_ORDER
    };
    order
        .iter()
        .filter_map(|&group| {
            let matching: Vec<&PullListRow> = rows
                .iter()
                .copied()
                .filter(|row| pull_matches_view(row, None, closed_view) && pull_group(row) == group)
                .collect();
            (!matching.is_empty()).then_some((group, matching))
        })
        .collect()
}

/// A compact relative age from milliseconds: `just now`, `12s`, `5m`, `2h`, `3d`, `2mo`, `1y`.
pub fn relative_age(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 5 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3_600)
    } else if secs < 2_592_000 {
        format!("{}d", secs / 86_400)
    } else if secs < 31_536_000 {
        format!("{}mo", secs / 2_592_000)
    } else {
        format!("{}y", secs / 31_536_000)
    }
}

/// The quiet freshness line a relative age becomes: `Updated 12s ago`, `Updated just now`.
pub fn freshness_line(age: &str) -> String {
    if age == "just now" {
        "Updated just now".to_string()
    } else {
        format!("Updated {age} ago")
    }
}

fn pull_field_error(what: &str, field: &str, expected: &str) -> String {
    format!("{what} has no valid {field:?} ({expected})")
}

fn pull_string(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<String, String> {
    map.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| pull_field_error(what, key, "string"))
}

fn pull_u64(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<u64, String> {
    map.get(key)
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| pull_field_error(what, key, "number"))
}

fn pull_bool(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<bool, String> {
    map.get(key)
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| pull_field_error(what, key, "boolean"))
}

fn pull_opt_string(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<Option<String>, String> {
    match map.get(key) {
        Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(text)) => Ok(Some(text.clone())),
        _ => Err(pull_field_error(what, key, "string or null")),
    }
}

fn pull_opt_u64(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<Option<u64>, String> {
    match map.get(key) {
        Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| pull_field_error(what, key, "number or null")),
        None => Err(pull_field_error(what, key, "number or null")),
    }
}

fn pull_opt_bool(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<Option<bool>, String> {
    match map.get(key) {
        Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Bool(value)) => Ok(Some(*value)),
        _ => Err(pull_field_error(what, key, "boolean or null")),
    }
}

/// Reads `POST /pulls/get`'s answer into the window's typed overview.
pub fn parse_pull_overview(value: &serde_json::Value) -> Result<PullOverviewView, String> {
    let what = "pull request overview";
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object"))?;
    Ok(PullOverviewView {
        repo: pull_string(map, "repo", what)?,
        number: pull_u64(map, "number", what)?,
        title: pull_string(map, "title", what)?,
        state: pull_string(map, "state", what)?,
        draft: pull_bool(map, "draft", what)?,
        url: pull_string(map, "url", what)?,
        base: pull_string(map, "base", what)?,
        head: pull_string(map, "head", what)?,
        mergeable: pull_opt_string(map, "mergeable", what)?,
        review_decision: pull_opt_string(map, "review_decision", what)?,
        approvals: pull_u64(map, "approvals", what)? as usize,
        additions: pull_u64(map, "additions", what)?,
        deletions: pull_u64(map, "deletions", what)?,
        body: pull_string(map, "body", what)?,
        issues: parse_pr_issue_refs(value),
    })
}

/// The reverse links every PR payload carries: `issues[]` rows with their canonical keys.
/// An old payload without the array reads as no linked issues rather than an error.
pub fn parse_pr_issue_refs(value: &serde_json::Value) -> Vec<PrIssueRef> {
    value
        .get("issues")
        .and_then(serde_json::Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let id = row["id"].as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    let project = row["project"].as_str().unwrap_or_default().trim().to_string();
                    let qualified_id = row["qualified_id"]
                        .as_str()
                        .filter(|key| !key.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            if project.is_empty() {
                                id.to_string()
                            } else {
                                format!("{project}/{id}")
                            }
                        });
                    Some(PrIssueRef {
                        id: id.to_string(),
                        project,
                        qualified_id,
                        title: row["title"].as_str().unwrap_or_default().to_string(),
                        status: Status::parse(row["status"].as_str().unwrap_or("todo")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_pull_check(value: &serde_json::Value, what: &str) -> Result<PullCheckView, String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} has a check that is not an object"))?;
    Ok(PullCheckView {
        name: pull_string(map, "name", what)?,
        status: pull_string(map, "status", what)?,
        conclusion: pull_opt_string(map, "conclusion", what)?,
        url: pull_opt_string(map, "url", what)?,
    })
}

fn parse_pull_checks_list(
    map: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
) -> Result<Vec<PullCheckView>, String> {
    let items = map
        .get(key)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| pull_field_error(what, key, "array"))?;
    items
        .iter()
        .map(|item| parse_pull_check(item, what))
        .collect()
}

/// Reads `POST /pulls/checks`'s answer into the window's typed rollup.
pub fn parse_pull_checks(value: &serde_json::Value) -> Result<PullChecksView, String> {
    let what = "pull request checks";
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object"))?;
    let verdict_text = pull_string(map, "verdict", what)?;
    let verdict = PullVerdict::parse(&verdict_text)
        .ok_or_else(|| format!("{what} carried an unknown verdict {verdict_text:?}"))?;
    Ok(PullChecksView {
        repo: pull_string(map, "repo", what)?,
        number: pull_u64(map, "number", what)?,
        verdict,
        total: pull_u64(map, "total", what)? as usize,
        failing: parse_pull_checks_list(map, "failing", what)?,
        pending: parse_pull_checks_list(map, "pending", what)?,
    })
}

/// Reads `POST /pulls/comments`'s answer into the window's typed comment list, keeping the
/// daemon's newest-first order untouched.
pub fn parse_pull_comments(value: &serde_json::Value) -> Result<PullCommentsView, String> {
    let what = "pull request comments";
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object"))?;
    let repo = pull_string(map, "repo", what)?;
    let number = pull_u64(map, "number", what)?;
    let items = map
        .get("comments")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| pull_field_error(what, "comments", "array"))?;
    let mut comments = Vec::with_capacity(items.len());
    for item in items {
        let comment = item
            .as_object()
            .ok_or_else(|| format!("{what} has a comment that is not an object"))?;
        let kind_text = pull_string(comment, "kind", what)?;
        let kind = match kind_text.as_str() {
            "issue" => PullCommentKind::Issue,
            "review" => PullCommentKind::Review,
            other => return Err(format!("{what} carried an unknown kind {other:?}")),
        };
        comments.push(PullCommentView {
            id: pull_string(comment, "id", what)?,
            kind,
            author: pull_string(comment, "author", what)?,
            body: pull_string(comment, "body", what)?,
            created_at: pull_opt_string(comment, "created_at", what)?,
            path: pull_opt_string(comment, "path", what)?,
            line: pull_opt_u64(comment, "line", what)?,
            resolved: pull_opt_bool(comment, "resolved", what)?,
        });
    }
    Ok(PullCommentsView {
        repo,
        number,
        comments,
    })
}

fn pull_list_strings(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn pull_list_opt_text(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn pull_list_opt_stamp(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|stamp| !stamp.is_empty())
        .map(str::to_string)
}

fn pull_list_row(row: &serde_json::Value) -> PullListRow {
    let state = row["state"]
        .as_str()
        .and_then(PullState::parse)
        .unwrap_or_default();
    PullListRow {
        repo: row["repo"].as_str().unwrap_or_default().to_string(),
        projects: pull_list_strings(&row["projects"]),
        number: row["number"].as_u64().unwrap_or(0),
        title: row["title"].as_str().unwrap_or_default().to_string(),
        state,
        draft: row["draft"].as_bool().unwrap_or(false),
        url: row["url"].as_str().unwrap_or_default().to_string(),
        author: pull_list_opt_text(&row["author"]).unwrap_or_else(|| "unknown".to_string()),
        base: row["base"].as_str().unwrap_or_default().to_string(),
        head: row["head"].as_str().unwrap_or_default().to_string(),
        additions: row["additions"].as_u64().unwrap_or(0),
        deletions: row["deletions"].as_u64().unwrap_or(0),
        created_at: pull_list_opt_stamp(&row["created_at"]),
        updated_at: pull_list_opt_stamp(&row["updated_at"]),
        verdict: row["verdict"].as_str().and_then(PullVerdict::parse).unwrap_or_default(),
        checks_total: row["checks_total"].as_u64().unwrap_or(0),
        readable: row["readable"].as_bool().unwrap_or(true),
        error: pull_list_opt_text(&row["error"]),
    }
}

fn pull_list_repo(row: &serde_json::Value) -> PullRepoRow {
    PullRepoRow {
        repo: row["repo"].as_str().unwrap_or_default().to_string(),
        projects: pull_list_strings(&row["projects"]),
        readable: row["readable"].as_bool().unwrap_or(true),
        error: pull_list_opt_text(&row["error"]),
        fetched_at: pull_list_opt_stamp(&row["fetched_at"]),
    }
}

/// Reads `GET /pulls`'s answer into the window's typed list. Optional fields and nulls read
/// as absent or zero; a malformed row never invents a value the wire did not carry.
pub fn parse_pull_list(value: &serde_json::Value) -> Result<PullListView, String> {
    let what = "pull request list";
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object"))?;
    let pulls = map
        .get("pulls")
        .and_then(serde_json::Value::as_array)
        .map(|rows| rows.iter().map(pull_list_row).collect())
        .unwrap_or_default();
    let repos = map
        .get("repos")
        .and_then(serde_json::Value::as_array)
        .map(|rows| rows.iter().map(pull_list_repo).collect())
        .unwrap_or_default();
    let bounds = map.get("bounds");
    Ok(PullListView {
        pulls,
        repos,
        cached: map.get("cached").and_then(serde_json::Value::as_bool).unwrap_or(false),
        fetched_at: map
            .get("fetched_at")
            .and_then(pull_list_opt_stamp),
        ttl_secs: map.get("ttl_secs").and_then(serde_json::Value::as_u64).unwrap_or(0),
        open_per_repo: bounds
            .and_then(|bounds| bounds.get("open_per_repo"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        closed_per_repo: bounds
            .and_then(|bounds| bounds.get("closed_per_repo"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    })
}

/// One open pull request in the side pane, keyed by the URL it was opened from.
#[derive(Debug, Clone, PartialEq)]
pub struct PullPane {
    pub url: String,
    pub overview: Option<PullOverviewView>,
    pub checks: Option<PullChecksView>,
    pub comments: Option<PullCommentsView>,
    pub overview_error: Option<String>,
    pub checks_error: Option<String>,
    pub comments_error: Option<String>,
    pub loading: bool,
    pub reply: rune::TextEdit,
    pub reply_sending: bool,
    pub reply_error: Option<String>,
    pub editing: bool,
    pub edit_title: rune::TextEdit,
    pub edit_body: rune::TextEdit,
    pub edit_saving: bool,
    pub edit_error: Option<String>,
    /// Whether the Checks section is open. Collapsible; open until the person folds it.
    pub checks_open: bool,
}

impl PullPane {
    pub fn new(url: &str) -> PullPane {
        PullPane {
            url: url.to_string(),
            overview: None,
            checks: None,
            comments: None,
            overview_error: None,
            checks_error: None,
            comments_error: None,
            loading: true,
            reply: rune::TextEdit::default(),
            reply_sending: false,
            reply_error: None,
            editing: false,
            edit_title: rune::TextEdit::default(),
            edit_body: rune::TextEdit::default(),
            edit_saving: false,
            edit_error: None,
            checks_open: true,
        }
    }

    /// The tab's visible word: `#N` when the overview or the URL names the number.
    pub fn tab_title(&self) -> String {
        let number = self
            .overview
            .as_ref()
            .map(|overview| overview.number)
            .or_else(|| pull_number_of_url(&self.url));
        match number {
            Some(number) => format!("#{number}"),
            None => "Pull request".to_string(),
        }
    }

    /// The tab's accessible name.
    pub fn tab_name(&self) -> String {
        match &self.overview {
            Some(overview) => format!(
                "Pull request #{} in {}",
                overview.number, overview.repo
            ),
            None => format!("Pull request {}", self.tab_title()),
        }
    }
}

/// The pull request number a GitHub pull URL names, for display only. The daemon resolves the
/// authoritative repo and number from the URL; the window never sends a guessed pair.
pub fn pull_number_of_url(url: &str) -> Option<u64> {
    let after = url.split("/pull/").nth(1)?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConversationResult {
    pub summary: String,
    pub changed: Vec<String>,
    pub findings: Vec<String>,
    pub questions: Vec<String>,
    pub report: Option<String>,
    /// The before/after evidence a settled result carries. Always present on the wire now;
    /// old records without it load with an empty list and show nothing extra.
    pub evidence: Vec<crate::evidence::EvidenceItem>,
}

/// One tool call in flight as `/live` names it: its id, its name, the one line the daemon
/// says about it, and the end of what it has printed — at most `tail::LINES` lines, with
/// `lines` counting the whole output. The count is the daemon's, so the clamp under the tail
/// says what it is not showing without the window ever guessing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LiveToolView {
    pub call: String,
    pub name: String,
    pub summary: String,
    pub tail: Vec<String>,
    pub lines: usize,
    pub done: bool,
    /// The call's measured duration when the engine reported one; absent otherwise.
    pub duration_ms: Option<u64>,
    /// The call's exit code when the engine reported one; absent otherwise.
    pub exit_code: Option<i32>,
    /// The engine's completion state (`ok` or `failed`) once finished; null while running
    /// and on engines that do not report one.
    pub status: Option<String>,
}

/// One thinking block as the live wire carries it: the block's text, when its first delta
/// arrived, and the engine's own measured duration when it reported one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThinkingBlockView {
    pub id: String,
    pub text: String,
    pub started_at: Option<u64>,
    pub duration_ms: Option<u64>,
}

/// Counts of each real tool name in first-seen order. An unnamed call is skipped: the window
/// never invents a kind for a tool the wire did not name, and it applies no cap on kinds or
/// counts.
pub fn tool_counts<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        if let Some((_, count)) = counts.iter_mut().find(|(known, _)| known == name) {
            *count += 1;
        } else {
            counts.push((name.to_string(), 1));
        }
    }
    counts
}

/// One thread's half of a `/live` reading: the status the rail draws and whatever the
/// engine is writing. The window holds no rule about it — it copies what the route says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadLive {
    pub thread: String,
    pub status: TurnState,
    pub open_asks: usize,
    /// The entry this turn is writing into, as `/live` spells it: the id the store will
    /// write the same words under, so the block that streams is the block that settles.
    pub entry: String,
    pub streaming: bool,
    pub settled: bool,
    pub started_at: Option<u64>,
    pub text: String,
    pub thinking: String,
    pub thinking_blocks: Vec<ThinkingBlockView>,
    pub tools: Vec<LiveToolView>,
    pub context_percent: Option<u8>,
    pub queued: usize,
    pub works: Vec<WorkLive>,
    pub dispatches: Option<Vec<ConversationDispatch>>,
    /// The live row's own `unread` / `unread_count` when the daemon carries them; `None` for
    /// a payload from an older daemon so a poll never clears a reading it did not carry.
    pub unread: Option<crate::attention::Unread>,
}

/// One cheap poll: the live read, and the ask list when the route says it has moved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveReply {
    pub threads: Vec<ThreadLive>,
    /// A captain's id and the rollup status the rail draws.
    pub captains: Vec<(String, TurnState)>,
    /// `GET /projects/:id/asks`, fetched only when the open-ask count moved.
    pub asks: Option<Vec<AskView>>,
}

impl LiveReply {
    /// Whether any thread is writing: the daemon's answer decides the window's cadence,
    /// so a quiet conversation costs one read a second and nothing more.
    pub fn streaming(&self) -> bool {
        self.threads.iter().any(|thread| {
            thread.streaming
                || thread.works.iter().any(|work| work.streaming && !work.settled)
        })
    }

    /// How many asks the route says are open, across every thread.
    pub fn open_asks(&self) -> usize {
        self.threads.iter().map(|thread| thread.open_asks).sum()
    }
}

/// What became of an ask. MONK-15's record: an answered ask remembers its answer and a
/// time, and refuses a second one.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum AskResolution {
    #[default]
    Open,
    Answered { answer: String, at: String },
    /// The wire's own decline, kept distinct from an answer that happened to spell a no so
    /// the settled card can say it was declined instead of quoting the word back.
    Declined { at: String },
}

/// One ask the engine put to the person: a question at body size, its detail a line of code,
/// its options quiet text actions. The record outlives the answer — what the person allowed
/// is their own memory, so an answered ask keeps its place instead of vanishing.
#[derive(Debug, Clone, PartialEq)]
pub struct AskView {
    pub id: String,
    pub captain: String,
    pub thread: String,
    /// The question itself: "Allow tool: bash".
    pub question: String,
    /// The line under the question when one belongs there: "Command: echo monkey-ask-ok".
    pub detail: Option<String>,
    pub options: Vec<String>,
    /// An approval dialog (`extension_ui_request` with `approval: true`), the kind that
    /// resolves to "Approved · <tool>" or "Denied".
    pub approval: bool,
    /// The turn's clock as the person reads it: "10:14".
    pub opened_at: String,
    pub resolution: AskResolution,
    /// Set when the question is a bot Monkey proposes. The ask is the decision either way;
    /// this is what the person reads before making it.
    pub proposal: Option<ProposalView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotInboxRow {
    pub bot: String,
    pub thread: String,
    pub project: Option<String>,
    pub audience: String,
    pub actionable: bool,
    pub ask: AskView,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotInboxView {
    pub bot: String,
    pub kind: String,
    pub asks: Vec<BotInboxRow>,
    pub completions: Vec<BotInboxCompletion>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotInboxCompletion {
    pub revision: u64,
    pub dispatch: ConversationDispatch,
    pub evidence: Vec<BriefingEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotInboxWaitReason {
    Handshake,
    Changed,
    Timeout,
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotInboxWait {
    pub bot: String,
    pub cursor: String,
    pub reason: BotInboxWaitReason,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotInboxWaitError {
    Unsupported,
    Refused { status: u16, message: String },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestStaleness {
    Unchanged,
    Changed,
}

impl DigestStaleness {
    pub fn label(self) -> &'static str {
        match self {
            DigestStaleness::Unchanged => "Input unchanged",
            DigestStaleness::Changed => "Input changed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestGeneration {
    pub available: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestLineKind {
    Attention,
    Fact,
}

impl DigestLineKind {
    pub fn label(self) -> &'static str {
        match self {
            DigestLineKind::Attention => "Attention",
            DigestLineKind::Fact => "Fact",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestLine {
    pub kind: DigestLineKind,
    pub text: String,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestSuggestionKind {
    AnswerAsk,
    DeclineAsk,
    AckCompletion,
    ReadResult,
    CheckPull,
    OpenThread,
}

impl DigestSuggestionKind {
    pub fn label(self) -> &'static str {
        match self {
            DigestSuggestionKind::AnswerAsk => "Answer ask",
            DigestSuggestionKind::DeclineAsk => "Decline ask",
            DigestSuggestionKind::AckCompletion => "Acknowledge completion",
            DigestSuggestionKind::ReadResult => "Read result",
            DigestSuggestionKind::CheckPull => "Check pull",
            DigestSuggestionKind::OpenThread => "Open thread",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DigestSuggestionTarget {
    Ask(String),
    Dispatch(String),
    Pull(String),
    Thread(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestSuggestion {
    pub kind: DigestSuggestionKind,
    pub target: DigestSuggestionTarget,
    pub title: String,
    pub detail: Option<String>,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestModelCoverage {
    pub model: String,
    pub generated_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestPullCoverage {
    pub read: String,
    pub cached_rows: u64,
    pub unknown_refs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DigestDropped {
    pub lines: u64,
    pub suggestions: u64,
    pub unresolved_refs: u64,
    pub kinds: Vec<String>,
}

impl DigestDropped {
    pub fn any(&self) -> bool {
        self.lines > 0 || self.suggestions > 0 || self.unresolved_refs > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestCoverage {
    pub state_status: Option<String>,
    pub state_read_at: Option<String>,
    pub model: Option<DigestModelCoverage>,
    pub github_pulls: Option<DigestPullCoverage>,
    pub dropped: DigestDropped,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestRecord {
    pub digest_version: u64,
    pub bot: String,
    pub kind: String,
    pub scope: String,
    pub generated_at: String,
    pub input_at: String,
    pub input_fingerprint: String,
    pub regenerated: Option<bool>,
    pub lines: Vec<DigestLine>,
    pub suggestions: Vec<DigestSuggestion>,
    pub coverage: DigestCoverage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotDigestView {
    pub digest: Option<DigestRecord>,
    pub stale: Option<DigestStaleness>,
    pub generated: DigestGeneration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotDigestReadError {
    Unsupported,
    Refused { status: u16, message: String },
    Failed(String),
}

impl BotDigestReadError {
    pub fn message(&self) -> String {
        match self {
            BotDigestReadError::Unsupported => "Reading this bot's digest is unavailable on this daemon.".into(),
            BotDigestReadError::Refused { message, .. } | BotDigestReadError::Failed(message) => message.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotDigestGenerateOutcome {
    Empty,
    Stored { digest: Box<DigestRecord>, regenerated: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotDigestGenerateError {
    Unsupported,
    Refused { status: u16, message: String },
    Failed(String),
}

impl BotDigestGenerateError {
    pub fn message(&self) -> String {
        match self {
            BotDigestGenerateError::Unsupported => "Digest generation is unavailable on this daemon.".into(),
            BotDigestGenerateError::Refused { message, .. } | BotDigestGenerateError::Failed(message) => message.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestGenerationNotice {
    Generated,
    Unchanged,
    Empty,
}

impl DigestGenerationNotice {
    pub fn label(self) -> &'static str {
        match self {
            DigestGenerationNotice::Generated => "Digest updated.",
            DigestGenerationNotice::Unchanged => "Input unchanged; the stored digest was kept.",
            DigestGenerationNotice::Empty => "Nothing to summarize yet.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotDigestSlot {
    pub view: Option<Result<BotDigestView, BotDigestReadError>>,
    pub loading: bool,
    pub generating: bool,
    pub load_request: u64,
    pub generate_request: u64,
    pub generate_error: Option<String>,
    pub generate_notice: Option<DigestGenerationNotice>,
}

impl BotDigestSlot {
    pub fn view(&self) -> Option<&BotDigestView> {
        self.view.as_ref().and_then(|result| result.as_ref().ok())
    }

    pub fn read_error(&self) -> Option<&BotDigestReadError> {
        self.view.as_ref().and_then(|result| result.as_ref().err())
    }

    pub fn available(&self) -> bool {
        self.view().is_some_and(|view| view.generated.available)
    }
}

impl AskView {
    /// The thing an approval is about — the word after the colon in "Allow tool: bash" —
    /// so the record can say "Approved · bash" rather than "Approved · Allow tool: bash".
    pub fn subject(&self) -> &str {
        self.question
            .rsplit_once(": ")
            .map(|(_, tool)| tool)
            .filter(|tool| !tool.is_empty())
            .unwrap_or("this")
    }

    /// How the ask went, in the person's words when the answer carries a time: "Approved ·
    /// bash · 10:14", "Denied · 10:14", or a typed answer in quotes with its time. `None`
    /// while it is still open. When the wire has not said when (today's asks route carries
    /// no clock reading), the record stands without one rather than inventing it.
    ///
    /// A proposal is answered in the words the decision has, not the ask's: what became of
    /// the bot, never the verb the route was handed.
    pub fn resolution_line(&self) -> Option<String> {
        match &self.resolution {
            AskResolution::Open => None,
            AskResolution::Answered { answer, at } => {
                let when = self.when_suffix(at);
                if let Some(proposal) = &self.proposal {
                    return Some(format!("{}{when}", proposal.state.label()));
                }
                Some(match (self.approval, answer.as_str()) {
                    (true, answer) if answer.eq_ignore_ascii_case("Deny") => {
                        format!("Denied{when}")
                    }
                    (true, _) => format!("Approved · {}{when}", self.subject()),
                    (false, typed) => format!("“{typed}”{when}"),
                })
            }
            AskResolution::Declined { at } => {
                let when = self.when_suffix(at);
                if let Some(proposal) = &self.proposal {
                    return Some(format!("{}{when}", proposal.state.label()));
                }
                if self.approval {
                    Some(format!("Denied{when}"))
                } else {
                    Some(format!("Declined{when}"))
                }
            }
        }
    }

    fn when_suffix(&self, at: &str) -> String {
        if at.trim().is_empty() {
            return String::new();
        }
        format!(" · {}", crate::attention::short_time(at))
    }

    /// The full decision moment behind the short clock, when the wire carried an RFC3339
    /// stamp: the tooltip and accessible label for a decided card.
    pub fn decision_full(&self) -> Option<String> {
        let at = match &self.resolution {
            AskResolution::Open => return None,
            AskResolution::Answered { at, .. } | AskResolution::Declined { at } => at.as_str(),
        };
        crate::attention::full_time(at)
    }
}

/// A clock reading as the person says it: "10:14" out of the wire's ISO moment.
pub fn hhmm(iso: &str) -> String {
    let Some((_, time)) = iso.split_once('T') else {
        return iso.to_string();
    };
    time.chars().take(5).collect()
}

/// One thread a captain owns: its id, the line it is known by, what was said on it, and
/// where its turn stands with the engine.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadView {
    pub id: String,
    pub title: String,
    pub entries: Vec<EntryView>,
    pub live: LiveView,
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

/// A bot: the rail's row, and the page its name opens.
///
/// Every field is `GET /bots`'s — kind, charter, the newest catch-up — and none of it is
/// derived in the window. The rail's order is that route's order, and a bot with no thread is
/// an ordinary bot whose `thread` is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotView {
    pub id: String,
    pub name: String,
    pub kind: BotKind,
    /// The bot's one paragraph: what its page shows when it has said nothing yet.
    pub charter: String,
    /// The project this bot's thread runs in, when it runs in one.
    pub project: Option<String>,
    /// The thread this bot speaks in, when it has one.
    pub thread: Option<String>,
    /// What happened since the person was last here, as the daemon wrote it.
    pub catch_up: String,
    pub updated_at: String,
    pub avatar: Option<AvatarView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarView {
    pub at: String,
    pub bytes: Arc<[u8]>,
}

/// Which bot this is. The rail never draws this — the order says it — but a bot's own page
/// says it under the name, where the person is asking who they are about to talk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotKind {
    Root,
    Project,
    #[default]
    Specialist,
}

impl BotKind {
    pub fn parse(text: &str) -> BotKind {
        match text {
            "root" => BotKind::Root,
            "project" => BotKind::Project,
            _ => BotKind::Specialist,
        }
    }

    /// The kind as a bot's own page says it.
    pub fn label(self) -> &'static str {
        match self {
            BotKind::Root => "root bot",
            BotKind::Project => "project bot",
            BotKind::Specialist => "specialist bot",
        }
    }
}

/// A bot's catch-up as home's changed band carries it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotCatchUp {
    pub bot: String,
    pub name: String,
    pub kind: BotKind,
    pub catch_up: String,
    pub updated_at: String,
}

/// A bot Monkey proposes, carried by the ask that decides it. It is drawn in the ask's own
/// grammar — the name it would carry as the headline, the charter under it, the evidence
/// muted beneath — because it is the same thing to the person: something that needs a
/// decision. It is not a second list beside the asks: the ask is the proposal.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProposalView {
    /// The id the bot is created with when the person accepts.
    pub id: String,
    /// The ask that decides this proposal, so a proposal listed on its own still answers.
    pub ask: String,
    /// The bot whose conversation raised the proposal, as the wire names it; `None` when an
    /// older row carries none.
    pub bot: Option<String>,
    /// The RFC3339 moment the proposal was raised; empty when the row carries none.
    pub created_at: String,
    /// The name the draft proposes. It is the headline, never the ask's own title.
    pub name: String,
    /// The charter Monkey drafted, in full.
    pub charter: String,
    /// The durable rows behind it: one line each, never a count.
    pub evidence: Vec<CitationView>,
    pub state: ProposalState,
    /// The wire's own pattern key, kept for the record; the window draws nothing from it.
    pub pattern: String,
}

/// One durable row a proposal points at: what was said, the conversation it was said in, and
/// when.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CitationView {
    /// The words as they were written there.
    pub line: String,
    /// The thread's id on the wire. The window never prints it: it asks the thread list for
    /// the line the thread is known by.
    pub thread: String,
    /// The entry's clock as the person reads it, or empty when the wire said no time.
    pub at: String,
}

/// Where a proposal stands. Answered, it keeps its place and shows its record, in the same
/// muted line an answered ask leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProposalState {
    #[default]
    Open,
    Accepted,
    Dismissed,
}

impl ProposalState {
    /// What became of the proposal, in one word. A decline is a decision like any other:
    /// it reads in the same muted line, never in the error ink.
    pub fn label(self) -> &'static str {
        match self {
            ProposalState::Open => "Open",
            ProposalState::Accepted => "Accepted",
            ProposalState::Dismissed => "Declined",
        }
    }

    pub fn parse(text: &str) -> ProposalState {
        match text {
            "accepted" => ProposalState::Accepted,
            "dismissed" => ProposalState::Dismissed,
            _ => ProposalState::Open,
        }
    }
}

/// One plan sitting at its gate, as the changed band names it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlanGateView {
    pub project: String,
    pub plan: String,
    pub title: String,
    pub gate: String,
    pub bot: Option<String>,
    pub thread: Option<String>,
}

/// One conversation as home's threads band lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadBrief {
    pub id: String,
    pub bot: String,
    pub bot_kind: BotKind,
    pub project: Option<String>,
    pub status: TurnState,
    pub open_asks: usize,
    /// The last thing said, as the route gives it: the clock it was said and the words.
    pub last_at: String,
    pub last_text: String,
}

/// Home's three bands in the order `GET /home` gives them. The window draws this sequence and
/// invents none of it: needs longest-waiting first, changed newest first, threads grouped by
/// bot with the root bot's first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HomeView {
    pub root_bot: String,
    pub root_catch_up: String,
    pub root_updated: String,
    pub needs_asks: Vec<String>,
    /// The proposals the route lists beside the asks; an ask carrying a proposal is drawn once.
    pub proposals: Vec<ProposalView>,
    pub changed_bots: Vec<BotCatchUp>,
    /// The daemon's dispatch records in changed order, with their typed result and landing facts.
    pub changed_dispatches: Vec<ConversationDispatch>,
    pub changed_plans: Vec<PlanGateView>,
    pub threads: Vec<ThreadBrief>,
    pub projects: Vec<HomeProject>,
    pub suggestions: Vec<HomeSuggestion>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroundedBriefing {
    pub generated_at: String,
    pub active: Vec<ConversationDispatch>,
    pub completed: Vec<BriefingCompletion>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingCompletion {
    pub dispatch: ConversationDispatch,
    pub issue_title: Option<String>,
    pub evidence: Vec<BriefingEvidence>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingEvidence {
    pub label: String,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeProject {
    pub id: String,
    pub name: String,
    pub issues: Vec<HomeIssue>,
    /// The project's newest-first Done issues as `GET /home`'s `recently_completed[]` gives
    /// them: Done only, capped by the daemon, each with the completion stamp it carries.
    pub recently_completed: Vec<RecentlyCompletedIssue>,
}

/// One row of `GET /home`'s `projects[].recently_completed[]`: a Done issue with the
/// completion stamp the daemon sorted it by and its linked pull request URL. `assignee` is
/// read when the route carries it; none is invented when absent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecentlyCompletedIssue {
    pub id: String,
    pub title: String,
    pub status: String,
    pub completed_at: String,
    pub assignee: Option<String>,
    pub pull_request: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HomeIssue {
    pub id: String,
    pub project: String,
    pub qualified_id: String,
    pub title: String,
    pub status: String,
    pub assignee: Option<String>,
    pub dispatch_running: bool,
    pub pull_request: Option<String>,
    pub priority: Option<IssuePriority>,
    pub labels: Vec<String>,
}

impl HomeIssue {
    pub fn short_id(&self) -> String {
        short_issue_id(&self.id)
    }

    /// The canonical key for opening the issue detail from a Home row.
    pub fn qualified(&self) -> String {
        if !self.qualified_id.trim().is_empty() {
            return self.qualified_id.clone();
        }
        if !self.project.trim().is_empty() {
            return format!("{}/{}", self.project, self.id);
        }
        self.id.clone()
    }
}

/// One recently completed issue on Home's Landing list: a `done` issue the daemon's Home
/// payload carries, in the daemon's order, with the project that owns it and the linked pull
/// request or landed state the records carry. The window never sorts or re-derives
/// "recently completed"; the route's order is the order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletedIssue {
    pub id: String,
    pub title: String,
    /// The project's display name as `/home` gives it, else its id.
    pub project: String,
    /// The bot assigned to the issue: the route's `assignee` when it carries one, else the
    /// bot of a tied dispatch record, else none.
    pub assignee: Option<String>,
    /// The linked pull request URL: the issue's own link first, else the draft a tied
    /// dispatch record opened.
    pub pull_request: Option<String>,
    /// A settled dispatch tied to this issue applied its changes to the project tree.
    pub applied: bool,
}

impl CompletedIssue {
    pub fn short_id(&self) -> String {
        short_issue_id(&self.id)
    }
}

/// One linked pull request's status on Home's Landing list, read once through the PR pane's
/// `/pulls/get` and `/pulls/checks` routes and cached by URL. `loading` is true until the
/// answer lands; a refusal keeps the daemon's own words in the matching error.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HomePullStatus {
    pub url: String,
    pub overview: Option<PullOverviewView>,
    pub checks: Option<PullChecksView>,
    pub overview_error: Option<String>,
    pub checks_error: Option<String>,
    pub loading: bool,
}

impl HomePullStatus {
    /// The repository and number the overview names, as the PR pane prints them.
    pub fn repo_number(&self) -> Option<String> {
        let overview = self.overview.as_ref()?;
        Some(format!("{}#{}", overview.repo, overview.number))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeSuggestion {
    pub kind: String,
    pub project: String,
    pub issue: String,
    pub ask: String,
}

/// One work item in flight on Home, mirrored from a live route's `works[]`: the conversation
/// turn (`work` is `None`) or one dispatch (`work` is its id). The fields are the live
/// route's own, copied without invention, plus the thread and bot that own the row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HomeWork {
    pub thread: String,
    pub bot: String,
    pub project: Option<String>,
    pub entry: String,
    pub work: Option<String>,
    pub thinking: String,
    pub thinking_blocks: Vec<ThinkingBlockView>,
    pub text: String,
    pub tools: Vec<LiveToolView>,
    pub streaming: bool,
    pub settled: bool,
    pub steps: Option<u64>,
    pub last_tool: Option<String>,
    pub last_activity: Option<String>,
    pub dispatch: Option<ConversationDispatch>,
    pub started_at: Option<u64>,
}

impl HomeWork {
    /// The row's heartbeat: the work is moving and no terminal record has superseded it.
    pub fn running(&self) -> bool {
        self.streaming
            && !self.settled
            && !self.dispatch.as_ref().is_some_and(ConversationDispatch::terminal)
    }

    /// The live row in the shape the transcript's own row helpers read.
    pub fn live_row(&self) -> LiveWorkRow {
        LiveWorkRow {
            entry: self.entry.clone(),
            work: self.work.clone(),
            thinking: self.thinking.clone(),
            thinking_blocks: self.thinking_blocks.clone(),
            text: self.text.clone(),
            tools: self.tools.clone(),
            running: self.running(),
            dispatch: self.dispatch.clone(),
            steps: self.steps,
            last_tool: self.last_tool.clone(),
            last_activity: self.last_activity.clone(),
            started_at: self.started_at,
        }
    }
}
/// One row of home's changed band. Three shapes of news, one column, each carrying only what
/// differs.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangedRow {
    Bot(BotCatchUp),
    Dispatch(Box<ConversationDispatch>),
    Plan(PlanGateView),
}

/// A persistent agent, as the window draws it: its name and its threads, and the rollup the
/// `/live` route answers one poll with — the rail reads this and nothing else.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptainView {
    pub id: String,
    pub name: String,
    pub threads: Vec<ThreadView>,
    /// The per-captain rollup of `GET /projects/:id/live`: `waiting` when an open ask
    /// outranks everything, else `working` while any turn runs, else `idle`.
    pub turn: TurnState,
}

/// One reading of the project: who it is, its captains and their threads, the plan on file,
/// its issues, and the asks the engine has put to the person.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub project: Option<ProjectView>,
    /// The rail's rows, in the order `GET /bots` gives them: the root bot first, then a bot
    /// per project, then the specialists.
    pub bots: Vec<BotView>,
    /// Home's bands as `GET /home` sequences them.
    pub home: HomeView,
    /// What is running now, mirrored from the live routes' `works[]` for Home's threads.
    pub home_works: Vec<HomeWork>,
    /// Project ids and the names the person reads, so a bot's page can name its project.
    pub project_names: Vec<(String, String)>,
    pub captains: Vec<CaptainView>,
    pub plan: Option<PlanView>,
    pub issues: Vec<IssueView>,
    pub asks: Vec<AskView>,
    /// Every thread's unread reading as the daemon's thread lists, Home payload, thread reads
    /// and live rows carry it. A thread the map does not name reads as read.
    pub unread: std::collections::BTreeMap<String, crate::attention::Unread>,
}

/// A thread's line cut to a few whole words: a citation's source is a name, not a sentence.
/// The cut lands between words, so nothing ever reads as a different word than it was.
pub(crate) fn short_title(title: &str) -> String {
    const KEEP: usize = 26;
    let mut short = String::new();
    for word in title.split_whitespace() {
        let room = short.is_empty() || short.chars().count() + 1 + word.chars().count() <= KEEP;
        if !room {
            short.push('…');
            break;
        }
        if !short.is_empty() {
            short.push(' ');
        }
        short.push_str(word);
    }
    short
}

/// The page the window is on: what needs the person first, or a captain's conversation, or
/// one of the issues that captain filed. There is no page that lists issues, and none that
/// writes one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Home,
    Work,
    Triage,
    Settings,
    Thread,
    Issue(String),
    /// The mark's own page: the lockup the empty state draws, and the plate every size and
    /// both surfaces are proven on. Nothing a person reaches by clicking.
    Mark,
    /// The global pull request list, full width beside the rail.
    Pulls,
    /// One bot's own page: its conversation when it has one, its charter when it has not.
    Bot(String),
    BotInbox(String),
}

/// One thing the palette can do. The window's own places come first, as a group, and the
/// captains follow in the order they arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    Settings,
    ToggleRail,
    TogglePlan,
    Home,
    Pulls,
    Talk(String),
    Issues(String),
    FileIssue(String),
    Dispatch(String),
}

/// One row of the palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteCommand {
    pub action: PaletteAction,
    pub label: String,
}

impl PaletteCommand {
    /// A captain, rather than one of the window's own places.
    pub fn is_talk(&self) -> bool {
        matches!(self.action, PaletteAction::Talk(_))
    }

    /// One of the two prefilled actions: file an issue, or start a dispatch.
    pub fn is_action(&self) -> bool {
        matches!(self.action, PaletteAction::FileIssue(_) | PaletteAction::Dispatch(_))
    }

    /// The quiet section the row belongs under in the palette: the window's own places,
    /// the bots, then each project's navigation and actions.
    pub fn group(&self) -> &'static str {
        match &self.action {
            PaletteAction::Settings
            | PaletteAction::ToggleRail
            | PaletteAction::TogglePlan
            | PaletteAction::Home
            | PaletteAction::Pulls => "Commands",
            PaletteAction::Talk(_) => "Bots",
            PaletteAction::Issues(_) | PaletteAction::FileIssue(_) | PaletteAction::Dispatch(_) => "Projects",
        }
    }

    /// What choosing the row does, in the quiet second column. Every word names behavior the
    /// window already has; nothing here is a preview of a command that does not exist.
    pub fn description(&self) -> &'static str {
        match &self.action {
            PaletteAction::Settings => "Choose the engine and review setup",
            PaletteAction::ToggleRail => "Show or hide the bots sidebar",
            PaletteAction::TogglePlan => "Show or hide the plan sidebar",
            PaletteAction::Home => "See what needs you and what is running",
            PaletteAction::Pulls => "Browse open pull requests across projects",
            PaletteAction::Talk(_) => "Open conversation",
            PaletteAction::Issues(_) => "Browse issues in this project",
            PaletteAction::FileIssue(_) => "Draft a new issue with this bot",
            PaletteAction::Dispatch(_) => "Send a dispatch to this bot",
        }
    }
}

/// Whether the two sidebars are open, so a toggle says what it will do.
#[derive(Debug, Clone, Copy)]
pub struct Places {
    pub rail_open: bool,
    pub plan_open: bool,
}

impl Places {
    /// The bots toggle's words. The palette and the title bar read this one label, so the
    /// bar never says a different thing than the command it stands beside.
    pub fn rail_label(&self) -> String {
        if self.rail_open {
            "Close bots sidebar".to_string()
        } else {
            "Open bots sidebar".to_string()
        }
    }

    /// The plan toggle's words, from the same source as the bots toggle.
    pub fn plan_label(&self) -> String {
        if self.plan_open {
            "Close plan sidebar".to_string()
        } else {
            "Open plan sidebar".to_string()
        }
    }
}

/// The palette's commands: the window's places, then a captain each in arrival order, then
/// each project's navigation and the two prefilled actions.
pub fn commands(
    captains: &[CaptainView],
    projects: &[(String, String)],
    places: Places,
) -> Vec<PaletteCommand> {
    let mut commands = vec![
        PaletteCommand {
            action: PaletteAction::Settings,
            label: "Settings".to_string(),
        },
        PaletteCommand {
            action: PaletteAction::ToggleRail,
            label: places.rail_label(),
        },
        PaletteCommand {
            action: PaletteAction::Home,
            label: "Home".to_string(),
        },
        PaletteCommand {
            action: PaletteAction::Pulls,
            label: "Pull requests".to_string(),
        },
    ];
    commands.extend(captains.iter().map(|captain| PaletteCommand {
        action: PaletteAction::Talk(captain.id.clone()),
        label: format!("Talk to {}", captain.name),
    }));
    commands.extend(projects.iter().map(|(id, name)| PaletteCommand {
        action: PaletteAction::Issues(id.clone()),
        label: format!("Issues in {name}"),
    }));
    commands.extend(projects.iter().map(|(id, name)| PaletteCommand {
        action: PaletteAction::FileIssue(id.clone()),
        label: format!("File issue in {name}"),
    }));
    commands.extend(projects.iter().map(|(id, name)| PaletteCommand {
        action: PaletteAction::Dispatch(id.clone()),
        label: format!("Dispatch in {name}"),
    }));
    commands
}

/// The commands whose label holds what was typed, in palette order. A command that is not
/// matched is not in the list.
pub fn matching(
    query: &str,
    captains: &[CaptainView],
    projects: &[(String, String)],
    places: Places,
) -> Vec<PaletteCommand> {
    let query = query.trim().to_lowercase();
    commands(captains, projects, places)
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
    pub fn items(
        &self,
        captains: &[CaptainView],
        projects: &[(String, String)],
        places: Places,
    ) -> Vec<PaletteCommand> {
        matching(&self.query.text, captains, projects, places)
    }
}

/// The bot the composer is addressing, with the conversation and project it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerTarget {
    pub bot: String,
    pub name: String,
    pub thread: Option<String>,
    pub project: Option<String>,
}

/// Which optional enrichment picker inside the modal's quiet disclosure is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposePicker {
    Assignee,
    Dispatch,
    Thread,
}

/// The four editable issue properties a popover changes (and the compose modal's chips).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    Status,
    Priority,
    Assignee,
    Labels,
}

impl PropertyKind {
    pub const ALL: [PropertyKind; 4] = [
        PropertyKind::Status,
        PropertyKind::Priority,
        PropertyKind::Assignee,
        PropertyKind::Labels,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PropertyKind::Status => "Status",
            PropertyKind::Priority => "Priority",
            PropertyKind::Assignee => "Assignee",
            PropertyKind::Labels => "Labels",
        }
    }

    /// The tooltip's verb: what choosing the chip does.
    pub fn action(self) -> &'static str {
        match self {
            PropertyKind::Status => "Change status",
            PropertyKind::Priority => "Change priority",
            PropertyKind::Assignee => "Change assignee",
            PropertyKind::Labels => "Change labels",
        }
    }
}

/// What a property popover edits: one open issue's detail, or the new-issue modal's draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyTarget {
    Issue(String),
    Compose,
}

/// The one popover open over the window, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPopover {
    pub target: PropertyTarget,
    pub kind: PropertyKind,
}

/// Whether the detail's "+" add-property menu is open; the menu lists only the four
/// wire-backed properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAddProperty {
    pub target: PropertyTarget,
}

/// The issue compose modal: prefilled from the conversation that asked for it, with the
/// property chips in the open (status default Todo, priority, labels, assignee) and the
/// optional pull request, dispatch and thread pickers in one quiet "More fields" disclosure.
#[derive(Debug, Clone, PartialEq)]
pub struct IssueCompose {
    pub project: String,
    pub bot: Option<String>,
    pub title: TextEdit,
    pub body: TextEdit,
    pub status: Status,
    pub priority: Option<IssuePriority>,
    pub labels: Vec<String>,
    pub label_input: TextEdit,
    pub assignee: Option<String>,
    pub pull_request: TextEdit,
    pub dispatch: Option<String>,
    pub thread: Option<String>,
    pub details_open: bool,
    pub picker: Option<ComposePicker>,
    pub create_more: bool,
    pub escape_armed: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl IssueCompose {
    /// How many fields the "More fields" disclosure hides and the person has set.
    pub fn optional_count(&self) -> usize {
        [
            !self.pull_request.text.trim().is_empty(),
            self.dispatch.is_some(),
            self.thread.is_some(),
        ]
        .into_iter()
        .filter(|set| *set)
        .count()
    }

    /// Whether closing now would lose something the person typed or chose.
    pub fn has_content(&self) -> bool {
        !self.title.text.trim().is_empty()
            || !self.body.text.trim().is_empty()
            || self.status != Status::Todo
            || self.priority.is_some()
            || !self.labels.is_empty()
            || !self.label_input.text.trim().is_empty()
            || self.assignee.is_some()
            || !self.pull_request.text.trim().is_empty()
            || self.dispatch.is_some()
            || self.thread.is_some()
    }
}

/// Labels typed as a comma-separated list: trimmed, blanks dropped, duplicates dropped,
/// first-seen order kept — the same shape the daemon stores.
pub fn parse_labels(text: &str) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for part in text.split(',') {
        let label = part.trim();
        if label.is_empty() || labels.iter().any(|known| known == label) {
            continue;
        }
        labels.push(label.to_string());
    }
    labels
}

/// Whether a typed string is a GitHub pull request URL the daemon's parser will accept:
/// `https://github.com/<owner>/<repo>/pull/<number>`, a query or fragment tolerated (the
/// daemon strips it) and a trailing slash tolerated too.
pub fn valid_pull_url(text: &str) -> bool {
    let value = text.trim();
    let without_query = value.split(['?', '#']).next().unwrap_or(value);
    let trimmed = without_query.trim_end_matches('/');
    let Some(rest) = trimmed.strip_prefix("https://github.com/") else {
        return false;
    };
    let mut parts = rest.split('/');
    let valid_name = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    };
    let Some(owner) = parts.next().filter(|part| valid_name(part)) else {
        return false;
    };
    let Some(repo) = parts.next().filter(|part| valid_name(part)) else {
        return false;
    };
    let _ = (owner, repo);
    if parts.next() != Some("pull") {
        return false;
    }
    let Some(number) = parts.next() else {
        return false;
    };
    if number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    if number.parse::<u64>().ok().is_none_or(|number| number == 0) {
        return false;
    }
    parts.next().is_none()
}

/// The one quiet suggestion list for slash commands: exactly these two verbs, filtered as
/// the command word is typed.
pub const SLASH_COMMANDS: [(&str, &str); 2] = [
    ("/dispatch", "send a dispatch to this bot"),
    ("/issue", "file an issue with this bot"),
];

/// The slash suggestions for the current draft. Only a draft that starts with a command
/// word and has not yet moved on to its arguments offers a list; anything else is literal.
pub fn slash_suggestions(text: &str) -> Vec<(&'static str, &'static str)> {
    let trimmed = text.trim_start();
    let Some(token) = trimmed.split_whitespace().next() else {
        return Vec::new();
    };
    if !token.starts_with('/') || trimmed.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let typed = token.to_lowercase();
    SLASH_COMMANDS
        .into_iter()
        .filter(|(name, _)| name.starts_with(&typed))
        .collect()
}

/// One bot a mention can address. The window only offers names from the bots read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionSuggestion {
    pub id: String,
    pub name: String,
    /// The bot's kind and project as the bot read carries them, when that read was the source.
    pub detail: Option<String>,
}

/// The fragment after an active `@`, when the person is still typing that mention: the last
/// `@` at the start of the text or after whitespace, with no whitespace after it.
pub fn active_mention(text: &str) -> Option<&str> {
    let at = text.rfind('@')?;
    if at > 0 && !text[..at].chars().last().is_some_and(char::is_whitespace) {
        return None;
    }
    let fragment = &text[at + 1..];
    (!fragment.chars().any(char::is_whitespace)).then_some(fragment)
}

/// Replaces the active mention fragment with `@name`, leaving the rest of the draft as it was.
pub fn insert_mention(text: &str, name: &str) -> String {
    let Some(at) = text.rfind('@') else {
        return format!("{text}@{name} ");
    };
    let before = &text[..at];
    format!("{before}@{name} ")
}

/// One row of the composer's suggestion list: a slash verb or a bot mention. Both kinds share
/// one keyboard highlight so the arrows move a single selection through the visible rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerSuggestion {
    Slash { name: &'static str, hint: &'static str },
    Mention { id: String, name: String, detail: Option<String> },
}

impl ComposerSuggestion {
    /// The element key the row draws under and `aria-activedescendant` names.
    pub fn key(&self, index: usize) -> String {
        match self {
            ComposerSuggestion::Slash { .. } => format!("slash-suggestion-{index}"),
            ComposerSuggestion::Mention { .. } => format!("mention-suggestion-{index}"),
        }
    }

    /// The row's readable name for assistive technology.
    pub fn label(&self) -> String {
        match self {
            ComposerSuggestion::Slash { name, hint } => format!("{name} — {hint}"),
            ComposerSuggestion::Mention { name, detail, .. } => match detail {
                Some(detail) => format!("Mention {name} — {detail}"),
                None => format!("Mention {name}"),
            },
        }
    }
}

/// Moves a highlighted row by `step` through `count` lines, skipping non-selectable lines
/// (group headers, separators) and stopping at the first and last selectable row. The window
/// clamps rather than wraps: the palette already clamped, and Rune's directional focus stays
/// put at an edge.
pub fn step_selectable(
    current: usize,
    count: usize,
    step: isize,
    selectable: impl Fn(usize) -> bool,
) -> usize {
    let rows: Vec<usize> = (0..count).filter(|&index| selectable(index)).collect();
    if rows.is_empty() {
        return 0;
    }
    if step == 0 {
        return rows
            .iter()
            .copied()
            .find(|&index| index >= current)
            .unwrap_or(rows[rows.len() - 1]);
    }
    if let Some(at) = rows.iter().position(|&index| index == current) {
        let next = if step > 0 {
            (at + step as usize).min(rows.len() - 1)
        } else {
            at.saturating_sub((-step) as usize)
        };
        return rows[next];
    }
    if step > 0 {
        rows.iter()
            .copied()
            .find(|&index| index > current)
            .unwrap_or(rows[rows.len() - 1])
    } else {
        rows.iter()
            .rev()
            .copied()
            .find(|&index| index < current)
            .unwrap_or(rows[0])
    }
}

/// Everything the window needs from the daemon.
pub trait Backend: Send + Sync {
    fn setup_bootstrap(&self) -> Result<(serde_json::Value, serde_json::Value), crate::onboarding::Failure> {
        Err(crate::onboarding::Failure { field: None, reason: "connection".into() })
    }
    fn setup_restart(&self) -> Result<serde_json::Value, crate::onboarding::Failure> {
        Err(crate::onboarding::Failure { field: None, reason: "connection".into() })
    }
    fn setup_action(&self, _action: &crate::onboarding::Action) -> Result<serde_json::Value, crate::onboarding::Failure> {
        Err(crate::onboarding::Failure { field: None, reason: "connection".into() })
    }
    /// `GET /doctor`: the daemon's read-only health pass for the window's health surface.
    fn doctor(&self) -> Result<serde_json::Value, String> {
        Err("Could not reach the local daemon. Check that it is running and try again.".into())
    }
    /// `GET /config/route`: the read-only route view and its one quota reading.
    fn route_view(&self) -> Result<serde_json::Value, String> {
        Err("Could not reach the local daemon. Check that it is running and try again.".into())
    }
    fn snapshot(&self) -> Result<Snapshot, String>;
    /// The cheap half of a poll: `GET /live`, plus the asks when their count moved. One
    /// request while a turn streams, so the window can read quickly without a full project
    /// read every tick.
    fn poll_live(&self, fetch_asks: bool) -> Result<LiveReply, String>;
    fn send(&self, text: &str) -> Result<(), String>;
    fn send_to_bot(&self, _bot: &str, _thread: Option<&str>, text: &str) -> Result<(), String> {
        self.send(text)
    }
    /// `POST /projects/{project}/threads/{thread}/messages` with the full body: text,
    /// attachments and reply target. A backend that only knows plain text keeps working
    /// through `send`.
    fn send_message(&self, message: &OutgoingMessage) -> Result<(), String> {
        if message.attachments.is_empty() && message.reply_to.is_none() {
            self.send(&message.text)
        } else {
            Err("This daemon link cannot send attachments or replies.".into())
        }
    }
    /// `POST /bots/{bot}/threads/{thread}/messages` with the full body.
    fn send_message_to_bot(
        &self,
        bot: &str,
        thread: Option<&str>,
        message: &OutgoingMessage,
    ) -> Result<(), String> {
        if message.attachments.is_empty() && message.reply_to.is_none() {
            self.send_to_bot(bot, thread, &message.text)
        } else {
            Err("This daemon link cannot send attachments or replies.".into())
        }
    }
    fn create_project(&self, _repo: Option<&str>, _folder: Option<&str>) -> Result<String, String> {
        Err("Adding a project is unavailable".into())
    }
    /// `POST /dispatches`: one piece of background work for a bot in a project.
    fn dispatch(
        &self,
        _bot: &str,
        _project: &str,
        _instruction: &str,
        _thread: Option<&str>,
    ) -> Result<(), String> {
        Err("Dispatching is unavailable".into())
    }
    fn retry_dispatch_fresh(&self, _dispatch: &ConversationDispatch) -> Result<(), String> {
        Err("Retrying is unavailable".into())
    }
    /// `POST /projects/:id/issues`: file an issue through the project's route.
    fn file_issue(
        &self,
        _project: &str,
        _bot: Option<&str>,
        _fields: &IssueCreate,
    ) -> Result<IssueView, String> {
        Err("Filing an issue is unavailable".into())
    }
    /// `GET /issues/{project}/{issue}`: the full issue payload with its linked chips.
    fn issue_detail(&self, _project: &str, _issue: &str) -> Result<IssueView, String> {
        Err("Reading an issue is unavailable".into())
    }
    /// `POST /issues/{project}/{issue}/status`: move one issue's status.
    fn set_issue_status(&self, _project: &str, _issue: &str, _status: &str) -> Result<(), String>;
    /// `POST /issues/{project}/{issue}/edit`: partial edit; absent fields are left alone.
    fn edit_issue(
        &self,
        _project: &str,
        _issue: &str,
        _changes: &IssueChanges,
    ) -> Result<IssueView, String> {
        Err("Editing an issue is unavailable".into())
    }
    /// `POST /issues/{project}/{issue}/comments`: append a bot comment.
    fn comment_issue(
        &self,
        _project: &str,
        _issue: &str,
        _bot: &str,
        _body: &str,
    ) -> Result<IssueView, String> {
        Err("Commenting on an issue is unavailable".into())
    }
    /// `POST /issues/{project}/{issue}/pull`: link a pull request URL onto the issue.
    fn link_issue_pull(
        &self,
        _project: &str,
        _issue: &str,
        _url: &str,
    ) -> Result<IssueView, String> {
        Err("Linking a pull request is unavailable".into())
    }
    /// `POST /issues/{project}/{issue}/assign`: assign one issue to a bot.
    fn assign_issue(
        &self,
        _project: &str,
        _issue: &str,
        _bot: &str,
    ) -> Result<IssueView, String> {
        Err("Assigning an issue is unavailable".into())
    }
    /// Answers one ask the engine put to the person — its chosen answer, or a decline.
    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String>;
    fn bot_inbox(&self, _bot: &str) -> Result<BotInboxView, String> {
        Err("Reading this bot's inbox is unavailable".into())
    }
    fn wait_bot_inbox(
        &self,
        _bot: &str,
        _since: Option<&str>,
        _timeout_ms: u64,
    ) -> Result<BotInboxWait, BotInboxWaitError> {
        Err(BotInboxWaitError::Unsupported)
    }
    fn briefing(&self) -> Result<GroundedBriefing, String> {
        Err("Reading the briefing is unavailable".into())
    }
    fn acknowledge_completion(&self, _bot: &str, _dispatch: &str, _revision: u64) -> Result<(), String> {
        Err("Acknowledging this completion is unavailable".into())
    }
    fn bot_digest(&self, _bot: &str) -> Result<BotDigestView, BotDigestReadError> {
        Err(BotDigestReadError::Unsupported)
    }
    fn generate_bot_digest(&self, _bot: &str) -> Result<BotDigestGenerateOutcome, BotDigestGenerateError> {
        Err(BotDigestGenerateError::Unsupported)
    }
    /// `POST /bots/{bot}/threads/{thread}/seen`: marks the thread seen through `entry` (or
    /// through the latest entry when none is named) and answers with the daemon's cursor and
    /// unread state.
    fn mark_thread_seen(
        &self,
        _bot: &str,
        _thread: &str,
        _entry: Option<&str>,
    ) -> Result<crate::attention::SeenReply, String> {
        Err("marking a thread seen is unavailable".into())
    }
    /// One tool call's whole output, while its turn is live. A call whose turn has settled
    /// answers [`ToolOutput::Settled`]: the store holds it, and the transcript is the place.
    fn tool_output(&self, call: &str) -> Result<ToolOutput, String>;
    fn bot_tool_output(&self, _bot: &str, _thread: &str, call: &str) -> Result<ToolOutput, String> {
        self.tool_output(call)
    }
    fn generate_avatar(&self, _bot: &str) -> Result<(), String> {
        Err("Avatar generation is unavailable".into())
    }
    /// Whether a dispatch may still be being filed, so the poll keeps the streaming cadence
    /// for a moment after a settle rather than waiting for the quiet tick.
    fn awaiting_dispatch(&self) -> bool {
        false
    }
    /// `POST /dispatches/:id/apply` with no body. The answer is the dispatch, or the
    /// daemon's refusal. It does not poll, and it does not open a draft.
    fn apply_dispatch(&self, id: &str) -> Result<ConversationDispatch, LandingRefusal> {
        Err(LandingRefusal {
            status: 0,
            error: format!("apply is unavailable for {id}"),
        })
    }
    /// `POST /dispatches/:id/pull` with no body. Independent of apply.
    fn open_dispatch_draft(&self, id: &str) -> Result<ConversationDispatch, LandingRefusal> {
        Err(LandingRefusal {
            status: 0,
            error: format!("a draft is unavailable for {id}"),
        })
    }
    /// `GET /dispatches/:id/files`: the paths a dispatch's branch changed, typed. Read-only.
    fn dispatch_files(&self, id: &str) -> Result<crate::dispatch_diff::DispatchFiles, String> {
        Err(format!("the changed-files route is unavailable for {id}"))
    }
    /// `GET /dispatches/:id/diff`: the branch's unified patch and truncation flag. Read-only.
    fn dispatch_diff(&self, id: &str) -> Result<crate::dispatch_diff::DispatchDiff, String> {
        Err(format!("the diff route is unavailable for {id}"))
    }
    /// `GET /dispatches/:id/evidence/:index/raw`: one captured artifact's bytes. Read-only;
    /// the window asks by array index and never reads the item's path itself.
    fn dispatch_evidence_raw(&self, id: &str, index: usize) -> Result<std::sync::Arc<[u8]>, String> {
        Err(format!("the evidence route is unavailable for {id} at {index}"))
    }
    /// `GET /pulls`, optionally scoped to one project and asking for recently closed rows.
    /// Read-only: the window asks on open and on Refresh, never on a timer.
    fn pull_list(
        &self,
        _project: Option<&str>,
        _state: Option<&str>,
    ) -> Result<PullListView, String> {
        Err("listing pull requests is unavailable".into())
    }
    /// `POST /pulls/get` with the pull request URL the window was handed.
    fn pull_overview(&self, _url: &str) -> Result<PullOverviewView, String> {
        Err("pull request reading is unavailable".into())
    }
    /// `POST /pulls/checks` with the same URL.
    fn pull_checks(&self, _url: &str) -> Result<PullChecksView, String> {
        Err("pull request checks are unavailable".into())
    }
    /// `POST /pulls/comments` with the same URL.
    fn pull_comments(&self, _url: &str) -> Result<PullCommentsView, String> {
        Err("pull request comments are unavailable".into())
    }
    /// `POST /pulls/comment`. The daemon's refusal is returned in its own words.
    fn post_pull_comment(&self, _url: &str, _body: &str) -> Result<(), String> {
        Err("commenting on a pull request is unavailable".into())
    }
    /// `POST /pulls/edit`. Edits only the title and/or body the person changed.
    fn edit_pull(
        &self,
        _url: &str,
        _title: Option<&str>,
        _body: Option<&str>,
    ) -> Result<PullOverviewView, String> {
        Err("editing a pull request is unavailable".into())
    }
}

/// What the tool route says: the output in full, or that the turn has settled and the store
/// carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOutput {
    Lines(Vec<String>),
    Settled,
}

/// A dispatch's daemon state in the window's one word for it: the same wording the
/// conversation's dispatch row uses.
fn dispatch_state_word(state: &str) -> &str {
    match state {
        "queued" => "waiting",
        "running" => "working",
        other => other,
    }
}

/// The more pressing of two daemon-named turn states: Waiting outranks Working, which
/// outranks Idle, the same order the live rollup folds with.
fn worse_turn(a: TurnState, b: TurnState) -> TurnState {
    fn rank(turn: TurnState) -> u8 {
        match turn {
            TurnState::Idle => 0,
            TurnState::Working => 1,
            TurnState::Waiting => 2,
        }
    }
    if rank(b) > rank(a) { b } else { a }
}

impl Snapshot {
    /// Applies one live reading: per thread the daemon's status and what it is writing, per
    /// captain the rollup the rail draws, and the ask list when the poll carried one. True
    /// when anything the window draws changed.
    pub fn apply_live(&mut self, live: &LiveReply) -> bool {
        let before = self.clone();
        for reading in &live.threads {
            if let Some(unread) = reading.unread {
                self.unread
                    .insert(reading.thread.clone(), unread.normalized());
            }
            for thread in self
                .captains
                .iter_mut()
                .flat_map(|captain| captain.threads.iter_mut())
                .filter(|thread| thread.id == reading.thread)
            {
                thread.live.state = reading.status;
                thread.live.entry = if reading.entry.is_empty() {
                    thread.live.entry.clone()
                } else {
                    reading.entry.clone()
                };
                thread.live.streaming = reading.streaming;
                thread.live.settled = reading.settled;
                thread.live.started_at = reading.started_at;
                thread.live.text = reading.text.clone();
                thread.live.thinking = reading.thinking.clone();
                thread.live.thinking_blocks = reading.thinking_blocks.clone();
                thread.live.tools = reading.tools.clone();
                thread.live.context_percent = reading.context_percent;
                thread.live.queued = reading.queued;
                thread.live.works = reading.works.clone();
                if let Some(dispatches) = &reading.dispatches {
                    thread.live.dispatches = dispatches.iter()
                        .map(|dispatch| (dispatch.id.clone(), dispatch.clone())).collect();
                }
            }
        }
        for (captain_id, status) in &live.captains {
            if let Some(captain) = self
                .captains
                .iter_mut()
                .find(|captain| captain.id == *captain_id)
            {
                captain.turn = *status;
            }
        }
        if let Some(asks) = &live.asks {
            self.take_asks(asks.clone());
        }
        for reading in &live.threads {
            self.apply_home_works(reading);
        }
        *self != before
    }

    /// Mirrors one thread's `works[]` onto Home. The thread's previous rows are replaced
    /// wholesale so a settled or dropped work cannot linger; works the daemon marked settled,
    /// and dispatch works whose record is already terminal, are not drawn as running.
    fn apply_home_works(&mut self, reading: &ThreadLive) {
        let owner = self
            .home
            .threads
            .iter()
            .find(|brief| brief.id == reading.thread)
            .map(|brief| (brief.bot.clone(), brief.project.clone()))
            .or_else(|| {
                self.captains
                    .iter()
                    .find(|captain| captain.threads.iter().any(|thread| thread.id == reading.thread))
                    .map(|captain| {
                        (
                            captain.id.clone(),
                            self.bots
                                .iter()
                                .find(|bot| bot.id == captain.id)
                                .and_then(|bot| bot.project.clone()),
                        )
                    })
            })
            .or_else(|| {
                reading.works.iter().find_map(|work| {
                    let id = work.work.as_ref()?;
                    let dispatch = reading.dispatches.as_ref()?.iter().find(|dispatch| &dispatch.id == id)?;
                    Some((
                        dispatch.bot.clone(),
                        (!dispatch.project.is_empty()).then(|| dispatch.project.clone()),
                    ))
                })
            });
        let Some((bot, project)) = owner else { return };
        let mut rows: Vec<HomeWork> = Vec::new();
        if !reading.works.is_empty() {
            for work in &reading.works {
                if work.settled {
                    continue;
                }
                if let Some(id) = &work.work
                    && self
                        .home
                        .changed_dispatches
                        .iter()
                        .any(|dispatch| &dispatch.id == id && dispatch.terminal())
                {
                    continue;
                }
                let dispatch = work.work.as_ref().and_then(|id| {
                    reading
                        .dispatches
                        .as_ref()
                        .and_then(|list| list.iter().find(|dispatch| &dispatch.id == id).cloned())
                        .or_else(|| {
                            self.home
                                .changed_dispatches
                                .iter()
                                .find(|dispatch| &dispatch.id == id)
                                .cloned()
                        })
                });
                rows.push(HomeWork {
                    thread: reading.thread.clone(),
                    bot: bot.clone(),
                    project: project.clone(),
                    entry: work.entry.clone(),
                    work: work.work.clone(),
                    thinking: work.thinking.clone(),
                    thinking_blocks: work.thinking_blocks.clone(),
                    text: work.text.clone(),
                    tools: work.tools.clone(),
                    streaming: work.streaming,
                    settled: work.settled,
                    steps: work.steps,
                    last_tool: work.last_tool.clone(),
                    last_activity: work.last_activity.clone(),
                    dispatch,
                    started_at: work.started_at,
                });
            }
        } else if reading.streaming
            && (!reading.text.trim().is_empty()
                || !reading.thinking.trim().is_empty()
                || !reading.tools.is_empty())
        {
            rows.push(HomeWork {
                thread: reading.thread.clone(),
                bot,
                project,
                entry: reading.entry.clone(),
                thinking: reading.thinking.clone(),
                thinking_blocks: reading.thinking_blocks.clone(),
                text: reading.text.clone(),
                tools: reading.tools.clone(),
                streaming: reading.streaming,
                settled: reading.settled,
                started_at: reading.started_at,
                ..HomeWork::default()
            });
        }
        self.home_works.retain(|work| work.thread != reading.thread);
        self.home_works.extend(rows);
    }

    /// Takes one ask read as the list of what the routes carry. A decision the window has
    /// already recorded is the person's own memory: a route that has stopped listing an
    /// answered ask does not erase the row it was answered on. The open rows are always the
    /// route's, so an ask the daemon has reopened is never held shut by the window.
    pub fn take_asks(&mut self, asks: Vec<AskView>) {
        let mut kept = asks;
        for held in &self.asks {
            if held.resolution != AskResolution::Open
                && !kept.iter().any(|known| known.id == held.id)
            {
                kept.push(held.clone());
            }
        }
        self.asks = kept;
    }
}

enum Command {
    Send {
        message: OutgoingMessage,
        restore: SentDraft,
    },
    CreateProject(Option<String>, Option<String>),
    SendToBot {
        bot: String,
        thread: Option<String>,
        message: OutgoingMessage,
        restore: SentDraft,
    },
    Dispatch {
        bot: String,
        project: String,
        instruction: String,
        thread: Option<String>,
        restore: (String, String),
    },
    RetryDispatch(Box<ConversationDispatch>),
    FileIssue {
        project: String,
        bot: Option<String>,
        fields: IssueCreate,
        restore: Option<(String, String)>,
    },
    Refresh,
    SetStatus {
        project: String,
        issue: String,
        status: String,
    },
    LoadIssueDetail {
        project: String,
        issue: String,
        key: String,
    },
    /// `POST /issues/{project}/{issue}/edit`: only the changed key travels, and the
    /// route's issue is the answer.
    EditIssue {
        target: PropertyTarget,
        project: String,
        issue: String,
        changes: IssueChanges,
        clear_label_input: bool,
    },
    /// `POST /issues/{project}/{issue}/comments`: a bot's comment, answered with the issue.
    CommentIssue {
        key: String,
        project: String,
        issue: String,
        bot: String,
        body: String,
    },
    AnswerAsk(String, Option<String>, bool),
    LoadBriefing(u64),
    /// Read one bot's raw inbox once, beside the page's watch loop, for digest actions
    /// offered on Home when that bot's inbox was not opened in the window.
    LoadBotInbox { bot: String, generation: u64 },
    LoadBotDigest { bot: String, generation: u64 },
    GenerateBotDigest { bot: String, generation: u64 },
    AcknowledgeCompletion { bot: String, dispatch: String, revision: u64 },
    /// Marks one thread seen through the entry the window displayed, for the revision named
    /// by `signature`; the answer replaces the optimistic clear with the daemon's numbers.
    Seen {
        bot: String,
        thread: String,
        entry: Option<String>,
        signature: String,
    },
    ToolOutput(String),
    BotToolOutput(String, String, String),
    GenerateAvatar(String),
    /// Apply or open a draft. The answer is the dispatch, so this does not refresh.
    Land(String, LandingKind),
    /// Read a dispatch's changed files and diff once, off the poll thread.
    ReadDispatchDiff { id: String, requested: String },
    /// Read one captured evidence artifact's raw bytes by index, once, off the poll thread.
    EvidenceRaw { id: String, index: usize },
    LoadPull(String),
    /// Read the global pull request list once for the given scope and state filter.
    LoadPulls {
        project: Option<String>,
        state: Option<String>,
    },
    /// Read one linked pull request's status for Home's Landing list: overview and checks
    /// only, once per URL, never the comments and never on a timer.
    LoadHomePull(String),
    PostPullComment(String, String),
    EditPull(String, Option<String>, Option<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Snapshot(Box<Snapshot>),
    AskAnswered(String),
    BotInboxLoaded { bot: String, generation: u64, result: Result<BotInboxView, String> },
    BriefingLoaded { generation: u64, result: Result<GroundedBriefing, String> },
    BotDigestLoaded { bot: String, generation: u64, result: Result<BotDigestView, BotDigestReadError> },
    BotDigestGenerated { bot: String, generation: u64, result: Result<BotDigestGenerateOutcome, BotDigestGenerateError> },
    CompletionAcknowledged { bot: String, dispatch: String, revision: u64, result: Result<(), String> },
    /// What the daemon said no to: an answer, a send or a status of the person's — which the
    /// window keeps until they dismiss it or act again — or a read, which the next read that
    /// works clears. `ask` names the ask whose answer was refused, when one was.
    Failed {
        error: String,
        of_command: bool,
        ask: Option<String>,
    },
    /// A message the daemon refused: the full draft — its words, its pending files and its
    /// reply target — comes back exactly as it was typed, storing nothing.
    SendFailed {
        error: String,
        restore: SentDraft,
    },
    /// The answer to one tool call's output request, by the call it was asked for.
    ToolOutput(String, ToolOutput),
    /// The daemon's answer to one seen mark: its cursor and the authoritative unread state,
    /// or the reason the mark did not land (the badge then returns to what the daemon says).
    Seen {
        thread: String,
        signature: String,
        result: Result<crate::attention::SeenReply, String>,
    },
    /// A slash dispatch the person asked for, answered in the daemon's own words.
    DispatchFiled {
        result: Result<(), String>,
        restore: (String, String),
    },
    DispatchRetried {
        id: String,
        result: Result<(), String>,
    },
    /// An issue filed from the compose or a slash command. The route's issue is the answer.
    IssueFiled {
        project: String,
        result: Result<IssueView, String>,
        restore: Option<(String, String)>,
    },
    /// One canonical issue detail read, answered off the poll thread.
    IssueDetail {
        key: String,
        project: String,
        issue: String,
        result: Result<IssueView, String>,
    },
    /// One issue edit's answer: the route's issue, or its refusal, and whether the labels
    /// input that asked for it should clear once it lands.
    IssueEdited {
        target: PropertyTarget,
        project: String,
        issue: String,
        result: Result<IssueView, String>,
        clear_label_input: bool,
    },
    /// One issue comment's answer: the route's issue (with the new comment), or a refusal
    /// that keeps the draft.
    IssueCommented {
        key: String,
        project: String,
        issue: String,
        result: Result<IssueView, String>,
    },
    /// A landing the person asked for. The dispatch is the answer; nothing is polled.
    Landed {
        id: String,
        kind: LandingKind,
        result: Box<Result<ConversationDispatch, LandingRefusal>>,
    },
    /// The one read of a dispatch's changed files and diff, answered off the poll thread.
    DispatchDiff {
        id: String,
        requested: String,
        result: Box<Result<(crate::dispatch_diff::DispatchFiles, crate::dispatch_diff::DispatchDiff), String>>,
    },
    /// One raw evidence artifact read, answered off the poll thread.
    EvidenceRaw {
        id: String,
        index: usize,
        result: Box<Result<std::sync::Arc<[u8]>, String>>,
    },
    ProjectCreated(Result<String, String>),
    PullLoaded {
        url: String,
        overview: Result<PullOverviewView, String>,
        checks: Result<PullChecksView, String>,
        comments: Result<PullCommentsView, String>,
    },
    HomePullLoaded {
        url: String,
        overview: Result<PullOverviewView, String>,
        checks: Result<PullChecksView, String>,
    },
    PullListLoaded {
        project: Option<String>,
        state: Option<String>,
        result: Result<PullListView, String>,
    },
    PullCommented {
        url: String,
        posted: Result<(), String>,
        comments: Option<Result<PullCommentsView, String>>,
    },
    PullEdited {
        url: String,
        result: Result<PullOverviewView, String>,
    },
}

/// The daemon link: a worker thread, so a turn never blocks a frame.
pub struct Link {
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    commands: Sender<Command>,
    avatar_failures: Arc<Mutex<std::collections::BTreeMap<String, String>>>,
    completed_sends: Arc<Mutex<Vec<SendKey>>>,
    setup_results: Arc<Mutex<std::collections::VecDeque<SetupResult>>>,
    doctor_result: Arc<Mutex<Option<Result<serde_json::Value, String>>>>,
    route_result: Arc<Mutex<Option<Result<serde_json::Value, String>>>>,
    inbox_watch: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
}

enum SetupResult {
    Bootstrap(Result<(serde_json::Value, serde_json::Value), crate::onboarding::Failure>),
    Restart(Result<serde_json::Value, crate::onboarding::Failure>),
    Action(crate::onboarding::Action, Result<serde_json::Value, crate::onboarding::Failure>),
}

enum SetupRequest {
    Bootstrap,
    Restart,
    Action(crate::onboarding::Action),
}

impl Link {
    pub fn new(backend: Arc<dyn Backend>) -> Link {
        let (commands, receiver) = channel();
        let inbox = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let wake = Arc::new(Mutex::new(None));
        let link = Link {
            backend,
            inbox,
            wake,
            commands,
            avatar_failures: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
            completed_sends: Arc::new(Mutex::new(Vec::new())),
            setup_results: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            doctor_result: Arc::new(Mutex::new(None)),
            route_result: Arc::new(Mutex::new(None)),
            inbox_watch: Mutex::new(None),
        };
        link.start_worker(receiver);
        link
    }

    /// Wakes the UI when a reading lands.
    pub fn set_waker(&self, waker: Waker) {
        *self.wake.lock().expect("wake lock") = Some(waker);
    }

    fn setup_request(&self, request: SetupRequest) {
        let backend = Arc::clone(&self.backend);
        let results = Arc::clone(&self.setup_results);
        let wake = Arc::clone(&self.wake);
        thread::spawn(move || {
            let result = match request {
                SetupRequest::Bootstrap => SetupResult::Bootstrap(backend.setup_bootstrap()),
                SetupRequest::Restart => SetupResult::Restart(backend.setup_restart()),
                SetupRequest::Action(action) => {
                    let result = backend.setup_action(&action);
                    SetupResult::Action(action, result)
                }
            };
            results.lock().expect("setup results lock").push_back(result);
            if let Some(wake) = wake.lock().expect("wake lock").as_ref() { wake(); }
        });
    }

    /// One `GET /doctor` read on its own thread; the result wakes the window once.
    pub fn read_doctor(&self) {
        let backend = Arc::clone(&self.backend);
        let result = Arc::clone(&self.doctor_result);
        let wake = Arc::clone(&self.wake);
        thread::spawn(move || {
            *result.lock().expect("doctor result lock") = Some(backend.doctor());
            if let Some(wake) = wake.lock().expect("wake lock").as_ref() { wake(); }
        });
    }

    pub fn take_doctor(&self) -> Option<Result<serde_json::Value, String>> {
        self.doctor_result.lock().expect("doctor result lock").take()
    }

    /// One `GET /config/route` read on its own thread; the result wakes the window once.
    pub fn read_route(&self) {
        let backend = Arc::clone(&self.backend);
        let result = Arc::clone(&self.route_result);
        let wake = Arc::clone(&self.wake);
        thread::spawn(move || {
            *result.lock().expect("route result lock") = Some(backend.route_view());
            if let Some(wake) = wake.lock().expect("wake lock").as_ref() { wake(); }
        });
    }

    pub fn take_route(&self) -> Option<Result<serde_json::Value, String>> {
        self.route_result.lock().expect("route result lock").take()
    }

    pub fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    pub fn send_message(&self, message: OutgoingMessage, restore: SentDraft) {
        let _ = self.commands.send(Command::Send { message, restore });
    }

    pub fn create_project(&self, repo: Option<String>, folder: Option<String>) {
        let _ = self.commands.send(Command::CreateProject(repo, folder));
    }

    pub fn send_message_to_bot(
        &self,
        bot: String,
        thread: Option<String>,
        message: OutgoingMessage,
        restore: SentDraft,
    ) {
        let _ = self.commands.send(Command::SendToBot {
            bot,
            thread,
            message,
            restore,
        });
    }

    /// Sends one slash dispatch. The restore pair is where its draft waits if the daemon
    /// refuses, so a failure never loses what the person wrote.
    pub fn dispatch(
        &self,
        bot: String,
        project: String,
        instruction: String,
        thread: Option<String>,
        restore: (String, String),
    ) {
        let _ = self.commands.send(Command::Dispatch {
            bot,
            project,
            instruction,
            thread,
            restore,
        });
    }

    pub fn retry_dispatch_fresh(&self, dispatch: ConversationDispatch) {
        let _ = self.commands.send(Command::RetryDispatch(Box::new(dispatch)));
    }

    /// Files one issue through the project's route. A slash command passes its draft to
    /// restore on refusal; the compose form keeps its own draft in state.
    pub fn file_issue(
        &self,
        project: String,
        bot: Option<String>,
        fields: IssueCreate,
        restore: Option<(String, String)>,
    ) {
        let _ = self.commands.send(Command::FileIssue {
            project,
            bot,
            fields,
            restore,
        });
    }

    /// Asks for one issue's full payload through its canonical cross-project route.
    pub fn load_issue_detail(&self, project: String, issue: String, key: String) {
        let _ = self.commands.send(Command::LoadIssueDetail {
            project,
            issue,
            key,
        });
    }

    pub fn set_status(&self, project: String, issue: String, status: String) {
        let _ = self
            .commands
            .send(Command::SetStatus { project, issue, status });
    }

    /// One partial issue edit through `POST /issues/{project}/{issue}/edit`. The answer is
    /// the route's full issue; nothing is guessed while it travels.
    pub fn edit_issue(
        &self,
        target: PropertyTarget,
        project: String,
        issue: String,
        changes: IssueChanges,
        clear_label_input: bool,
    ) {
        let _ = self.commands.send(Command::EditIssue {
            target,
            project,
            issue,
            changes,
            clear_label_input,
        });
    }

    /// One issue comment through `POST /issues/{project}/{issue}/comments`.
    pub fn comment_issue(
        &self,
        key: String,
        project: String,
        issue: String,
        bot: String,
        body: String,
    ) {
        let _ = self.commands.send(Command::CommentIssue {
            key,
            project,
            issue,
            bot,
            body,
        });
    }

    pub fn answer_ask(&self, ask: String, answer: Option<String>, decline: bool) {
        let _ = self.commands.send(Command::AnswerAsk(ask, answer, decline));
    }

    /// Starts the per-bot inbox wait loop, replacing any previous one.
    pub fn watch_bot_inbox(&self, bot: String, generation: u64) {
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Some(previous) = self
            .inbox_watch
            .lock()
            .expect("inbox watch lock")
            .replace(Arc::clone(&cancel))
        {
            previous.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let backend = Arc::clone(&self.backend);
        let inbox = Arc::clone(&self.inbox);
        let wake = Arc::clone(&self.wake);
        thread::spawn(move || inbox_watch(backend, inbox, wake, bot, generation, cancel));
    }

    pub fn stop_bot_inbox_watch(&self) {
        if let Some(cancel) = self.inbox_watch.lock().expect("inbox watch lock").take() {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub fn load_briefing(&self, generation: u64) {
        let _ = self.commands.send(Command::LoadBriefing(generation));
    }

    pub fn load_bot_inbox(&self, bot: String, generation: u64) {
        let _ = self.commands.send(Command::LoadBotInbox { bot, generation });
    }

    pub fn load_bot_digest(&self, bot: String, generation: u64) {
        let _ = self.commands.send(Command::LoadBotDigest { bot, generation });
    }

    pub fn generate_bot_digest(&self, bot: String, generation: u64) {
        let _ = self.commands.send(Command::GenerateBotDigest { bot, generation });
    }

    pub fn acknowledge_completion(&self, bot: String, dispatch: String, revision: u64) {
        let _ = self.commands.send(Command::AcknowledgeCompletion { bot, dispatch, revision });
    }

    /// Asks the daemon to mark one thread seen through the last displayed entry. False when
    /// the worker is gone, so the window never holds an optimistic clear that cannot land.
    pub fn mark_seen(&self, bot: String, thread: String, entry: Option<String>, signature: String) -> bool {
        self.commands
            .send(Command::Seen {
                bot,
                thread,
                entry,
                signature,
            })
            .is_ok()
    }

    /// Asks the daemon for one live call's whole output. Cheap and rare: only a person
    /// opening a tail asks.
    pub fn tool_output(&self, call: String) {
        let _ = self.commands.send(Command::ToolOutput(call));
    }

    pub fn bot_tool_output(&self, bot: String, thread: String, call: String) {
        let _ = self.commands.send(Command::BotToolOutput(bot, thread, call));
    }

    pub fn generate_avatar(&self, bot: String) {
        let _ = self.commands.send(Command::GenerateAvatar(bot));
    }

    /// Asks the daemon to apply or open a draft. The answer comes back on its own.
    /// This does not ask for a read: the post is the record. False when the worker is gone.
    pub fn land(&self, id: String, kind: LandingKind) -> bool {
        self.commands.send(Command::Land(id, kind)).is_ok()
    }

    /// Asks for one dispatch's changed files and diff. The git read runs beside the poll;
    /// this never starts a timer and never asks for a project refresh.
    pub fn dispatch_diff(&self, id: String, requested: String) -> bool {
        self.commands
            .send(Command::ReadDispatchDiff { id, requested })
            .is_ok()
    }

    /// Asks once for one evidence artifact's raw bytes. The answer comes back on its own;
    /// nothing refetches it, and nothing polls.
    pub fn dispatch_evidence_raw(&self, id: String, index: usize) -> bool {
        self.commands
            .send(Command::EvidenceRaw { id, index })
            .is_ok()
    }

    pub fn load_pull(&self, url: String) {
        let _ = self.commands.send(Command::LoadPull(url));
    }

    /// Asks once for the global pull request list. Never repeats on a timer.
    pub fn load_pulls(&self, project: Option<String>, state: Option<String>) {
        let _ = self.commands.send(Command::LoadPulls { project, state });
    }

    pub fn load_home_pull(&self, url: String) {
        let _ = self.commands.send(Command::LoadHomePull(url));
    }

    pub fn post_pull_comment(&self, url: String, body: String) {
        let _ = self.commands.send(Command::PostPullComment(url, body));
    }

    pub fn edit_pull(&self, url: String, title: Option<String>, body: Option<String>) {
        let _ = self.commands.send(Command::EditPull(url, title, body));
    }

    /// Takes the newest reading, if one landed since the last frame.
    pub fn take(&self) -> Option<Message> {
        self.inbox.lock().expect("inbox lock").pop_front()
    }

    /// Runs the daemon calls off the UI thread. Dropping the link ends it.
    ///
    /// The cadence follows the daemon's own answer, so a quiet window is cheap: while a turn
    /// streams, one `GET /live` every 400 ms (and `/asks` only when the open count moved);
    /// at rest, one full project read every two seconds. A settle triggers the full read on
    /// the same tick, because that is the moment the store becomes the truth again.
    fn start_worker(&self, receiver: Receiver<Command>) {
        let backend = Arc::clone(&self.backend);
        let inbox = Arc::clone(&self.inbox);
        let wake = Arc::clone(&self.wake);
        let commands_for_tasks = self.commands.clone();
        let avatar_failures = Arc::clone(&self.avatar_failures);
        let completed_sends = Arc::clone(&self.completed_sends);
        let _worker = thread::spawn(move || {
            let mut last: Option<Snapshot> = None;
            let mut wait = POLL_QUIET;
            let mut quiet: usize = 0;
            // The window draws from its first reading, not from its first tick: one full
            // read before the loop settles into the quiet cadence.
            if let Some(message) = read(&*backend) {
                if let Message::Snapshot(snapshot) = &message {
                    last = Some((**snapshot).clone());
                }
                inbox.lock().expect("inbox lock").push_back(message);
                if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                    wake();
                }
            }
            loop {
                let command = receiver.recv_timeout(wait);
                let from_tick = matches!(command, Err(RecvTimeoutError::Timeout));
                // A read the person asked for is delivered even when it says the same thing
                // as the last one: after a command of theirs, the window may be holding a
                // record the daemon never wrote, and only this read can take it back.
                let mut asked = false;
                let message = match command {
                    // A turn is held open by the daemon for as long as the captain writes, so
                    // a send cannot run on this thread: it would stop the poll that the
                    // stream is read from, and the person would watch a still window while
                    // the words arrived. Sends and answers run beside the poll, then ask for
                    // one full read.
                    Ok(Command::Land(id, kind)) => {
                        // The post answers with the dispatch. A refresh here would be a poll,
                        // and a landing does not poll.
                        land_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            id,
                            kind,
                        );
                        None
                    }
                    Ok(Command::ReadDispatchDiff { id, requested }) => {
                        // A slow git read runs beside the poll; nothing refreshes on its own.
                        crate::dispatch_diff::read_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            id,
                            requested,
                        );
                        None
                    }
                    Ok(Command::EvidenceRaw { id, index }) => {
                        // One artifact's bytes, read once beside the poll; never on a timer.
                        crate::evidence::read_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            id,
                            index,
                        );
                        None
                    }
                    Ok(Command::LoadBotInbox { bot, generation }) => {
                        bot_inbox_load_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            bot,
                            generation,
                        );
                        None
                    }
                    Ok(Command::LoadBotDigest { bot, generation }) => {
                        digest_load_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            bot,
                            generation,
                        );
                        None
                    }
                    Ok(Command::GenerateBotDigest { bot, generation }) => {
                        digest_generate_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            bot,
                            generation,
                        );
                        None
                    }
                    Ok(Command::Seen {
                        bot,
                        thread,
                        entry,
                        signature,
                    }) => {
                        seen_offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            commands_for_tasks.clone(),
                            SeenMark {
                                bot,
                                thread,
                                entry,
                                signature,
                            },
                        );
                        None
                    }
                    Ok(
                        offloaded @ (Command::Send { .. }
                        | Command::CreateProject(..)
                        | Command::SendToBot { .. }
                        | Command::Dispatch { .. }
                        | Command::RetryDispatch(..)
                        | Command::FileIssue { .. }
                        | Command::AnswerAsk(..)
                        | Command::LoadBriefing(..)
                        | Command::AcknowledgeCompletion { .. }
                        | Command::ToolOutput(_)
                        | Command::BotToolOutput(..)
                        | Command::GenerateAvatar(_)),
                    ) => {
                        // A turn is about to open: read at the streaming cadence from the
                        // first tick, not the quiet one.
                        wait = POLL_STREAMING;
                        offload(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            commands_for_tasks.clone(),
                            Arc::clone(&avatar_failures),
                            Arc::clone(&completed_sends),
                            offloaded,
                        );
                        None
                    }
                    Ok(
                        pull @ (Command::LoadPull(_)
                        | Command::LoadPulls { .. }
                        | Command::LoadHomePull(_)
                        | Command::PostPullComment(..)
                        | Command::EditPull(..)),
                    ) => {
                        offload_pull(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            pull,
                        );
                        None
                    }
                    Ok(Command::LoadIssueDetail {
                        project,
                        issue,
                        key,
                    }) => {
                        offload_issue_detail(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            project,
                            issue,
                            key,
                        );
                        None
                    }
                    Ok(Command::EditIssue {
                        target,
                        project,
                        issue,
                        changes,
                        clear_label_input,
                    }) => {
                        offload_issue_edit(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            IssueEditJob {
                                target,
                                project,
                                issue,
                                changes,
                                clear_label_input,
                            },
                        );
                        None
                    }
                    Ok(Command::CommentIssue {
                        key,
                        project,
                        issue,
                        bot,
                        body,
                    }) => {
                        offload_issue_comment(
                            Arc::clone(&backend),
                            Arc::clone(&inbox),
                            Arc::clone(&wake),
                            IssueCommentJob {
                                key,
                                project,
                                issue,
                                bot,
                                body,
                            },
                        );
                        None
                    }
                    Ok(Command::SetStatus {
                        project,
                        issue,
                        status,
                    }) => branch(&*backend, || {
                        backend.set_issue_status(&project, &issue, &status)
                    }),
                    Ok(Command::Refresh) => {
                        asked = true;
                        read(&*backend)
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        tick(&*backend, &mut last, &mut wait, &mut quiet)
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let Some(message) = message else { continue };
                // A live reading updates the base in place and says for itself whether it
                // changed, so comparing it to that same base would drop every one of them.
                let unchanged = !asked
                    && match (&message, &last) {
                        (Message::Snapshot(now), Some(previous)) => {
                            !from_tick && **now == *previous
                        }
                        _ => false,
                    };
                if let Message::Snapshot(snapshot) = &message {
                    last = Some((**snapshot).clone());
                } else {
                    last = None;
                }
                if unchanged {
                    continue;
                }
                inbox.lock().expect("inbox lock").push_back(message);
                if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                    wake();
                }
            }
        });
    }
}

/// One poll: the live route, and the full store read only when the moment needs it — the
/// first reading, a settle, an ask list that moved, or every [`STORE_EVERY`]th quiet read.
/// Everything else is one small request, so a quiet window is cheap and a streaming one is
/// prompt.
fn tick(
    backend: &dyn Backend,
    last: &mut Option<Snapshot>,
    wait: &mut Duration,
    quiet: &mut usize,
) -> Option<Message> {
    let open_asks = last
        .as_ref()
        .map(|snapshot| {
            snapshot
                .asks
                .iter()
                .filter(|ask| ask.resolution == AskResolution::Open)
                .count()
        })
        .unwrap_or(0);
    let Ok(live) = backend.poll_live(open_asks == 0) else {
        // A daemon that cannot answer `/live` is read the old way, whole.
        return read(backend);
    };
    let Some(held) = last.as_mut() else {
        return read(backend);
    };
    if live.threads.iter().any(|reading| {
        !held.captains.iter().any(|owner| {
            owner.threads.iter().any(|thread| thread.id == reading.thread)
        }) && !held.home.threads.iter().any(|brief| brief.id == reading.thread)
    }) {
        return read(backend);
    }
    // A live route that no longer names a thread this window holds working work for is an
    // empty/settled reading: read the store once so the stale row cannot outlive the restart.
    let live_work_missing = held
        .captains
        .iter()
        .flat_map(|captain| captain.threads.iter())
        .any(|thread| {
            (thread.live.streaming
                || !thread.live.works.is_empty()
                || thread.live.state == TurnState::Working)
                && !live.threads.iter().any(|reading| reading.thread == thread.id)
        });
    if live_work_missing {
        return read(backend);
    }
    let was_streaming = held
        .captains
        .iter()
        .flat_map(|captain| captain.threads.iter())
        .any(|thread| thread.live.streaming);
    // The ask count moving means the durable list changed: read the list itself.
    let asks_moved = live.asks.is_none() && live.open_asks() != open_asks;
    let dispatch_added = live.threads.iter().any(|reading| {
        let Some(dispatches) = &reading.dispatches else { return false };
        held.captains.iter().flat_map(|captain| &captain.threads)
            .find(|thread| thread.id == reading.thread)
            .is_some_and(|thread| dispatches.iter().any(|dispatch|
                !thread.live.dispatches.contains_key(&dispatch.id)))
    });
    let changed = held.apply_live(&live);
    *wait = if live.streaming() || backend.awaiting_dispatch() {
        POLL_STREAMING
    } else {
        POLL_QUIET
    };
    if live.streaming() {
        *quiet = 0;
    } else {
        *quiet += 1;
    }
    if asks_moved || dispatch_added || (was_streaming && !live.streaming()) || *quiet >= STORE_EVERY {
        *quiet = 0;
        return read(backend);
    }
    // The base is already updated in place, so the worker's own "unchanged" check would drop
    // every live reading: say here whether there is anything to draw.
    changed.then(|| Message::Snapshot(Box::new(held.clone())))
}

/// Marks one thread seen beside the poll. The answer is the daemon's own cursor and unread
/// state; a successful mark asks for one read so the full snapshot agrees, and never starts a
/// timer or changes the cadence.
struct SeenMark {
    bot: String,
    thread: String,
    entry: Option<String>,
    signature: String,
}

/// Watches one bot's authoritative inbox through the bounded wait route. The wait only wakes
/// this loop; the inbox read stays the sole truth for what the window shows.
fn inbox_watch(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    bot: String,
    generation: u64,
    cancel: Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    let mut cursor: Option<String> = None;
    let mut loaded = false;
    let mut retry = INBOX_WAIT_RETRY_START;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        match backend.wait_bot_inbox(&bot, cursor.as_deref(), INBOX_WAIT_TIMEOUT_MS) {
            Ok(reply) => {
                cursor = Some(reply.cursor);
                retry = INBOX_WAIT_RETRY_START;
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                let result = backend.bot_inbox(&bot);
                loaded = true;
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                inbox.lock().expect("inbox lock").push_back(Message::BotInboxLoaded {
                    bot: bot.clone(),
                    generation,
                    result,
                });
                if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                    wake();
                }
            }
            Err(BotInboxWaitError::Unsupported) => {
                if !loaded && !cancel.load(Ordering::SeqCst) {
                    let result = backend.bot_inbox(&bot);
                    if !cancel.load(Ordering::SeqCst) {
                        inbox.lock().expect("inbox lock").push_back(Message::BotInboxLoaded {
                            bot,
                            generation,
                            result,
                        });
                        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                            wake();
                        }
                    }
                }
                return;
            }
            Err(_) => {
                if !loaded && !cancel.load(Ordering::SeqCst) {
                    let result = backend.bot_inbox(&bot);
                    loaded = true;
                    if !cancel.load(Ordering::SeqCst) {
                        inbox.lock().expect("inbox lock").push_back(Message::BotInboxLoaded {
                            bot: bot.clone(),
                            generation,
                            result,
                        });
                        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                            wake();
                        }
                    }
                }
                cursor = None;
                let deadline = Instant::now() + retry;
                while Instant::now() < deadline {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    thread::sleep(left.min(Duration::from_millis(25)));
                }
                retry = (retry * 2).min(INBOX_WAIT_RETRY_MAX);
            }
        }
    }
}

fn seen_offload(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    commands: Sender<Command>,
    mark: SeenMark,
) {
    let SeenMark {
        bot,
        thread,
        entry,
        signature,
    } = mark;
    thread::spawn(move || {
        let result = backend.mark_thread_seen(&bot, &thread, entry.as_deref());
        let marked = result.is_ok();
        inbox.lock().expect("inbox lock").push_back(Message::Seen {
            thread,
            signature,
            result,
        });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
        if marked {
            let _ = commands.send(Command::Refresh);
        }
    });
}

/// Apply or open a draft beside the poll. The post is the record, so nothing asks the
/// daemon to read again: a landing does not poll, and it does not change the cadence.
fn land_offload(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    id: String,
    kind: LandingKind,
) {
    thread::spawn(move || {
        let result = match kind {
            LandingKind::Apply => backend.apply_dispatch(&id),
            LandingKind::Draft => backend.open_dispatch_draft(&id),
        };
        inbox.lock().expect("inbox lock").push_back(Message::Landed {
            id,
            kind,
            result: Box::new(result),
        });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

/// Reads one issue's full payload beside the poll, once, when it is opened. The detail
/// request may read GitHub for its linked chips, so it never blocks a frame.
fn offload_issue_detail(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    project: String,
    issue: String,
    key: String,
) {
    thread::spawn(move || {
        let result = backend.issue_detail(&project, &issue);
        inbox.lock().expect("inbox lock").push_back(Message::IssueDetail {
            key,
            project,
            issue,
            result,
        });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

struct IssueEditJob {
    target: PropertyTarget,
    project: String,
    issue: String,
    changes: IssueChanges,
    clear_label_input: bool,
}

struct IssueCommentJob {
    key: String,
    project: String,
    issue: String,
    bot: String,
    body: String,
}

/// Applies one issue edit beside the poll: its answer carries the route's full issue (the
/// route may read GitHub for the linked chips), so it never blocks a frame.
fn offload_issue_edit(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    job: IssueEditJob,
) {
    thread::spawn(move || {
        let result = backend.edit_issue(&job.project, &job.issue, &job.changes);
        inbox.lock().expect("inbox lock").push_back(Message::IssueEdited {
            target: job.target,
            project: job.project,
            issue: job.issue,
            result,
            clear_label_input: job.clear_label_input,
        });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

/// Posts one issue comment beside the poll. The answer is the route's full issue, so the
/// new comment lands from the daemon's own record.
fn offload_issue_comment(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    job: IssueCommentJob,
) {
    thread::spawn(move || {
        let result = backend.comment_issue(&job.project, &job.issue, &job.bot, &job.body);
        inbox.lock().expect("inbox lock").push_back(Message::IssueCommented {
            key: job.key,
            project: job.project,
            issue: job.issue,
            result,
        });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

/// Reads or writes one pull request beside the poll. The GitHub calls can be slow, and none
/// of them changes the stored project, so the poll cadence is untouched.
fn offload_pull(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    command: Command,
) {
    thread::spawn(move || {
        let message = match command {
            Command::LoadPull(url) => {
                let overview = backend.pull_overview(&url);
                let checks = backend.pull_checks(&url);
                let comments = backend.pull_comments(&url);
                Message::PullLoaded {
                    url,
                    overview,
                    checks,
                    comments,
                }
            }
            Command::LoadPulls { project, state } => {
                let result = backend.pull_list(project.as_deref(), state.as_deref());
                Message::PullListLoaded {
                    project,
                    state,
                    result,
                }
            }
            Command::LoadHomePull(url) => {
                let overview = backend.pull_overview(&url);
                let checks = backend.pull_checks(&url);
                Message::HomePullLoaded {
                    url,
                    overview,
                    checks,
                }
            }
            Command::PostPullComment(url, body) => match backend.post_pull_comment(&url, &body) {
                Ok(()) => {
                    let comments = backend.pull_comments(&url);
                    Message::PullCommented {
                        url,
                        posted: Ok(()),
                        comments: Some(comments),
                    }
                }
                Err(error) => Message::PullCommented {
                    url,
                    posted: Err(error),
                    comments: None,
                },
            },
            Command::EditPull(url, title, body) => {
                let result = backend.edit_pull(&url, title.as_deref(), body.as_deref());
                Message::PullEdited { url, result }
            }
            _ => return,
        };
        inbox.lock().expect("inbox lock").push_back(message);
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

fn bot_inbox_load_offload(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    bot: String,
    generation: u64,
) {
    thread::spawn(move || {
        let result = backend.bot_inbox(&bot);
        inbox.lock().expect("inbox lock").push_back(Message::BotInboxLoaded {
            bot,
            generation,
            result,
        });
        if let Some(waker) = wake.lock().expect("wake lock").as_ref() {
            waker();
        }
    });
}

fn digest_load_offload(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    bot: String,
    generation: u64,
) {
    thread::spawn(move || {
        let result = backend.bot_digest(&bot);
        inbox.lock().expect("inbox lock").push_back(Message::BotDigestLoaded {
            bot,
            generation,
            result,
        });
        if let Some(waker) = wake.lock().expect("wake lock").as_ref() {
            waker();
        }
    });
}

fn digest_generate_offload(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    bot: String,
    generation: u64,
) {
    thread::spawn(move || {
        let result = backend.generate_bot_digest(&bot);
        inbox.lock().expect("inbox lock").push_back(Message::BotDigestGenerated {
            bot,
            generation,
            result,
        });
        if let Some(waker) = wake.lock().expect("wake lock").as_ref() {
            waker();
        }
    });
}

/// Runs a command the daemon answers only when it is finished — a turn, an answer, a call's
/// whole output — on a thread of its own, so the poll keeps reading while it runs. Its answer
/// or failure reaches the window through the same inbox a failed read does, and either way
/// one full read follows: the store may have moved while the request was open.
fn offload(
    backend: Arc<dyn Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    commands: Sender<Command>,
    avatar_failures: Arc<Mutex<std::collections::BTreeMap<String, String>>>,
    completed_sends: Arc<Mutex<Vec<SendKey>>>,
    command: Command,
) {
    thread::spawn(move || {
        if let Command::GenerateAvatar(bot) = &command {
            match backend.generate_avatar(bot) {
                Ok(()) => { let _ = commands.send(Command::Refresh); }
                Err(error) => {
                    avatar_failures.lock().expect("avatar failures lock").insert(bot.clone(), error);
                    if let Some(waker) = wake.lock().expect("wake lock").as_ref() {
                        waker();
                    }
                }
            }
            return;
        }
        if let Command::CreateProject(repo, folder) = &command {
            let result = backend.create_project(repo.as_deref(), folder.as_deref());
            inbox.lock().expect("inbox lock").push_back(Message::ProjectCreated(result));
            if let Some(waker) = wake.lock().expect("wake lock").as_ref() { waker(); }
            let _ = commands.send(Command::Refresh);
            return;
        }
        if let Command::Dispatch {
            bot,
            project,
            instruction,
            thread,
            restore,
        } = &command
        {
            let result = backend.dispatch(bot, project, instruction, thread.as_deref());
            inbox.lock().expect("inbox lock").push_back(Message::DispatchFiled {
                result,
                restore: restore.clone(),
            });
            if let Some(waker) = wake.lock().expect("wake lock").as_ref() { waker(); }
            let _ = commands.send(Command::Refresh);
            return;
        }
        if let Command::RetryDispatch(dispatch) = &command {
            let result = backend.retry_dispatch_fresh(dispatch);
            inbox.lock().expect("inbox lock").push_back(Message::DispatchRetried {
                id: dispatch.id.clone(),
                result,
            });
            if let Some(waker) = wake.lock().expect("wake lock").as_ref() { waker(); }
            let _ = commands.send(Command::Refresh);
            return;
        }
        if let Command::FileIssue {
            project,
            bot,
            fields,
            restore,
        } = &command
        {
            let result = backend.file_issue(project, bot.as_deref(), fields);
            inbox.lock().expect("inbox lock").push_back(Message::IssueFiled {
                project: project.clone(),
                result,
                restore: restore.clone(),
            });
            if let Some(waker) = wake.lock().expect("wake lock").as_ref() { waker(); }
            let _ = commands.send(Command::Refresh);
            return;
        }
        let mut failed_ask = None;
        let mut failed_draft = None;
        let mut sent = None;
        let result = match command {
            Command::Send { message, restore } => {
                sent = Some(restore.send_key());
                failed_draft = Some(restore);
                backend.send_message(&message).map(|()| None)
            }
            Command::SendToBot {
                bot,
                thread,
                message,
                restore,
            } => {
                sent = Some(restore.send_key());
                failed_draft = Some(restore);
                backend
                    .send_message_to_bot(&bot, thread.as_deref(), &message)
                    .map(|()| None)
            }
            Command::AnswerAsk(ask, answer, decline) => {
                let result = backend.answer_ask(&ask, answer.as_deref(), decline);
                if result.is_err() {
                    failed_ask = Some(ask.clone());
                }
                result.map(|()| Some(Message::AskAnswered(ask)))
            }
            Command::LoadBriefing(generation) => {
                let result = backend.briefing();
                Ok(Some(Message::BriefingLoaded { generation, result }))
            }
            Command::AcknowledgeCompletion { bot, dispatch, revision } => {
                let result = backend.acknowledge_completion(&bot, &dispatch, revision);
                Ok(Some(Message::CompletionAcknowledged { bot, dispatch, revision, result }))
            }
            Command::ToolOutput(call) => backend
                .tool_output(&call)
                .map(|output| Some(Message::ToolOutput(call.clone(), output))),
            Command::BotToolOutput(bot, thread, call) => backend
                .bot_tool_output(&bot, &thread, &call)
                .map(|output| Some(Message::ToolOutput(call, output))),
            _ => Ok(None),
        };
        let message = match result {
            Ok(answer) => {
                if let Some(restore) = sent {
                    completed_sends.lock().expect("completed sends lock").push(restore);
                    if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                        wake();
                    }
                }
                answer
            }
            Err(error) => match failed_draft {
                Some(restore) => Some(Message::SendFailed { error, restore }),
                None => Some(Message::Failed {
                    error,
                    of_command: true,
                    ask: failed_ask,
                }),
            },
        };
        if let Some(message) = message {
            inbox.lock().expect("inbox lock").push_back(message);
            if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
                wake();
            }
        }
        let _ = commands.send(Command::Refresh);
    });
}

/// A command that changes something: run it, then read the project again.
fn branch(
    backend: &dyn Backend,
    command: impl FnOnce() -> Result<(), String>,
) -> Option<Message> {
    match command() {
        Ok(()) => read(backend),
        Err(error) => Some(Message::Failed {
            error,
            of_command: true,
            ask: None,
        }),
    }
}

/// The words one entry copies: every prose-bearing part in reading order, separated the
/// way the transcript lays them out. A tool-only or empty entry has nothing to copy.
pub fn entry_copy_text(entry: &EntryView) -> String {
    entry
        .parts
        .iter()
        .filter_map(|part| match part {
            PartView::Text(text) => Some(text.trim().to_string()),
            PartView::Report { title, body } => {
                let title = title.trim();
                let body = body.trim();
                match (title.is_empty(), body.is_empty()) {
                    (true, true) => None,
                    (true, false) => Some(body.to_string()),
                    (false, true) => Some(title.to_string()),
                    (false, false) => Some(format!("{title}\n\n{body}")),
                }
            }
            PartView::Crew { name, line } => Some(format!("{name} · {line}")),
            _ => None,
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The chip name a pending path earns: its last non-empty component, or the path itself.
pub fn attachment_name(path: &str) -> String {
    let trimmed = path.trim();
    let name = trimmed
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    if name.is_empty() { trimmed.to_string() } else { name.to_string() }
}

/// One pending file drawn in the optimistic row before the daemon's stored copy arrives.
/// An absolute path's size is read here; a relative one shows 0 until the store echoes the
/// real size, since the window does not know the project root.
fn pending_file_part(file: &PendingAttachment) -> PartView {
    let size = if std::path::Path::new(&file.path).is_absolute() {
        std::fs::metadata(&file.path).map(|meta| meta.len()).unwrap_or(0)
    } else {
        0
    };
    PartView::File {
        name: file.name.clone(),
        size,
        path: file.path.clone(),
    }
}

/// The words of one entry, when it is prose.
fn entry_text(entry: &EntryView) -> String {
    entry
        .parts
        .iter()
        .find_map(|part| match part {
            PartView::Text(text) => Some(text.trim().to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

/// What a person's optimistic row and the daemon's stored copy of it share: the words, the
/// attached files' display names and the reply target. Two attachment-only messages differ
/// here, so neither replaces the other.
fn entry_identity(entry: &EntryView) -> (String, Vec<String>, Option<String>) {
    let files = entry
        .parts
        .iter()
        .filter_map(|part| match part {
            PartView::File { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    (entry_text(entry), files, entry.reply_to.clone())
}

/// Keeps a person's row that the latest reading dropped, until that reading carries its own
/// copy. A streaming reply is drawn after these rows, never instead of them.
fn merge_streaming_transcript(previous: &Snapshot, next: &mut Snapshot) {
    for captain in &previous.captains {
        for old in &captain.threads {
            let Some(new) = next
                .captains
                .iter_mut()
                .find(|known| known.id == captain.id)
                .and_then(|known| known.threads.iter_mut().find(|thread| thread.id == old.id))
            else {
                continue;
            };
            let streaming = new.live.streaming || old.live.streaming;
            let pending = old.entries.iter().any(|entry| entry.id.starts_with("pending-"));
            if streaming || pending {
                new.entries = merged_entries(&old.entries, &new.entries, streaming);
            }
        }
    }
}

fn merged_entries(old: &[EntryView], new: &[EntryView], streaming: bool) -> Vec<EntryView> {
    if !streaming {
        let mut merged = new.to_vec();
        for entry in old.iter().filter(|entry| entry.id.starts_with("pending-")) {
            let identity = entry_identity(entry);
            let stored_before = old
                .iter()
                .filter(|known| known.role == "person" && !known.id.starts_with("pending-") && entry_identity(known) == identity)
                .count();
            let stored_now = new
                .iter()
                .filter(|known| known.role == "person" && entry_identity(known) == identity)
                .count();
            if stored_now <= stored_before && !merged.iter().any(|known| known.id == entry.id) {
                merged.push(entry.clone());
            }
        }
        return merged;
    }
    let mut used = std::collections::BTreeSet::new();
    let mut merged = Vec::new();
    for entry in old {
        if let Some(updated) = new.iter().find(|known| known.id == entry.id) {
            merged.push(updated.clone());
            used.insert(entry.id.clone());
            continue;
        }
        if entry.role != "person" {
            continue;
        }
        let identity = entry_identity(entry);
        if let Some(replacement) = new.iter().find(|known| {
            known.role == "person"
                && entry_identity(known) == identity
                && !used.contains(&known.id)
                && !old.iter().any(|earlier| earlier.id == known.id)
        }) {
            merged.push(replacement.clone());
            used.insert(replacement.id.clone());
        } else {
            merged.push(entry.clone());
        }
    }
    for entry in new {
        if !used.contains(&entry.id) && !merged.iter().any(|known| known.id == entry.id) {
            merged.push(entry.clone());
        }
    }
    merged
}

/// The daemon's own words for a bot with nothing to report (`INITIAL_CATCH_UP` in the store,
/// and the line its empty catch-up writes). The window repeats them only when they are the
/// whole band, never beside rows that prove otherwise.
fn landing_key(id: &str, kind: LandingKind) -> String {
    match kind {
        LandingKind::Apply => format!("{id}:apply"),
        LandingKind::Draft => format!("{id}:draft"),
    }
}

/// Keeps a landing a later read has not caught up with. The window does not
/// reorder the dispatch map; it only refuses to forget a fact the daemon already
/// confirmed.
fn retain_landing(previous: &Snapshot, next: &mut Snapshot) {
    for dispatch in &mut next.home.changed_dispatches {
        let Some(earlier) = previous.home.changed_dispatches.iter().find(|known| known.id == dispatch.id) else {
            continue;
        };
        keep_landing(earlier, dispatch);
    }
    for captain in &mut next.captains {
        for thread in &mut captain.threads {
            for dispatch in thread.live.dispatches.values_mut() {
                let earlier = previous.captains.iter().flat_map(|captain| &captain.threads)
                    .find_map(|thread| thread.live.dispatches.get(&dispatch.id))
                    .or_else(|| previous.home.changed_dispatches.iter().find(|known| known.id == dispatch.id));
                let Some(earlier) = earlier else {
                    continue;
                };
                keep_landing(earlier, dispatch);
            }
        }
    }
}

fn keep_landing(earlier: &ConversationDispatch, dispatch: &mut ConversationDispatch) {
    if earlier.applied {
        dispatch.applied = true;
    }
    if dispatch.issue.is_none() {
        dispatch.issue.clone_from(&earlier.issue);
    }
    if dispatch.pull.is_none() {
        dispatch.pull.clone_from(&earlier.pull);
    }
}

/// Keeps an ask the window answered on the list when the route stops listing it. An ask the
/// daemon still lists open is never held shut: the route's open row wins.
fn retain_answered_asks(previous: &Snapshot, next: &mut Snapshot) {
    for ask in &previous.asks {
        if ask.resolution != AskResolution::Open
            && !next.asks.iter().any(|known| known.id == ask.id)
        {
            next.asks.push(ask.clone());
        }
    }
}

fn is_no_changes(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("Nothing has changed since you were last here.")
}

fn read(backend: &dyn Backend) -> Option<Message> {
    Some(match backend.snapshot() {
        Ok(snapshot) => Message::Snapshot(Box::new(snapshot)),
        Err(error) => Message::Failed {
            error,
            of_command: false,
            ask: None,
        },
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

/// One step of a scene's turn: at run-clock `at`, the fixture's engine does `act`. The step
/// times are the same clock `--at` names, so a cue fires exactly when a script reaches it.
/// This is hand-built fixture data: the real daemon sends the same arrivals as snapshot
/// updates over the wire instead.
#[derive(Debug, Clone)]
pub struct Cue {
    pub at: f64,
    pub act: Act,
}

/// What the fixture's engine does at a cue: open the turn with its first words, stream a
/// chunk, start a tool run, print more of its output, end the run, or settle the turn.
/// Everything writes into the thread's live entry, whose id is the join key the wire will
/// carry — the same id survives the settling.
#[derive(Debug, Clone)]
pub enum Act {
    Open(&'static str),
    Stream(&'static str),
    Tool(&'static str),
    Out(&'static [&'static str]),
    EndTool,
    Settle,
}

/// The fixture's engine for one thread: the cues not yet consumed, the thread they write
/// into, the live entry's id, and the clock they are timed from.
#[derive(Debug, Clone)]
pub struct Cues {
    pub thread: String,
    pub entry: String,
    pub steps: Vec<Cue>,
    pub next: usize,
    pub offset: f64,
}

impl Cues {
    /// Cues timed from the run's own zero, so a scripted `--at` reaches them where it
    /// expects. The thread and entry ids already have to exist in the snapshot.
    pub fn new(thread: &str, entry: &str, steps: Vec<Cue>) -> Cues {
        Cues {
            thread: thread.to_string(),
            entry: entry.to_string(),
            steps,
            next: 0,
            offset: 0.0,
        }
    }
}

/// The streamed block the window keeps drawing for a moment after the daemon's turn comes
/// to rest, while the store catches up with the words the engine had already written.
///
/// This is a hold, not a rule: the wire carries the stream but (today) not the id that joins
/// the streamed block to the entry the store writes, so the block would otherwise vanish one
/// poll before its own row appears. The hold releases the moment the transcript grows, and
/// expires on its own if it never does. The named follow-up on the wire retires it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldLive {
    pub thread: String,
    /// The entry the held words belong to: the hold releases the moment the store has it.
    pub entry: String,
    pub text: String,
    pub tools: Vec<LiveToolView>,
    /// The transcript's length when the stream's last words were read.
    pub entries: usize,
    /// When the hold was taken, on the wall clock: a hold is about a person's patience, not
    /// about the frame clock, so it expires in the same time in any run.
    pub at: Instant,
}

/// How long a streamed block may outlive its turn while waiting for the store: long enough
/// to cover a settle and the poll that follows it, short enough that a lost row cannot stick.
pub const LIVE_HOLD: Duration = Duration::from_millis(1500);

/// How long an entry's Copy control stays in its "Copied" state before settling back to
/// "Copy". Brief enough to confirm the press, long enough to read.
pub const COPIED_FEEDBACK: Duration = Duration::from_millis(1200);

/// The entry whose Copy control is saying "Copied", and the frame-clock instant it returns
/// to "Copy".
#[derive(Debug, Clone, PartialEq)]
pub struct CopiedEntry {
    pub entry: String,
    pub until: f64,
}

/// How long one quiet toast stays on screen before dismissing on its own. Long enough to
/// read a short confirmation, short enough that it never becomes furniture.
pub const TOAST_LIFETIME: Duration = Duration::from_millis(3500);

/// What a toast says at a glance: a confirmation's check, a neutral notice, or an error mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Neutral,
    Danger,
}

impl ToastKind {
    /// The kind's accessible word, carried in the toast's label and tested against its glyph.
    pub fn label(self) -> &'static str {
        match self {
            ToastKind::Success => "Success",
            ToastKind::Neutral => "Notice",
            ToastKind::Danger => "Error",
        }
    }
}

/// One quiet confirmation, bottom-right of the active pane. The timer runs on the frame
/// clock; hover or focus pauses it, and a newer toast replaces it and restarts its timer.
#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub until: f64,
    pub remaining: f64,
    pub hovered: bool,
    pub focused: bool,
}

impl Toast {
    pub fn paused(&self) -> bool {
        self.hovered || self.focused
    }
}

/// One real live work item named by the running/queued chip's expanded detail: the daemon's
/// own fields, never a derived queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChipDetail {
    pub key: String,
    pub label: String,
    pub meta: String,
}

/// What the running/queued chip shows above the open conversation's composer: the real
/// working state and running work rows the live route carries, and the queued count. `None`
/// when the conversation has no live work or queued messages to name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChip {
    pub running: usize,
    pub working: bool,
    pub queued: usize,
    pub label: String,
    pub details: Vec<LiveChipDetail>,
}

/// The block the window draws while the engine writes: the words so far and the tool calls
/// in flight. `running` is the daemon's `streaming`, which is also what the mark reads.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveRow {
    /// The entry the words belong to, so the block carries the keys its own row will carry.
    pub entry: String,
    pub text: String,
    pub tools: Vec<LiveToolView>,
    pub running: bool,
}

/// One live row's paced text: how much of the wire's streamed reply is on screen and how
/// fast the rest is being revealed. Keyed by the conversation and the row's stable key, so
/// the row that streams and the stored entry it becomes continue from the same position.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamPace {
    /// The wire's latest full text for the row.
    pub target: String,
    /// Characters of `target` in the target (Unicode scalar values, so multi-byte text
    /// never splits mid-codepoint).
    pub chars: usize,
    pub shown: usize,
    /// Frame-clock time of the last tick that could advance this row.
    pub at: f64,
    /// Fractional characters carried between frames.
    pub acc: f64,
    /// Whether this row was visible in the previous tick; a thread returning after being
    /// hidden shows its current text whole instead of replaying the stream.
    pub active: bool,
    /// The frame-clock time this row last had a live or stored target, for the hold window.
    pub last_seen: f64,
}

/// The stable key of a live work row: the same key its block carries, and the stored entry's
/// key once the turn has settled.
pub fn live_work_key(row: &LiveWorkRow, index: usize) -> String {
    if let Some(id) = &row.work {
        format!("live-dispatch-{id}")
    } else if !row.entry.is_empty() {
        format!("entry-{}", row.entry)
    } else if index == 0 {
        "live-row".to_string()
    } else {
        format!("live-work-{index}")
    }
}

fn char_prefix(text: &str, chars: usize) -> &str {
    text.char_indices().nth(chars).map_or(text, |(at, _)| &text[..at])
}

fn entry_first_text(entry: &EntryView) -> Option<&str> {
    entry.parts.iter().find_map(|part| match part {
        PartView::Text(text) => Some(text.as_str()),
        _ => None,
    })
}

/// Advances one paced row toward its target at `now`, returning true when the visible prefix
/// changed. A target that extends the shown prefix keeps the reader's position; a replaced
/// target lands whole rather than revealing stale words.
fn advance_pace(pace: &mut StreamPace, target: &str, now: f64) -> bool {
    if target.is_empty() && pace.chars > 0 {
        // The wire cleared its copy while the stored entry is on its way: keep the streamed
        // words where they are rather than blanking the row.
        return false;
    }
    let mut changed = false;
    let chars = target.chars().count();
    if pace.target != target || pace.chars != chars {
        let old_prefix = char_prefix(&pace.target, pace.shown);
        if target.is_empty() || pace.chars == 0 || target.starts_with(old_prefix) {
            pace.target = target.to_string();
            pace.chars = chars;
            if pace.shown > chars {
                pace.shown = chars;
                changed = true;
            }
        } else {
            pace.target = target.to_string();
            pace.chars = chars;
            pace.shown = chars;
            pace.acc = 0.0;
            changed = true;
        }
    }
    let backlog = pace.chars.saturating_sub(pace.shown);
    if backlog > 0 {
        let delta = (now - pace.at).clamp(0.0, STREAM_TICK_DELTA_MAX);
        let rate = (backlog as f64 / STREAM_DRAIN_SECS).clamp(STREAM_PACE_CPS, STREAM_PACE_CAP);
        pace.acc += rate * delta;
        let whole = pace.acc.floor() as usize;
        if whole > 0 {
            let step = whole.min(backlog);
            pace.shown += step;
            pace.acc -= step as f64;
            changed = true;
        }
        if pace.shown >= pace.chars {
            pace.acc = 0.0;
        }
    }
    pace.at = now;
    changed
}

/// One live row as the column draws it: the conversation turn, or one dispatch. A dispatch
/// carries its record so the row can name the bot and project it belongs to and say what
/// state it is in; the window derives none of that.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveWorkRow {
    pub entry: String,
    pub work: Option<String>,
    pub thinking: String,
    pub thinking_blocks: Vec<ThinkingBlockView>,
    pub text: String,
    pub tools: Vec<LiveToolView>,
    pub running: bool,
    pub dispatch: Option<ConversationDispatch>,
    pub steps: Option<u64>,
    pub last_tool: Option<String>,
    pub last_activity: Option<String>,
    pub started_at: Option<u64>,
}

/// What the window has to say about a published release. It is not a daemon ask:
/// answering it does not touch the socket, and a decline downloads nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateNotice {
    #[default]
    None,
    /// Said once. A later read does not ask again.
    Unreachable { message: String },
    Ask(monkey_app::release::UpdateOffer),
    /// The download is in flight. A second press does not start another.
    Staging,
    Ready { path: String },
    Refused { message: String },
}

enum UpdateEvent {
    Quiet,
    Unreachable(String),
    Ask(monkey_app::release::UpdateOffer),
    Ready(String),
    Refused(String),
}

fn deliver_update(
    inbox: Arc<Mutex<Option<UpdateEvent>>>,
    wake: Arc<Mutex<Option<Waker>>>,
    event: UpdateEvent,
) {
    *inbox.lock().expect("update inbox") = Some(event);
    if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
        wake();
    }
}

/// The window state.
pub struct State {
    pub link: Link,
    pub snapshot: Snapshot,
    pub draft: TextEdit,
    /// Files waiting to be attached to the next message, shown as removable chips above the
    /// field and sent with the message body.
    pub pending_attachments: Vec<PendingAttachment>,
    /// The entry in this thread the next message replies to, when the person chose one.
    pub reply_to: Option<String>,
    /// Whether the Attach control's inline path field is open, and what is typed in it.
    pub attach_open: bool,
    pub attach_path: TextEdit,
    pub add_project_open: bool,
    pub project_repo: TextEdit,
    pub project_folder: TextEdit,
    pub project_adding: bool,
    pub project_created_folder: Option<String>,
    awaiting_root_thread: bool,
    pub error: Option<String>,
    /// Whether the error on screen came from something the person asked for. A read that
    /// starts working again clears its own complaint; a refused answer does not, because the
    /// decision was never recorded and the person has to know it.
    pub error_of_command: bool,
    /// Whether the last read failed, so the window shows the window-level disconnected
    /// banner and marks held live work unconfirmed. Only a read that succeeds clears it.
    pub daemon_offline: bool,
    /// Composer sends that reached the worker and have not answered yet, as the draft they
    /// were sent from. A second press with the same words is the same send, not another.
    send_in_flight: Vec<SendKey>,
    pub dispatch_retries: Vec<String>,
    pub page: Page,
    pub setup: Option<crate::onboarding::Flow>,
    pub setup_loading: bool,
    pub setup_error: Option<String>,
    /// The engine part of the last `/config` read: the selected engine, every offered engine
    /// with its typed state, and the selected engine's declared capabilities.
    pub engine: crate::engine::EngineConfig,
    /// The kind a Settings picker choice is currently saving.
    pub engine_busy: Option<String>,
    /// A refusal from the engine-kind route, shown under the Settings picker.
    pub engine_error: Option<crate::onboarding::Failure>,
    /// The selected engine kind's settings page in Settings: its draft, typed refusal and
    /// save state, synced from `engine.engines[].settings` on every config read.
    pub engine_settings: crate::engine_settings::Editor,
    /// The health surface's last `/doctor` report or read error, its in-flight flag, and
    /// its disclosures. Read only on open and on Refresh.
    pub doctor: crate::doctor::Model,
    /// Settings' read-only route view: one `GET /config/route` read on opening Settings.
    pub route: crate::route::Model,
    /// The page and conversation the person was reading when they opened Settings. A rerun
    /// leaves and returns there: setup was entered to change a binding, not to be moved.
    pub setup_from: Option<(Page, String)>,
    /// The palette, when it is open over the page.
    pub palette: Option<Palette>,
    /// Which row of the composer's suggestion list the keyboard has highlighted, and whether
    /// Escape put the list away for the current draft.
    pub suggestion_selected: usize,
    pub suggestions_dismissed: bool,
    /// The issue compose modal, when the window is filing a new issue.
    pub issue_compose: Option<IssueCompose>,
    /// A project the issue list is pinned to, when the palette opened "Issues in <project>".
    pub issue_pin: Option<String>,
    /// The last canonical detail read's refusal for the open issue, when one failed.
    pub issue_detail_error: Option<String>,
    /// The property popover currently open over the issue detail or the compose modal.
    pub issue_popover: Option<OpenPopover>,
    /// The detail's "+" add-property menu, when open.
    pub issue_add_property: Option<OpenAddProperty>,
    /// The last edit refusal, shown inline under the property bar; the current value stays.
    pub issue_edit_error: Option<String>,
    /// An issue edit or comment is on its way to the daemon; a second submit waits.
    pub issue_edit_busy: bool,
    /// What is typed in the labels popover's add field on the issue detail.
    pub issue_label_input: TextEdit,
    /// The pinned comment composer's draft, its in-flight flag and last refusal.
    pub issue_comment: TextEdit,
    pub issue_comment_busy: bool,
    pub issue_comment_error: Option<String>,
    /// Whether the issues surface is open full-width beside the rail.
    pub issues_full: bool,
    /// Whether an issue's status menu is open.
    pub status_menu: bool,
    /// The bot the issues list is filtered to by assignee, when one is chosen. `None` is All.
    pub issue_assignee_filter: Option<String>,
    /// Whether the bot-assignee filter menu is open over the list.
    pub issue_assignee_menu_open: bool,
    /// The local search over the already-loaded issue rows: title, id, labels and project.
    pub issue_search: TextEdit,
    /// The thread on screen, and the captains whose threads are showing in the rail.
    pub thread: String,
    pub expanded: Vec<String>,
    pub conversation_tabs: Vec<String>,
    pub conversation_drafts: std::collections::BTreeMap<String, TextEdit>,
    /// Each conversation's pending files and reply target, saved and returned with its draft
    /// so switching threads never carries a reply target into another thread.
    composer_extras: std::collections::BTreeMap<String, ComposerExtras>,
    /// The inline answers Home's free-text ask cards hold, by ask id. Kept across a refused
    /// answer so the person's words stay where they typed them.
    pub home_ask_drafts: std::collections::BTreeMap<String, TextEdit>,
    pub conversation_scrolls: std::collections::BTreeMap<String, rune::Live<f32>>,
    /// Whether each conversation's transcript is showing its bottom. Missing reads as at the
    /// bottom, so the jump-to-latest control never flashes on mount.
    pub transcript_at_bottom: std::collections::BTreeMap<String, bool>,
    pub rail_open: bool,
    pub plan_open: bool,
    pub issues_open: bool,
    pub selected_issue: Option<String>,
    /// The issue the pane last opened, whose tab stays in the strip while the list shows.
    pub last_issue: Option<String>,
    pub closed_issue_groups: Vec<Status>,
    /// Where the pane's list was scrolled to, so a trip through the detail or a closed pane
    /// comes back to the same rows.
    pub issue_list_scroll: rune::Live<f32>,
    /// The fixture we are driving: in a scene run this is the engine's script (its cues
    /// advance on the frame clock); against a real daemon it is `None` and the link drives
    /// everything. The window does not know which — it only sees arrivals arrive.
    pub cues: Option<Cues>,
    /// Tool-output parts the person has expanded to their whole tail, by part key.
    pub expanded_tools: Vec<String>,
    /// Live tool calls the person has opened, by call id, and the whole output the daemon
    /// sent for each. A poll carries the tail; only opening one asks for the rest.
    pub expanded_live: Vec<String>,
    pub live_outputs: std::collections::BTreeMap<String, Vec<String>>,
    /// True in a `--scene` run, where the fixture (not the link) owns the state.
    pub scripted: bool,
    /// True in any `--scene` run: the fixture's snapshot is the truth, so nothing the link
    /// last read may replace it. A scene that adds a row mid-run would otherwise have it
    /// overwritten by the backend's copy one frame later.
    pub fixture: bool,
    /// The run's clock as the last poll saw it. Cues armed by the person are timed from it.
    pub clock: f64,
    /// The last wall-clock second the working header's duration was committed for, so the
    /// poll wakes the view once a second while a turn runs and not otherwise.
    working_tick: Option<u64>,
    /// The entry whose Copy control shows its brief "Copied" state, when one was just copied.
    pub copied_entry: Option<CopiedEntry>,
    /// The one visible toast, when a confirmation is showing. A newer confirmation replaces it.
    pub toast: Option<Toast>,
    toast_next: u64,
    /// Whether the running/queued chip's real detail is expanded.
    pub live_chip_open: bool,
    /// The streamed block being held across a settle, when there is one.
    pub held_live: Option<HeldLive>,
    /// Per-row paced reveal state for streaming reply text, keyed by (thread, row key).
    pub stream_pace: std::collections::BTreeMap<(String, String), StreamPace>,
    avatar_cache: rune::ImageCache,
    pub avatars: std::collections::BTreeMap<String, (String, rune::Image)>,
    default_avatars: [std::sync::OnceLock<rune::Image>; crate::avatars::PORTRAITS.len()],
    default_stills: [std::sync::OnceLock<rune::Image>; crate::avatars::PORTRAITS.len()],
    default_avatars_ready: usize,
    avatar_ready: std::collections::BTreeSet<String>,
    /// The last commit's reduced-motion preference, read from the window environment in the
    /// view so a provisional portrait draws its first frame still.
    view_reduced_motion: std::cell::Cell<bool>,
    pub avatar_errors: std::collections::BTreeMap<String, String>,
    /// Ids for a person's message shown before the store has written it.
    pending_n: u64,
    /// The release ask, if this run has one. Not stored, and not from the daemon.
    pub update: UpdateNotice,
    update_started: bool,
    update_inbox: Arc<Mutex<Option<UpdateEvent>>>,
    releases: Arc<crate::github::GithubRelease>,
    /// A landing the daemon refused, by dispatch id. Not on the wire: a poll does not
    /// carry it, and a later read must not wipe it until the landing itself has moved.
    pub landing_notices: std::collections::BTreeMap<String, LandingNotice>,
    /// An answer the daemon refused, by ask id, shown under that ask in Home's inbox.
    pub ask_failures: std::collections::BTreeMap<String, String>,
    pub pending_ask_answers: std::collections::BTreeSet<String>,
    pub cleared_home_asks: std::collections::BTreeSet<String>,
    pub home_briefing_open: bool,
    pub home_history_open: bool,
    pub result_expanded: std::collections::BTreeSet<(String, String)>,
    pub results_show_all: std::collections::BTreeSet<String>,
    pub result_history_open: bool,
    pub landing_history_open: bool,
    pub bot_briefings_open: std::collections::BTreeSet<String>,
    pub sources_details_open: std::collections::BTreeSet<String>,
    pub home_decision: Option<(String, String)>,
    pub home_decision_initialized: bool,
    pub bot_inbox: Option<(String, Option<Result<BotInboxView, String>>)>,
    pub bot_inbox_refresh_errors: std::collections::BTreeMap<String, String>,
    pub bot_inbox_tabs: Vec<String>,
    pub bot_inbox_expanded: std::collections::BTreeMap<String, Option<String>>,
    bot_inbox_generation: u64,
    watched_bot_inbox: Option<(String, u64)>,
    pub briefing: Option<Result<GroundedBriefing, String>>,
    briefing_generation: u64,
    pub digests: std::collections::BTreeMap<String, BotDigestSlot>,
    pub pending_completions: std::collections::BTreeSet<(String, String, u64)>,
    pub completion_errors: std::collections::BTreeMap<(String, String, u64), String>,
    pub acknowledged_results: std::collections::BTreeSet<(String, String)>,
    /// Seen marks in flight, as (thread, unread revision). The badge is cleared optimistically
    /// only for the exact revision that was sent; a new reading shows the new activity again,
    /// and the daemon's reply replaces the clear with its own numbers.
    seen_in_flight: std::collections::BTreeSet<(String, String)>,
    /// Unread revisions the daemon refused to mark, so a live snapshot beside the same open
    /// conversation does not hammer the endpoint; a fresh open or a new revision tries again.
    seen_refused: std::collections::BTreeSet<(String, String)>,
    /// A landing already in flight, so a second press does not post twice. The action
    /// stays; it is the retry once the answer is back.
    landing_busy: std::collections::BTreeSet<String>,
    /// The diff viewer on its fixture route, for named scene renders only. Later slices wire
    /// dispatch results and the PR pane to the component; the ordinary window never sets it.
    pub diff_fixture: Option<crate::diff::DiffState>,
    /// The dispatch diff pane beside the conversation: one dispatch's branch read, or none.
    pub dispatch_diff: Option<crate::dispatch_diff::Pane>,
    /// Per-dispatch evidence reads, cached once the person opens the evidence surface.
    pub evidence: std::collections::BTreeMap<String, EvidenceCache>,
    /// Decoded images for loaded evidence artifacts, keyed by (dispatch, wire index).
    pub evidence_images: std::collections::BTreeMap<(String, usize), rune::Image>,
    evidence_ready: std::collections::BTreeSet<(String, usize)>,
    /// Pull request tabs opened from wire-linked references, in the order they opened.
    pub pulls: Vec<PullPane>,
    /// The pull request tab on screen in the side pane, when one is active.
    pub active_pull: Option<String>,
    /// Home's linked pull request statuses, read once per visible URL and cached by URL.
    pub home_pulls: std::collections::BTreeMap<String, HomePullStatus>,
    /// The global pull request list's last answer, its in-flight flag and refusal.
    pub pulls_list: Option<PullListView>,
    pub pulls_loading: bool,
    pub pulls_error: Option<String>,
    /// The project id the global list is scoped to, when one is chosen.
    pub pulls_scope: Option<String>,
    /// Whether the global list asks for recently closed and merged rows.
    pub pulls_closed: bool,
    /// The row the pointer or keyboard last selected, by `repo#number`.
    pub pulls_selected: Option<String>,
    /// Whether the project scope popover is open.
    pub pulls_scope_menu_open: bool,
    /// Pull groups the person folded, by group.
    pub pulls_folded: Vec<PullGroup>,
    /// Whether the quiet zero-PR repositories footer group is unfolded.
    pub pulls_empty_open: bool,
    /// The page the global list was opened from, restored by its back control.
    pub pulls_from: Option<Page>,
}

impl crate::onboarding::FlowHost for State {
    fn flow(&mut self) -> &mut crate::onboarding::Flow {
        self.setup.as_mut().expect("setup screen is open")
    }

    fn flow_changed(&mut self) {
        self.dispatch_setup();
    }
}



impl State {
    /// Whether the selected engine's declared capabilities permit something. A legacy reply
    /// with no capabilities object keeps the window's existing behaviour.
    pub fn allows(&self, permitted: impl FnOnce(&crate::engine::EngineCapabilities) -> bool) -> bool {
        self.engine
            .capabilities()
            .is_none_or(|capabilities| permitted(&capabilities))
    }

    pub fn can_steer_mid_turn(&self) -> bool {
        self.allows(|capabilities| capabilities.mid_turn_steering)
    }

    /// Whether the engine can raise new asks. Recorded asks stay answerable regardless:
    /// this gates only promises about asks the engine may start.
    pub fn can_ask_person(&self) -> bool {
        self.allows(|capabilities| capabilities.ask_person)
    }

    pub fn shows_crew_roster(&self) -> bool {
        self.allows(|capabilities| capabilities.subagents)
    }

    pub fn has_host_tools(&self) -> bool {
        self.allows(|capabilities| capabilities.host_tools)
    }

    /// Saves one engine pick from Settings through the daemon's kind route. The response
    /// replaces the engine reading with its typed state, or the refusal is kept as typed.
    pub fn select_engine(&mut self, kind: &str) -> bool {
        if self.engine_busy.is_some() || self.engine_settings.saving {
            return false;
        }
        let Some(option) = self.engine.engines.iter().find(|option| option.kind == kind) else {
            return false;
        };
        let model = if option.model_required && self.engine.kind.as_deref() == Some(kind) {
            self.engine.model.clone()
        } else {
            None
        };
        self.engine_error = None;
        self.engine_busy = Some(kind.to_string());
        self.link.setup_request(SetupRequest::Action(
            crate::onboarding::Action::SelectEngine {
                kind: kind.to_string(),
                model,
            },
        ));
        true
    }

    /// Saves the selected engine kind's settings page through `POST /config/engine/settings`.
    /// The draft stays put until the daemon answers; a refusal is kept typed by field.
    pub fn save_engine_settings(&mut self) -> bool {
        if self.engine_busy.is_some() {
            return false;
        }
        let Some(payload) = self.engine_settings.save() else {
            return false;
        };
        self.link.setup_request(SetupRequest::Action(
            crate::onboarding::Action::SaveEngineSettings(payload),
        ));
        true
    }

    fn absorb_engine(&mut self, reply: &serde_json::Value) {
        if reply.get("engine").is_some_and(serde_json::Value::is_object) {
            self.engine = crate::engine::EngineConfig::from_config(&reply["engine"]);
            self.engine_settings.sync(&self.engine);
        }
    }

    pub fn new(link: Link) -> State {
        link.load_briefing(1);
        let wake = Arc::clone(&link.wake);
        let avatar_cache = rune::ImageCache::new(Arc::new(move || {
            if let Some(waker) = wake.lock().expect("wake lock").as_ref() {
                waker();
            }
        }));
        State {
            link,
            snapshot: Snapshot::default(),
            draft: TextEdit::default(),
            pending_attachments: Vec::new(),
            reply_to: None,
            attach_open: false,
            attach_path: TextEdit::default(),
            add_project_open: false,
            project_repo: TextEdit::default(),
            project_folder: TextEdit::default(),
            project_adding: false,
            project_created_folder: None,
            awaiting_root_thread: false,
            error: None,
            error_of_command: false,
            daemon_offline: false,
            send_in_flight: Vec::new(),
            dispatch_retries: Vec::new(),
            page: Page::default(),
            setup: None,
            setup_loading: false,
            setup_error: None,
            engine: crate::engine::EngineConfig::default(),
            engine_busy: None,
            engine_error: None,
            engine_settings: crate::engine_settings::Editor::default(),
            doctor: crate::doctor::Model::default(),
            route: crate::route::Model::default(),
            setup_from: None,
            palette: None,
            suggestion_selected: 0,
            suggestions_dismissed: false,
            issue_compose: None,
            issue_pin: None,
            issue_detail_error: None,
            issue_popover: None,
            issue_add_property: None,
            issue_edit_error: None,
            issue_edit_busy: false,
            issue_label_input: TextEdit::default(),
            issue_comment: TextEdit::default(),
            issue_comment_busy: false,
            issue_comment_error: None,
            issues_full: false,
            status_menu: false,
            issue_assignee_filter: None,
            issue_assignee_menu_open: false,
            issue_search: TextEdit::default(),
            thread: String::new(),
            expanded: Vec::new(),
            conversation_tabs: Vec::new(),
            conversation_drafts: std::collections::BTreeMap::new(),
            composer_extras: std::collections::BTreeMap::new(),
            home_ask_drafts: std::collections::BTreeMap::new(),
            conversation_scrolls: std::collections::BTreeMap::new(),
            transcript_at_bottom: std::collections::BTreeMap::new(),
            rail_open: false,
            plan_open: false,
            issues_open: false,
            selected_issue: None,
            last_issue: None,
            closed_issue_groups: vec![Status::Done, Status::Canceled],
            issue_list_scroll: rune::Live::new(0.0),
            cues: None,
            expanded_tools: Vec::new(),
            expanded_live: Vec::new(),
            live_outputs: std::collections::BTreeMap::new(),
            scripted: false,
            fixture: false,
            clock: 0.0,
            working_tick: None,
            copied_entry: None,
            toast: None,
            toast_next: 0,
            live_chip_open: false,
            held_live: None,
            stream_pace: std::collections::BTreeMap::new(),
            avatar_cache,
            avatars: std::collections::BTreeMap::new(),
            default_avatars: std::array::from_fn(|_| std::sync::OnceLock::new()),
            default_stills: std::array::from_fn(|_| std::sync::OnceLock::new()),
            default_avatars_ready: 0,
            avatar_ready: std::collections::BTreeSet::new(),
            view_reduced_motion: std::cell::Cell::new(false),
            avatar_errors: std::collections::BTreeMap::new(),
            pending_n: 0,
            update: UpdateNotice::None,
            update_started: false,
            update_inbox: Arc::new(Mutex::new(None)),
            releases: Arc::new(crate::github::GithubRelease::new()),
            landing_notices: std::collections::BTreeMap::new(),
            ask_failures: std::collections::BTreeMap::new(),
            pending_ask_answers: std::collections::BTreeSet::new(),
            cleared_home_asks: std::collections::BTreeSet::new(),
            home_briefing_open: false,
            home_history_open: false,
            result_expanded: Default::default(),
            results_show_all: Default::default(),
            result_history_open: false,
            landing_history_open: false,
            bot_briefings_open: std::collections::BTreeSet::new(),
            sources_details_open: std::collections::BTreeSet::new(),
            home_decision: None,
            home_decision_initialized: false,
            bot_inbox: None,
            bot_inbox_refresh_errors: std::collections::BTreeMap::new(),
            bot_inbox_tabs: Vec::new(),
            bot_inbox_expanded: std::collections::BTreeMap::new(),
            bot_inbox_generation: 0,
            watched_bot_inbox: None,
            briefing: None,
            briefing_generation: 1,
            digests: Default::default(),
            pending_completions: Default::default(),
            completion_errors: Default::default(),
            acknowledged_results: Default::default(),
            seen_in_flight: std::collections::BTreeSet::new(),
            seen_refused: std::collections::BTreeSet::new(),
            landing_busy: std::collections::BTreeSet::new(),
            diff_fixture: None,
            dispatch_diff: None,
            evidence: std::collections::BTreeMap::new(),
            evidence_images: std::collections::BTreeMap::new(),
            evidence_ready: std::collections::BTreeSet::new(),
            pulls: Vec::new(),
            active_pull: None,
            home_pulls: std::collections::BTreeMap::new(),
            pulls_list: None,
            pulls_loading: false,
            pulls_error: None,
            pulls_scope: None,
            pulls_closed: false,
            pulls_selected: None,
            pulls_scope_menu_open: false,
            pulls_folded: Vec::new(),
            pulls_empty_open: false,
            pulls_from: None,
        }
    }

    pub fn retry_dispatch_fresh(&mut self, dispatch: &ConversationDispatch) {
        if !dispatch.recovery_choices.iter().any(|choice| choice == "retry_fresh")
            || self.dispatch_retries.contains(&dispatch.id)
        {
            return;
        }
        self.dispatch_retries.push(dispatch.id.clone());
        self.link.retry_dispatch_fresh(dispatch.clone());
    }

    /// Opens a dispatch's changes beside the conversation. One read is requested when the
    /// pane is new or the dispatch record it last read for has changed; clicking another
    /// changed path while it is loaded only moves the selection. Nothing opens for a
    /// dispatch the window does not know, and nothing polls.
    pub fn open_dispatch_diff(&mut self, id: &str, path: Option<&str>) -> bool {
        self.open_dispatch_detail(id, path, crate::dispatch_diff::DetailTab::Changes)
    }

    /// Opens a dispatch's evidence beside the conversation: the same detail pane on its
    /// Evidence tab. Raw reads start here, once, and never for a dispatch never opened.
    pub fn open_dispatch_evidence(&mut self, id: &str) -> bool {
        self.open_dispatch_detail(id, None, crate::dispatch_diff::DetailTab::Evidence)
    }

    fn open_dispatch_detail(
        &mut self,
        id: &str,
        path: Option<&str>,
        tab: crate::dispatch_diff::DetailTab,
    ) -> bool {
        let requested = self
            .dispatch_of(id)
            .map(|dispatch| crate::dispatch_diff::record_fingerprint(&dispatch))
            .unwrap_or_default();
        if let Some(pane) = self.dispatch_diff.as_mut()
            && pane.dispatch == id
            && pane.requested == requested
        {
            let previous = pane.tab;
            pane.tab = tab;
            let selected = pane.select(path);
            if tab == crate::dispatch_diff::DetailTab::Evidence {
                self.ensure_evidence_opened(id);
            }
            return previous != tab || selected;
        }
        self.open_dispatch_diff_request(id, path, requested, true, tab);
        if tab == crate::dispatch_diff::DetailTab::Evidence {
            self.ensure_evidence_opened(id);
        }
        true
    }

    fn open_dispatch_diff_request(
        &mut self,
        id: &str,
        path: Option<&str>,
        requested: String,
        ask: bool,
        tab: crate::dispatch_diff::DetailTab,
    ) -> bool {
        if !matches!(self.page, Page::Home | Page::Thread) {
            self.go_home();
        }
        self.issues_open = false;
        self.close_issue_popover();
        let mut pane = crate::dispatch_diff::Pane::pending(id, &requested, path);
        pane.tab = tab;
        self.dispatch_diff = Some(pane);
        if ask && !self.fixture {
            self.link.dispatch_diff(id.to_string(), requested);
        }
        true
    }

    pub fn close_dispatch_diff(&mut self) {
        self.dispatch_diff = None;
    }

    /// A retry from the error state reads the same dispatch again, once.
    pub fn retry_dispatch_diff(&mut self) {
        let Some(pane) = &self.dispatch_diff else { return };
        let id = pane.dispatch.clone();
        let selected = pane.selected_path.clone();
        let tab = pane.tab;
        let requested = self
            .dispatch_of(&id)
            .map(|dispatch| crate::dispatch_diff::record_fingerprint(&dispatch))
            .unwrap_or_else(|| pane.requested.clone());
        self.open_dispatch_diff_request(&id, selected.as_deref(), requested, true, tab);
        if tab == crate::dispatch_diff::DetailTab::Evidence {
            self.ensure_evidence_opened(&id);
        }
    }

    /// Returns the loaded diff to all files; the pane's Changes tab does this.
    pub fn select_dispatch_diff_all(&mut self) {
        if let Some(pane) = self.dispatch_diff.as_mut() {
            pane.tab = crate::dispatch_diff::DetailTab::Changes;
            pane.select(None);
        }
    }

    /// Shows the open pane's Evidence tab, loading its raw artifacts once on first open.
    pub fn select_dispatch_evidence_tab(&mut self) -> bool {
        let Some(pane) = self.dispatch_diff.as_mut() else { return false };
        let id = pane.dispatch.clone();
        let changed = pane.tab != crate::dispatch_diff::DetailTab::Evidence;
        pane.tab = crate::dispatch_diff::DetailTab::Evidence;
        self.ensure_evidence_opened(&id);
        changed
    }

    /// Starts one raw read per file item the first time a dispatch's evidence surface is
    /// opened, and reuses the cache on every later open. Never called for a dispatch the
    /// person has not opened; never polls.
    fn ensure_evidence_opened(&mut self, id: &str) {
        let items = self.dispatch_evidence(id).to_vec();
        if items.is_empty() {
            return;
        }
        let fingerprint = crate::evidence::fingerprint(&items);
        if self
            .evidence
            .get(id)
            .is_some_and(|cache| cache.fingerprint == fingerprint)
        {
            return;
        }
        let mut raw = std::collections::BTreeMap::new();
        let mut fetch = Vec::new();
        for item in &items {
            if item.kind.is_file() {
                raw.insert(item.index, RawState::Pending);
                fetch.push(item.index);
            }
        }
        self.evidence.insert(
            id.to_string(),
            EvidenceCache {
                fingerprint,
                items,
                raw,
            },
        );
        self.evidence_images.retain(|(known, _), _| known != id);
        self.evidence_ready.retain(|(known, _)| known != id);
        if !self.fixture {
            for index in fetch {
                self.link.dispatch_evidence_raw(id.to_string(), index);
            }
        }
    }

    /// Takes one raw artifact's answer. A stale answer for a dispatch whose evidence surface
    /// was never opened or whose list has changed is dropped.
    pub fn record_evidence_raw(
        &mut self,
        id: &str,
        index: usize,
        result: Result<std::sync::Arc<[u8]>, String>,
    ) -> bool {
        let pending = self
            .evidence
            .get(id)
            .and_then(|cache| cache.raw.get(&index))
            .is_some_and(|state| matches!(state, RawState::Pending));
        if !pending {
            return false;
        }
        match result {
            Ok(bytes) => {
                let image = self.avatar_cache.load(bytes);
                self.evidence_images.insert((id.to_string(), index), image);
                if let Some(cache) = self.evidence.get_mut(id) {
                    cache.raw.insert(index, RawState::Loaded);
                }
            }
            Err(error) => {
                if let Some(cache) = self.evidence.get_mut(id) {
                    cache.raw.insert(index, RawState::Failed(error));
                }
            }
        }
        true
    }

    /// Installs raw evidence artifacts synchronously for scenes and tests, waiting for each
    /// image to decode so a still frame carries it.
    pub fn install_evidence_fixture(&mut self, id: &str, raws: &[(usize, Vec<u8>)]) {
        self.ensure_evidence_opened(id);
        for (index, bytes) in raws {
            self.record_evidence_raw(
                id,
                *index,
                Ok(std::sync::Arc::from(bytes.as_slice())),
            );
        }
        let indices: Vec<usize> = self
            .evidence
            .get(id)
            .map(|cache| cache.raw.keys().copied().collect())
            .unwrap_or_default();
        for index in indices {
            if let Some(image) = self.evidence_images.get(&(id.to_string(), index)) {
                let _ = image.wait();
            }
            self.evidence_ready.insert((id.to_string(), index));
        }
    }

    /// Takes the answer to one read. A stale answer for a pane that closed or now asks
    /// about a newer record is dropped.
    pub fn record_dispatch_diff(
        &mut self,
        id: &str,
        requested: &str,
        result: Result<(crate::dispatch_diff::DispatchFiles, crate::dispatch_diff::DispatchDiff), String>,
    ) -> bool {
        let Some(pane) = self.dispatch_diff.as_mut() else { return false };
        if pane.dispatch != id || pane.requested != requested {
            return false;
        }
        let selected = pane.selected_path.clone();
        let old_tab = pane.tab;
        let old_mode = pane.diff.as_ref().map(|diff| diff.mode());
        let old_ws = pane.diff.as_ref().map(|diff| diff.whitespace_ignored());
        let mut next = match result {
            Ok((files, diff)) => {
                let mut loaded = crate::dispatch_diff::Pane::loaded(
                    id,
                    requested,
                    files,
                    diff,
                    selected.as_deref(),
                );
                if let Some(state) = loaded.diff.as_mut() {
                    if let Some(mode) = old_mode {
                        state.set_mode(mode);
                    }
                    if let Some(ignore) = old_ws {
                        state.set_ignore_whitespace(ignore);
                    }
                }
                loaded
            }
            Err(error) => crate::dispatch_diff::Pane::failed(
                id,
                requested,
                error,
                selected.as_deref(),
            ),
        };
        next.tab = old_tab;
        *pane = next;
        true
    }

    /// Reloads the open pane only when the dispatch record it read for has changed.
    fn refresh_dispatch_diff(&mut self) -> bool {
        let Some(pane) = self.dispatch_diff.as_ref() else { return false };
        let id = pane.dispatch.clone();
        let Some(dispatch) = self.dispatch_of(&id) else { return false };
        let requested = crate::dispatch_diff::record_fingerprint(&dispatch);
        if pane.requested == requested {
            return false;
        }
        let selected = pane.selected_path.clone();
        let tab = pane.tab;
        let mut pane = crate::dispatch_diff::Pane::pending(&id, &requested, selected.as_deref());
        pane.tab = tab;
        self.dispatch_diff = Some(pane);
        self.link.dispatch_diff(id.clone(), requested);
        if tab == crate::dispatch_diff::DetailTab::Evidence {
            self.ensure_evidence_opened(&id);
        }
        true
    }

    /// Installs a loaded pane synchronously for named scene renders and tests.
    pub fn open_dispatch_diff_fixture(
        &mut self,
        id: &str,
        files: crate::dispatch_diff::DispatchFiles,
        diff: crate::dispatch_diff::DispatchDiff,
        path: Option<&str>,
    ) {
        let requested = self
            .dispatch_of(id)
            .map(|dispatch| crate::dispatch_diff::record_fingerprint(&dispatch))
            .unwrap_or_default();
        self.dispatch_diff = Some(crate::dispatch_diff::Pane::loaded(
            id,
            &requested,
            files,
            diff,
            path,
        ));
    }

    /// Installs a loaded evidence pane synchronously for named scene renders and tests.
    pub fn open_dispatch_evidence_fixture(
        &mut self,
        id: &str,
        files: crate::dispatch_diff::DispatchFiles,
        diff: crate::dispatch_diff::DispatchDiff,
        raws: &[(usize, Vec<u8>)],
    ) {
        self.open_dispatch_diff_fixture(id, files, diff, None);
        if let Some(pane) = self.dispatch_diff.as_mut() {
            pane.tab = crate::dispatch_diff::DetailTab::Evidence;
        }
        self.install_evidence_fixture(id, raws);
    }

    /// Installs a failed pane synchronously for named scene renders and tests.
    pub fn fail_dispatch_diff_fixture(&mut self, id: &str, error: String) {
        let requested = self
            .dispatch_of(id)
            .map(|dispatch| crate::dispatch_diff::record_fingerprint(&dispatch))
            .unwrap_or_default();
        self.dispatch_diff = Some(crate::dispatch_diff::Pane::failed(
            id,
            &requested,
            error,
            None,
        ));
    }

    /// A dispatch's evidence list, read from the dispatch record the window already holds.
    pub fn dispatch_evidence(&self, id: &str) -> &[crate::evidence::EvidenceItem] {
        self.dispatch_ref(id)
            .and_then(|dispatch| dispatch.result.as_ref())
            .map(|result| result.evidence.as_slice())
            .unwrap_or(&[])
    }

    /// The cached evidence reads for a dispatch, once its surface has been opened.
    pub fn evidence_cache(&self, id: &str) -> Option<&EvidenceCache> {
        self.evidence.get(id)
    }

    /// One item's raw read state, when its surface has been opened.
    pub fn evidence_raw(&self, id: &str, index: usize) -> Option<&RawState> {
        self.evidence.get(id).and_then(|cache| cache.raw.get(&index))
    }

    /// One decoded evidence image, once its raw bytes arrived.
    pub fn evidence_image(&self, id: &str, index: usize) -> Option<&rune::Image> {
        self.evidence_images.get(&(id.to_string(), index))
    }

    /// What to draw under a settled result, or nothing when this dispatch is not one.
    pub fn landing(&self, dispatch: &ConversationDispatch) -> Option<LandingPaint> {
        if !dispatch.offers_landing() {
            return None;
        }
        let notice = self.landing_notices.get(&dispatch.id);
        let apply_raw = notice.and_then(|notice| notice.apply.clone());
        let overlap = apply_raw.as_deref().and_then(overlap_sentence);
        let apply_error = if overlap.is_some() { None } else { apply_raw };
        Some(LandingPaint {
            apply: !dispatch.applied,
            draft: dispatch.pull.is_none(),
            applied: dispatch.applied,
            draft_line: dispatch.draft_line(),
            pull_url: dispatch.pull.as_ref().map(|pull| pull.url.clone()),
            overlap,
            apply_error,
            pull_error: notice.and_then(|notice| notice.pull.clone()),
        })
    }

    /// Copies the branch into the project folder. Does not open a draft.
    pub fn apply_dispatch(&mut self, id: &str) {
        self.land(id, LandingKind::Apply);
    }

    /// Opens a draft from the branch. Does not apply it.
    pub fn open_draft(&mut self, id: &str) {
        self.land(id, LandingKind::Draft);
    }

    fn land(&mut self, id: &str, kind: LandingKind) {
        let Some(dispatch) = self.dispatch_of(id) else { return };
        if !dispatch.offers_landing() {
            return;
        }
        let done = match kind {
            LandingKind::Apply => dispatch.applied,
            LandingKind::Draft => dispatch.pull.is_some(),
        };
        let key = landing_key(id, kind);
        if done || !self.landing_busy.insert(key.clone()) {
            return;
        }
        if !self.link.land(id.to_string(), kind) {
            self.landing_busy.remove(&key);
        }
    }

    /// Records the daemon's answer. A 409 that says the work was already applied is the
    /// Applied line, not an error. Anything else stays under the action, and the action
    /// is the retry.
    pub fn record_landing(
        &mut self,
        id: &str,
        kind: LandingKind,
        result: Result<ConversationDispatch, LandingRefusal>,
    ) {
        self.landing_busy.remove(&landing_key(id, kind));
        match (kind, result) {
            (_, Ok(landed)) => {
                self.write_dispatch(landed);
                self.drop_notice(id, kind);
            }
            (LandingKind::Apply, Err(refusal)) if already_applied(&refusal.error) => {
                self.mark_applied(id);
                self.drop_notice(id, LandingKind::Apply);
            }
            (kind, Err(refusal)) => self.set_notice(id, kind, refusal.error),
        }
        self.refresh_dispatch_diff();
    }

    fn dispatch_ref(&self, id: &str) -> Option<&ConversationDispatch> {
        let selected = if matches!(self.page, Page::BotInbox(_)) {
            self.bot_inbox.as_ref().and_then(|(_, result)| result.as_ref())
                .and_then(|result| result.as_ref().ok())
                .and_then(|inbox| inbox.completions.iter().find(|row| row.dispatch.id == id))
                .map(|row| &row.dispatch)
        } else if self.page == Page::Home {
            self.briefing.as_ref().and_then(|result| result.as_ref().ok())
                .and_then(|briefing| briefing.completed.iter().find(|row| row.dispatch.id == id))
                .map(|row| &row.dispatch)
        } else {
            None
        };
        selected.or_else(|| self.snapshot
            .captains
            .iter()
            .flat_map(|captain| &captain.threads)
            .find_map(|thread| thread.live.dispatches.get(id))
            .or_else(|| {
                self.snapshot
                    .home
                    .changed_dispatches
                    .iter()
                    .find(|dispatch| dispatch.id == id)
            }))
            .or_else(|| self.briefing.as_ref().and_then(|result| result.as_ref().ok())
                .and_then(|briefing| briefing.completed.iter().find(|row| row.dispatch.id == id))
                .map(|row| &row.dispatch))
            .or_else(|| self.bot_inbox.as_ref().and_then(|(_, result)| result.as_ref())
                .and_then(|result| result.as_ref().ok())
                .and_then(|inbox| inbox.completions.iter().find(|row| row.dispatch.id == id))
                .map(|row| &row.dispatch))
    }

    fn dispatch_of(&self, id: &str) -> Option<ConversationDispatch> {
        self.dispatch_ref(id).cloned()
    }

    fn write_dispatch(&mut self, mut landed: ConversationDispatch) {
        let id = landed.id.clone();
        let merge = |held: &ConversationDispatch, landed: &mut ConversationDispatch| {
            if landed.result.is_none() {
                landed.result.clone_from(&held.result);
            }
            if landed.state.is_empty() {
                landed.state.clone_from(&held.state);
            }
            if landed.assignment.is_empty() {
                landed.assignment.clone_from(&held.assignment);
            }
            if landed.at.is_empty() {
                landed.at.clone_from(&held.at);
            }
            if landed.cost.is_empty() {
                landed.cost.clone_from(&held.cost);
            }
            if landed.duration_ms.is_none() {
                landed.duration_ms = held.duration_ms;
            }
            if landed.thread.is_none() {
                landed.thread.clone_from(&held.thread);
            }
        };
        for captain in &mut self.snapshot.captains {
            for thread in &mut captain.threads {
                if let Some(held) = thread.live.dispatches.get_mut(&id) {
                    merge(held, &mut landed);
                    *held = landed.clone();
                }
            }
        }
        if let Some(held) = self.snapshot.home.changed_dispatches.iter_mut().find(|dispatch| dispatch.id == id) {
            merge(held, &mut landed);
            *held = landed.clone();
        }
        if let Some(work) = self.snapshot.home_works.iter_mut().find(|work| work.work.as_deref() == Some(id.as_str()))
            && let Some(dispatch) = work.dispatch.as_mut()
        {
            merge(dispatch, &mut landed);
            *dispatch = landed.clone();
        }
        self.settle_notice(&id);
    }

    fn mark_applied(&mut self, id: &str) {
        for captain in &mut self.snapshot.captains {
            for thread in &mut captain.threads {
                if let Some(held) = thread.live.dispatches.get_mut(id) {
                    held.applied = true;
                }
            }
        }
        if let Some(held) = self.snapshot.home.changed_dispatches.iter_mut().find(|dispatch| dispatch.id == id) {
            held.applied = true;
        }
        if let Some(work) = self.snapshot.home_works.iter_mut().find(|work| work.work.as_deref() == Some(id))
            && let Some(held) = work.dispatch.as_mut()
        {
            held.applied = true;
        }
        self.drop_notice(id, LandingKind::Apply);
    }

    fn set_notice(&mut self, id: &str, kind: LandingKind, error: String) {
        let notice = self.landing_notices.entry(id.to_string()).or_default();
        match kind {
            LandingKind::Apply => notice.apply = Some(error),
            LandingKind::Draft => notice.pull = Some(error),
        }
    }

    fn drop_notice(&mut self, id: &str, kind: LandingKind) {
        let Some(notice) = self.landing_notices.get_mut(id) else { return };
        match kind {
            LandingKind::Apply => notice.apply = None,
            LandingKind::Draft => notice.pull = None,
        }
        if notice.apply.is_none() && notice.pull.is_none() {
            self.landing_notices.remove(id);
        }
    }

    /// A poll does not carry refusals. Drop one whose dispatch has since landed,
    /// and drop one whose dispatch is no longer in the conversation.
    fn settle_notices(&mut self) {
        let ids: Vec<String> = self.landing_notices.keys().cloned().collect();
        for id in ids {
            self.settle_notice(&id);
        }
    }

    /// A landing the daemon has since confirmed needs no refusal under it.
    fn settle_notice(&mut self, id: &str) {
        let Some(dispatch) = self.dispatch_of(id) else {
            self.landing_notices.remove(id);
            return;
        };
        if dispatch.applied {
            self.drop_notice(id, LandingKind::Apply);
        }
        if dispatch.pull.is_some() {
            self.drop_notice(id, LandingKind::Draft);
        }
    }

    /// One read of the latest public release, off the frame. A scene run does not
    /// ask: the fixture is the window, not a build the person is updating.
    pub fn start_update_check(&mut self) {
        if self.fixture || self.update_started {
            return;
        }
        self.update_started = true;
        let index = Arc::clone(&self.releases);
        let inbox = Arc::clone(&self.update_inbox);
        let wake = Arc::clone(&self.link.wake);
        thread::spawn(move || {
            let event = match monkey_app::release::check(env!("CARGO_PKG_VERSION"), index.as_ref())
            {
                Ok(monkey_app::release::UpdateCheck::Quiet) => UpdateEvent::Quiet,
                Ok(monkey_app::release::UpdateCheck::Ask(offer)) => UpdateEvent::Ask(offer),
                Err(monkey_app::release::ReleaseError::Unreachable(_)) => UpdateEvent::Unreachable(
                    "Could not check for an update. The network is down.".to_string(),
                ),
                Err(_) => UpdateEvent::Unreachable("Could not check for an update.".to_string()),
            };
            deliver_update(inbox, wake, event);
        });
    }

    /// Downloads the release the ask named, checks the checksum, and stops.
    /// Does not replace the running binary. A second press while that runs is ignored.
    pub fn accept_update(&mut self) {
        let UpdateNotice::Ask(offer) = &self.update else {
            return;
        };
        let tag = offer.tag.clone();
        self.update = UpdateNotice::Staging;
        let index = Arc::clone(&self.releases);
        let inbox = Arc::clone(&self.update_inbox);
        let wake = Arc::clone(&self.link.wake);
        thread::spawn(move || {
            let dest = monkey_app::release::stage_directory(&tag);
            let event = match monkey_app::release::answer(
                monkey_app::release::Choice::Accept,
                index.as_ref(),
                &dest,
            ) {
                Ok(monkey_app::release::Answered::Ready { path }) => UpdateEvent::Ready(path),
                Ok(monkey_app::release::Answered::Declined) => UpdateEvent::Quiet,
                Err(monkey_app::release::StageError::Checksum) => UpdateEvent::Refused(
                    "The checksum did not match. Nothing was installed.".to_string(),
                ),
                Err(monkey_app::release::StageError::Unreachable(_)) => UpdateEvent::Refused(
                    "Could not download the release. The network is down. Nothing was installed."
                        .to_string(),
                ),
                Err(_) => UpdateEvent::Refused(
                    "Could not download the release. Nothing was installed.".to_string(),
                ),
            };
            deliver_update(inbox, wake, event);
        });
    }

    /// Turns the ask down. The use case fetches nothing and writes nothing.
    pub fn decline_update(&mut self) {
        if !matches!(self.update, UpdateNotice::Ask(_)) {
            return;
        }
        let _ = monkey_app::release::answer(
            monkey_app::release::Choice::Decline,
            self.releases.as_ref(),
            &std::env::temp_dir(),
        );
        self.update = UpdateNotice::None;
    }

    pub fn dismiss_update(&mut self) {
        self.update = UpdateNotice::None;
    }

    fn apply_update(&mut self) -> bool {
        let Some(event) = self.update_inbox.lock().expect("update inbox").take() else {
            return false;
        };
        let next = match event {
            UpdateEvent::Quiet => {
                if !matches!(self.update, UpdateNotice::None) {
                    return false;
                }
                UpdateNotice::None
            }
            UpdateEvent::Unreachable(message) => UpdateNotice::Unreachable { message },
            UpdateEvent::Ask(offer) => {
                if !matches!(self.update, UpdateNotice::None) {
                    return false;
                }
                UpdateNotice::Ask(offer)
            }
            UpdateEvent::Ready(path) => UpdateNotice::Ready { path },
            UpdateEvent::Refused(message) => UpdateNotice::Refused { message },
        };
        if self.update == next {
            return false;
        }
        self.update = next;
        true
    }

    pub fn start_bootstrap(&mut self) {
        self.setup_loading = true;
        self.setup_error = None;
        self.link.setup_request(SetupRequest::Bootstrap);
    }

    /// Opens Settings, keeping the conversation the person was reading: a rerun started here
    /// leaves back to it, and the person is not moved out of a conversation they chose.
    pub fn open_settings(&mut self) {
        if self.page != Page::Settings {
            self.setup_from = Some((self.page.clone(), self.thread.clone()));
        }
        self.engine_error = None;
        self.goto(Page::Settings);
        self.refresh_doctor();
        self.refresh_route();
    }

    /// Starts one `GET /doctor` read. Nothing is requested while a read is already in
    /// flight, and no timer or poll ever repeats it.
    pub fn refresh_doctor(&mut self) -> bool {
        if self.doctor.loading {
            return false;
        }
        self.doctor.loading = true;
        self.doctor.error = None;
        self.link.read_doctor();
        true
    }

    pub fn toggle_doctor_skipped(&mut self) {
        self.doctor.show_skipped = !self.doctor.show_skipped;
    }

    pub fn toggle_doctor_onboarding(&mut self) {
        self.doctor.onboarding_open = !self.doctor.onboarding_open;
    }

    /// Starts one `GET /config/route` read. Nothing is requested while a read is already in
    /// flight, and no timer or poll ever repeats it.
    pub fn refresh_route(&mut self) -> bool {
        if self.route.loading {
            return false;
        }
        self.route.loading = true;
        self.route.error = None;
        self.link.read_route();
        true
    }

    fn apply_route(&mut self) -> bool {
        let Some(result) = self.link.take_route() else {
            return false;
        };
        self.route.loading = false;
        match result {
            Ok(value) => match crate::route::RouteReading::from_json(&value) {
                Ok(reading) => {
                    self.route.reading = Some(reading);
                    self.route.error = None;
                }
                Err(error) => {
                    self.route.reading = None;
                    self.route.error = Some(error);
                }
            },
            Err(error) => {
                self.route.reading = None;
                self.route.error = Some(error);
            }
        }
        true
    }

    fn apply_doctor(&mut self) -> bool {
        let Some(result) = self.link.take_doctor() else {
            return false;
        };
        self.doctor.loading = false;
        match result {
            Ok(value) => match crate::doctor::Report::from_json(&value) {
                Ok(report) => {
                    if !report.summary.ok
                        && self.setup.as_ref().is_some_and(|flow| !flow.rerun)
                    {
                        self.doctor.onboarding_open = true;
                    }
                    self.doctor.report = Some(report);
                    self.doctor.error = None;
                }
                Err(error) => {
                    self.doctor.report = None;
                    self.doctor.error = Some(error);
                }
            },
            Err(error) => {
                self.doctor.report = None;
                self.doctor.error = Some(error);
            }
        }
        true
    }

    /// Escape on a Settings rerun is the Cancel button: leave, and write nothing.
    pub fn cancel_setup_rerun(&mut self) {
        if !self.setup.as_ref().is_some_and(|flow| flow.rerun) {
            return;
        }
        if let Some(flow) = &mut self.setup {
            flow.request_cancel();
        }
        self.dispatch_setup();
    }

    pub fn restart_setup(&mut self) {
        if !self.setup_loading {
            self.setup_loading = true;
            self.setup_error = None;
            self.link.setup_request(SetupRequest::Restart);
        }
    }

    /// The focus the open step owes the window: the first field with nothing in it, so the
    /// focus mark shows where typing goes the moment a step appears.
    pub fn take_setup_focus(&mut self) -> Option<&'static str> {
        self.setup.as_mut().and_then(|flow| flow.take_focus())
    }

    fn apply_setup(&mut self) -> bool {
        let result = self.link.setup_results.lock().expect("setup results lock").pop_front();
        let Some(result) = result else { return false };
        match result {
            SetupResult::Bootstrap(result) => {
                self.setup_loading = false;
                match result {
                    Ok((bootstrap, config)) => {
                        self.absorb_engine(&config);
                        match crate::onboarding::Step::from_bootstrap(&bootstrap) {
                            Ok(crate::onboarding::Step::Configured) => { self.setup = None; self.page = Page::Home; }
                            Ok(_) => match crate::onboarding::Flow::new(&bootstrap, &config, false) {
                                Ok(flow) => {
                                    self.engine = flow.engine_config.clone();
                                    self.setup = Some(flow);
                                    self.refresh_doctor();
                                }
                                Err(error) => self.setup_error = Some(error.into()),
                            },
                            Err(error) => self.setup_error = Some(error.into()),
                        }
                    }
                    Err(error) => self.setup_error = Some(error.message().into()),
                }
            }
            SetupResult::Restart(result) => {
                self.setup_loading = false;
                match result {
                    Ok(reply) => {
                        self.absorb_engine(&reply["config"]);
                        match crate::onboarding::Flow::new(&reply, &reply["config"], true) {
                            Ok(flow) => {
                                self.engine = flow.engine_config.clone();
                                self.setup = Some(flow);
                            }
                            Err(error) => self.setup_error = Some(error.into()),
                        }
                    }
                    Err(error) => self.setup_error = Some(error.message().into()),
                }
            }
            SetupResult::Action(action, result) => {
                let mut completed_project = false;
                if let Some(flow) = &mut self.setup {
                    match result {
                        Ok(reply) => match flow.saved(&action, &reply) {
                            Ok(()) if matches!(action, crate::onboarding::Action::Project(_)) => {
                                completed_project = true;
                            }
                            Ok(()) => {}
                            Err(error) => flow.failed(crate::onboarding::Failure { field: None, reason: error.into() }),
                        },
                        Err(error) => flow.failed(error),
                    }
                    self.engine = flow.engine_config.clone();
                    self.engine_settings.sync(&self.engine);
                } else if matches!(action, crate::onboarding::Action::SaveEngineSettings(_)) {
                    self.engine_settings.saving = false;
                    match result {
                        Ok(reply) => {
                            self.engine_error = None;
                            self.absorb_engine(&reply);
                            self.engine_settings.saved = true;
                        }
                        Err(error) => self.engine_settings.failed(error),
                    }
                } else if matches!(action, crate::onboarding::Action::SelectEngine { .. }) {
                    self.engine_busy = None;
                    match result {
                        Ok(reply) => {
                            self.engine_error = None;
                            self.absorb_engine(&reply);
                        }
                        Err(error) => self.engine_error = Some(error),
                    }
                }
                if completed_project {
                    self.setup = None;
                    self.page = Page::Home;
                    self.link.refresh();
                }
            }
        }
        true
    }

    fn dispatch_setup(&mut self) {
        let Some(action) = self.setup.as_mut().and_then(|flow| flow.take_action()) else { return };
        match action {
            crate::onboarding::Action::Cancel | crate::onboarding::Action::Complete => {
                let rerun = self.setup.as_ref().is_some_and(|flow| flow.rerun);
                self.setup = None;
                // A rerun was entered from somewhere: leaving puts the person back there. A
                // first run was entered from nothing, and Home is where a configured window
                // starts.
                match (rerun, self.setup_from.take()) {
                    (true, Some((page, thread))) => {
                        if page == Page::Thread {
                            self.open_thread(&thread);
                        } else {
                            self.thread = thread;
                            self.goto(page);
                        }
                    }
                    _ => self.page = Page::Home,
                }
                self.link.refresh();
            }
            action => self.link.setup_request(SetupRequest::Action(action)),
        }
    }

    pub fn sync_avatars(&mut self) {
        self.avatars.retain(|id, (at, _)| {
            self.snapshot.bots.iter().any(|bot| {
                bot.id == *id && bot.avatar.as_ref().is_some_and(|avatar| avatar.at == *at)
            })
        });
        self.avatar_ready.retain(|id| self.avatars.contains_key(id));
        for bot in &self.snapshot.bots {
            if let Some(avatar) = &bot.avatar
                && !self.avatars.contains_key(&bot.id)
            {
                self.avatars.insert(
                    bot.id.clone(),
                    (avatar.at.clone(), self.avatar_cache.load(Arc::clone(&avatar.bytes))),
                );
            }
        }
    }

    /// Records the commit's reduced-motion preference from the window environment.
    pub fn set_view_reduced_motion(&self, reduced_motion: bool) {
        self.view_reduced_motion.set(reduced_motion);
    }

    pub fn view_reduced_motion(&self) -> bool {
        self.view_reduced_motion.get()
    }

    /// A bot's portrait slot: the list-order assignment when the daemon names the bot, else
    /// the id's own hash slot for a bot that arrived ahead of the list.
    fn avatar_index(&self, id: &str) -> usize {
        let bots = &self.snapshot.bots;
        if let Some(position) = bots.iter().position(|bot| bot.id == id) {
            return crate::avatars::assign_portraits(bots.iter().map(|bot| bot.id.as_str()))
                .get(position)
                .copied()
                .unwrap_or_else(|| crate::avatars::portrait_index(id));
        }
        crate::avatars::portrait_index(id)
    }

    /// One pool portrait, decoded on first draw: animations over a 1 MiB decoded frame set
    /// stream (frame 0, encoded bytes and at most two decoded frames retained), and the still
    /// variant decodes only the composited first frame.
    fn default_avatar(&self, index: usize, reduced_motion: bool) -> &rune::Image {
        let bytes = crate::avatars::PORTRAITS[index];
        if reduced_motion {
            self.default_stills[index].get_or_init(|| {
                self.avatar_cache.load_with_limits(
                    Arc::<[u8]>::from(bytes),
                    rune::ImageLimits::new().with_first_frame_only(true),
                )
            })
        } else {
            self.default_avatars[index].get_or_init(|| {
                self.avatar_cache.load_with_limits(
                    Arc::<[u8]>::from(bytes),
                    rune::ImageLimits::new()
                        .with_stream_animations_over(PORTRAIT_ANIMATION_STREAM_OVER),
                )
            })
        }
    }

    pub fn avatar_image(&self, id: &str) -> &rune::Image {
        self.avatar_image_for(id, false)
    }

    /// A bot's portrait: a custom portrait the daemon supplied stays; otherwise the bot's
    /// assigned pool GIF, or its first-frame still when motion is reduced.
    pub fn avatar_image_for(&self, id: &str, reduced_motion: bool) -> &rune::Image {
        if let Some((_, image)) = self.avatars.get(id) {
            return image;
        }
        self.default_avatar(self.avatar_index(id), reduced_motion)
    }

    pub fn generate_avatar(&mut self, bot: &str) {
        self.avatar_errors.remove(bot);
        self.link.generate_avatar(bot.to_string());
    }

    /// Advances the fixture's engine to `clock`, consuming every cue whose time has come.
    /// True when anything arrived — the frame draws again. Only a scripted run drives the
    /// clock this way; a plain `--snap` holds the scene's still frame, and in a real run the
    /// link's snapshot refresh plays this exact role instead.
    pub fn advance(&mut self, clock: f64) -> bool {
        self.clock = clock.max(self.clock);
        let mut changed = false;
        if self
            .copied_entry
            .as_ref()
            .is_some_and(|copied| self.clock >= copied.until)
        {
            self.copied_entry = None;
            changed = true;
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|toast| !toast.paused() && self.clock >= toast.until)
        {
            self.toast = None;
            changed = true;
        }
        if self.scripted
            && let Some(mut cues) = self.cues.take()
        {
            while let Some(step) = cues.steps.get(cues.next) {
                if self.clock < cues.offset + step.at {
                    break;
                }
                cues.next += 1;
                self.act(&cues, &step.act);
                changed = true;
            }
            self.cues = Some(cues);
        }
        let paced = self.pace_streams(self.clock);
        changed || paced
    }

    /// The scripted scenes' way to build a mid-flight state without waiting on a clock: run
    /// every cue up to `until` at once. Cues beyond it stay held, so a scripted run can drive
    /// the remainder from where the scene leaves off.
    pub fn run_cues_until(&mut self, until: f64) {
        let Some(mut cues) = self.cues.take() else {
            return;
        };
        while let Some(step) = cues.steps.get(cues.next) {
            if until < step.at {
                break;
            }
            cues.next += 1;
            self.act(&cues, &step.act);
        }
        self.cues = Some(cues);
    }

    /// One cue's arrival, written the way the daemon will write it over the wire: into the
    /// thread's live entry, growing downward, never touching what is above it.
    /// One cue's arrival, written the way the daemon will write it over the wire: into the
    /// thread's live entry, growing downward, never touching what is above it. The captain's
    /// rollup rides along, the way `GET /live` will answer it one poll with.
    fn act(&mut self, cues: &Cues, act: &Act) {
        let mut found = None;
        for (captain_at, captain) in self.snapshot.captains.iter_mut().enumerate() {
            for (thread_at, thread) in captain.threads.iter_mut().enumerate() {
                if thread.id == cues.thread {
                    found = Some((captain_at, thread_at));
                    break;
                }
            }
        }
        let Some((captain_at, thread_at)) = found else {
            return;
        };
        let thread = &mut self.snapshot.captains[captain_at].threads[thread_at];
        match act {
            Act::Open(words) => {
                thread.live.state = TurnState::Working;
                thread.live.entry = cues.entry.clone();
                thread.entries.push(EntryView {
                    id: cues.entry.clone(),
                    role: "captain".to_string(),
                    parts: vec![PartView::Text(words.to_string())],
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                });
                self.snapshot.captains[captain_at].turn = TurnState::Working;
            }
            Act::Stream(chunk) => {
                if let Some(part) = thread.entries
                    .iter_mut()
                    .rev()
                    .find(|entry| entry.id == cues.entry)
                    .and_then(|entry| entry.parts.last_mut())
                {
                    if let PartView::Text(held) = part {
                        held.push(' ');
                        held.push_str(chunk);
                    } else {
                        thread
                            .entries
                            .last_mut()
                            .expect("the live entry exists")
                            .parts
                            .push(PartView::Text(chunk.to_string()));
                    }
                }
            }
            Act::Tool(command) => {
                thread
                    .entries
                    .last_mut()
                    .expect("the live entry exists")
                    .parts
                    .push(PartView::Tool {
                        // A scene's call has no wire id: nothing asks one for more output.
                        call: String::new(),
                        name: String::new(),
                        command: command.to_string(),
                        output: Vec::new(),
                        done: false,
                        exit_code: None, duration_ms: None,
                        status: None,
                    });
            }
            Act::Out(lines) => {
                let last = thread
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|entry| entry.id == cues.entry);
                let tool = last
                    .expect("the live entry exists")
                    .parts
                    .iter_mut()
                    .rev()
                    .find(|part| matches!(part, PartView::Tool { .. }));
                if let Some(PartView::Tool { output, .. }) = tool {
                    output.extend(lines.iter().map(|line| line.to_string()));
                }
            }
            Act::EndTool => {
                let tool = thread
                    .entries
                    .last_mut()
                    .expect("the live entry exists")
                    .parts
                    .iter_mut()
                    .rev()
                    .find(|part| matches!(part, PartView::Tool { .. }));
                if let Some(PartView::Tool { done, .. }) = tool {
                    *done = true;
                }
            }
            Act::Settle => {
                thread.live.state = TurnState::Idle;
                self.snapshot.captains[captain_at].turn = TurnState::Idle;
                // The live entry stays bound: its keys, width and place survive the settling
                // and its activity mark simply stops.
            }
        }
    }

    /// The id of the thread on screen (the working one when the script drives it).
    pub fn shown_thread_id(&self) -> String {
        self.shown_thread().map(|thread| thread.id.clone()).unwrap_or_default()
    }

    /// Answers an ask in place: the row keeps its place and records how it went — the
    /// person's answer, or a decline. Against the real daemon the record is written back
    /// through the answer route too; in a scene the fixture plays it.
    pub fn answer_ask(&mut self, id: &str, answer: &str) {
        if self.pending_ask_answers.contains(id) {
            return;
        }
        if !self.snapshot.asks.iter().any(|ask| ask.id == id) {
            let ask = self.bot_inbox.as_ref()
                .and_then(|(_, result)| result.as_ref())
                .and_then(|result| result.as_ref().ok())
                .and_then(|inbox| inbox.asks.iter().find(|row| row.actionable && row.ask.id == id))
                .map(|row| row.ask.clone());
            if let Some(ask) = ask {
                self.snapshot.asks.push(ask);
            }
        }
        self.dismiss_error();
        self.ask_failures.remove(id);
        let at = self.their_now();
        let decline = answer.eq_ignore_ascii_case("Deny") || answer.eq_ignore_ascii_case("Decline");
        let Some(ask) = self
            .snapshot
            .asks
            .iter_mut()
            .find(|ask| ask.id == id && ask.resolution == AskResolution::Open)
        else {
            return;
        };
        ask.resolution = if decline {
            AskResolution::Declined { at }
        } else {
            AskResolution::Answered {
                answer: answer.to_string(),
                at,
            }
        };
        // A proposal resolves with the ask it rides: accepting makes the bot, declining
        // makes nothing, and either way the record reads as the decision, not the verb.
        if let Some(proposal) = &mut ask.proposal {
            proposal.state = if decline {
                ProposalState::Dismissed
            } else {
                ProposalState::Accepted
            };
        }
        let thread = ask.thread.clone();
        for captain in self.snapshot.captains.iter_mut() {
            if captain.threads.iter().any(|known| known.id == thread) {
                captain.turn = TurnState::Idle;
                if let Some(known) = captain.threads.iter_mut().find(|known| known.id == thread) {
                    known.live.state = TurnState::Idle;
                }
            }
        }
        if !self.scripted {
            self.pending_ask_answers.insert(id.to_string());
            self.link.answer_ask(
                id.to_string(),
                (!decline).then(|| answer.to_string()),
                decline,
            );
        } else {
            self.cleared_home_asks.insert(id.to_string());
        }
    }

    pub fn answer_suggestion(&mut self, id: &str, answer: &str) {
        if self.pending_ask_answers.contains(id) {
            return;
        }
        self.dismiss_error();
        let Some(ask) = self.snapshot.asks.iter_mut()
            .find(|ask| ask.id == id && ask.resolution == AskResolution::Open) else { return };
        ask.resolution = AskResolution::Answered { answer: answer.to_string(), at: String::new() };
        if !self.scripted {
            self.pending_ask_answers.insert(id.to_string());
            self.link.answer_ask(id.to_string(), Some(answer.to_string()), false);
        } else {
            self.cleared_home_asks.insert(id.to_string());
        }
    }

    /// The clock the person reads when they answer now: the fixture's own clock, which is the
    /// same for every run of a scene, so trees and renders stay comparable.
    fn their_now(&self) -> String {
        let minutes = 14 + (self.clock / 60.0).floor() as i64;
        format!("10:{minutes:02}")
    }

    /// Expands or folds one tool output in place, by its part key.
    pub fn toggle_tool(&mut self, key: &str) {
        if self.expanded_tools.iter().any(|known| known == key) {
            self.expanded_tools.retain(|known| known != key);
        } else {
            self.expanded_tools.push(key.to_string());
        }
    }

    /// Whether a part of the shown entries is expanded to its whole tail.
    pub fn tool_expanded(&self, key: &str) -> bool {
        self.expanded_tools.iter().any(|known| known == key)
    }

    /// Opens or closes one live call's tail. Opening the first time asks the daemon for the
    /// output in full; a tail already fetched is never asked for twice.
    pub fn expand_live(&mut self, call: &str) {
        if self.expanded_live.iter().any(|known| known == call) {
            self.expanded_live.retain(|known| known != call);
            return;
        }
        self.expanded_live.push(call.to_string());
        if !self.live_outputs.contains_key(call) {
            if self.page == Page::Home {
                if let Some(bot) = self.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root)
                    && let Some(thread) = &bot.thread {
                    self.link.bot_tool_output(bot.id.clone(), thread.clone(), call.to_string());
                }
            } else {
                self.link.tool_output(call.to_string());
            }
        }
    }

    /// Whether the person has opened one live call.
    pub fn live_expanded(&self, call: &str) -> bool {
        self.expanded_live.iter().any(|known| known == call)
    }

    /// The whole output the daemon sent for one live call, when it has been asked for.
    pub fn live_output(&self, call: &str) -> Option<&[String]> {
        self.live_outputs.get(call).map(Vec::as_slice)
    }

    /// The open asks, in arrival order.
    pub fn open_asks(&self) -> Vec<&AskView> {
        self.snapshot
            .asks
            .iter()
            .filter(|ask| ask.resolution == AskResolution::Open)
            .collect()
    }

    /// The answered asks, in arrival order: the record of what the person allowed.
    pub fn answered_asks(&self) -> Vec<&AskView> {
        self.snapshot
            .asks
            .iter()
            .filter(|ask| ask.resolution != AskResolution::Open)
            .collect()
    }

    /// The thread an ask belongs to.
    pub fn ask_thread(&self, ask: &AskView) -> Option<&ThreadView> {
        self.snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|thread| thread.id == ask.thread)
    }

    /// The thread on screen, once the daemon has named its captains.
    pub fn shown_thread(&self) -> Option<&ThreadView> {
        if self.awaiting_root_thread {
            return None;
        }
        if matches!(self.page, Page::Home | Page::Triage) {
            let root = self.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root)?;
            let thread = root.thread.as_deref()?;
            return self.snapshot.captains.iter().find(|owner| owner.id == root.id)?
                .threads.iter().find(|known| known.id == thread);
        }
        self.snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|thread| thread.id == self.thread)
            .or_else(|| self.snapshot.captains.first()?.threads.first())
    }

    /// Whether any thread the window holds is streaming or has a work item in flight. The
    /// poll reads it to let streamed words and growing rows animate instead of landing whole.
    pub fn streaming(&self) -> bool {
        self.snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .any(|thread| {
                thread.live.streaming
                    || thread.live.works.iter().any(|work| work.streaming && !work.settled)
            })
            || self.stream_pace.values().any(|pace| pace.active)
    }

    /// Whether any paced reply still has characters left to reveal: the poll keeps frames
    /// coming at a character cadence while this holds.
    pub fn stream_pacing(&self) -> bool {
        self.stream_pace
            .values()
            .any(|pace| pace.active && pace.shown < pace.chars)
    }

    /// The prefix of a live row's streamed text currently on screen, or the whole text when
    /// the row has not started pacing yet (a still fixture, or text that was already there
    /// when the window opened it).
    pub fn paced_live_text(&self, thread: &str, row_key: &str, full: &str) -> String {
        let Some(pace) = self.stream_pace.get(&(thread.to_string(), row_key.to_string())) else {
            return full.to_string();
        };
        let prefix = char_prefix(&pace.target, pace.shown);
        if pace.shown < full.chars().count() && full.starts_with(prefix) {
            char_prefix(full, pace.shown).to_string()
        } else {
            full.to_string()
        }
    }

    /// The paced prefix of a stored entry's first text part while the streamed row that
    /// became it is still catching up; `None` when the entry should draw its settled text.
    pub fn paced_stored_text(&self, thread: &str, entry: &str, full: &str) -> Option<String> {
        let key = format!("entry-{entry}");
        let pace = self.stream_pace.get(&(thread.to_string(), key))?;
        let prefix = char_prefix(&pace.target, pace.shown);
        let full_chars = full.chars().count();
        (pace.shown < full_chars && full.starts_with(prefix))
            .then(|| char_prefix(full, pace.shown).to_string())
    }

    /// Reveals streamed reply text a character at a time at `now` on the frame clock. New
    /// rows start with the text already in hand shown whole so a mounted scene or a reopened
    /// thread is never blank; every later growth of the wire's text is revealed gradually.
    /// Returns true when the visible text or the set of paced rows changed.
    fn pace_streams(&mut self, now: f64) -> bool {
        if self.stream_pace.is_empty()
            && !self.shown_thread().is_some_and(|thread| {
                thread.live.streaming
                    || !thread.live.works.is_empty()
                    || !thread.live.text.trim().is_empty()
            })
        {
            return false;
        }
        let thread_id = self.shown_thread().map(|thread| thread.id.clone()).unwrap_or_default();

        // Snapshot what the live rows on screen say now, keyed the way the view keys them.
        let works = self.live_works();
        let mut live: Vec<(String, String)> = Vec::new();
        for (index, row) in works.iter().enumerate() {
            let base = live_work_key(row, index);
            let text = row
                .dispatch
                .as_ref()
                .and_then(|dispatch| dispatch.progress.as_ref())
                .map_or_else(|| row.text.clone(), |progress| progress.text.clone());
            live.push((base, text));
        }
        // A scripted or store-side live entry (the cues write into the transcript itself)
        // streams the same way: its row is the live entry while the wire says it is writing.
        if let Some(thread) = self.shown_thread()
            && thread.live.streaming
            && !thread.live.entry.is_empty()
        {
            let base = format!("entry-{}", thread.live.entry);
            if !live.iter().any(|(known, _)| known == &base)
                && let Some(entry) = thread.entries.iter().find(|entry| entry.id == thread.live.entry)
                && let Some(text) = entry_first_text(entry)
            {
                live.push((base, text.to_string()));
            }
        }
        // Stored entries whose streamed row has handed over: continue pacing their first
        // text part from the same position instead of snapping the remaining tail in.
        let mut stored: Vec<((String, String), String)> = Vec::new();
        for key in self.stream_pace.keys() {
            if key.0 != thread_id || live.iter().any(|(base, _)| base == &key.1) {
                continue;
            }
            let Some(entry_id) = key.1.strip_prefix("entry-") else {
                continue;
            };
            let Some(text) = self
                .snapshot
                .captains
                .iter()
                .flat_map(|captain| captain.threads.iter())
                .find(|thread| thread.id == key.0)
                .and_then(|thread| thread.entries.iter().find(|entry| entry.id == entry_id))
                .and_then(entry_first_text)
                .filter(|text| !text.is_empty())
            else {
                continue;
            };
            stored.push((key.clone(), text.to_string()));
        }

        let mut changed = false;
        let mut handled: Vec<(String, String)> = Vec::new();

        for (base, target) in &live {
            let key = (thread_id.clone(), base.clone());
            handled.push(key.clone());
            if let Some(pace) = self.stream_pace.get_mut(&key) {
                let was_active = pace.active;
                if target.is_empty() && pace.chars > 0 {
                    // Text cleared in flight: hold the pacing state (still active) for the
                    // stored entry to continue from rather than blanking or jumping it.
                    pace.last_seen = now;
                    continue;
                }
                pace.active = true;
                pace.last_seen = now;
                if !was_active {
                    let chars = target.chars().count();
                    if pace.shown != chars {
                        changed = true;
                    }
                    pace.target = target.clone();
                    pace.chars = chars;
                    pace.shown = chars;
                    pace.acc = 0.0;
                    pace.at = now;
                } else if advance_pace(pace, target, now) {
                    changed = true;
                }
            } else {
                let chars = target.chars().count();
                self.stream_pace.insert(
                    key,
                    StreamPace {
                        target: target.clone(),
                        chars,
                        shown: chars,
                        at: now,
                        acc: 0.0,
                        active: true,
                        last_seen: now,
                    },
                );
            }
        }

        for (key, text) in &stored {
            handled.push(key.clone());
            if let Some(pace) = self.stream_pace.get_mut(key) {
                let was_active = pace.active;
                pace.active = true;
                pace.last_seen = now;
                if !was_active {
                    let chars = text.chars().count();
                    if pace.shown != chars {
                        changed = true;
                    }
                    pace.target = text.clone();
                    pace.chars = chars;
                    pace.shown = chars;
                    pace.acc = 0.0;
                    pace.at = now;
                } else if advance_pace(pace, text, now) {
                    changed = true;
                }
            }
        }

        // Mark anything not seen this tick inactive; keep a pending row across the short
        // settle gap, then let it go.
        let mut expired = Vec::new();
        for (key, pace) in self.stream_pace.iter_mut() {
            if handled.contains(key) {
                continue;
            }
            // A pending row on this thread may be waiting out the settle gap before its stored
            // entry arrives: keep it active so it resumes from the same character, then let
            // it go once the hold window passes. A row on another thread is out of sight.
            if key.0 == thread_id
                && pace.shown < pace.chars
                && now - pace.last_seen <= LIVE_HOLD.as_secs_f64()
            {
                continue;
            }
            pace.active = false;
            if now - pace.last_seen > LIVE_HOLD.as_secs_f64() {
                expired.push(key.clone());
            }
        }
        for key in expired {
            if self.stream_pace.remove(&key).is_some() {
                changed = true;
            }
        }
        // Stored rows that have caught up are done: drop them so the settled entry draws its
        // untouched text and leaves no reveal state behind.
        let finished: Vec<(String, String)> = self
            .stream_pace
            .iter()
            .filter(|((thread, base), pace)| {
                thread == &thread_id
                    && base.starts_with("entry-")
                    && !live.iter().any(|(live_base, _)| live_base == base)
                    && pace.shown >= pace.chars
                    && pace.chars > 0
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in finished {
            if self.stream_pace.remove(&key).is_some() {
                changed = true;
            }
        }
        changed
    }

    /// The captain a thread belongs to.
    pub fn captain_of(&self, thread: &str) -> Option<&CaptainView> {
        self.snapshot
            .captains
            .iter()
            .find(|captain| captain.threads.iter().any(|known| known.id == thread))
    }

    /// Goes back to what needs the person, full-screen with both sidebars closed.
    pub fn go_home(&mut self) {
        self.rail_open = false;
        self.issues_open = false;
        self.issues_full = false;
        self.goto(Page::Home);
    }

    pub fn add_project(&mut self) {
        if self.project_adding { return; }
        let repo = self.project_repo.text.trim().to_string();
        let folder = self.project_folder.text.trim().to_string();
        if repo.is_empty() == folder.is_empty() {
            self.error = Some("Enter either a GitHub repository or a folder.".into());
            self.error_of_command = true;
            return;
        }
        self.dismiss_error();
        self.project_created_folder = None;
        self.project_adding = true;
        self.link.create_project(
            (!repo.is_empty()).then_some(repo),
            (!folder.is_empty()).then_some(folder),
        );
    }

    /// The window's front door, full-screen with both sidebars closed.
    pub fn home(&mut self) {
        self.go_home();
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

    /// Everything the captain is waiting on the person for: the engine's asks first — open
    /// ones and answered ones, in arrival order, because a row that has been answered keeps
    /// its place — then the stored plan at its gate, then every filing that still needs the
    /// person's eyes. An ask's row is its id; every other row's is its own words.
    pub fn waiting(&self) -> Vec<(&'static str, String)> {
        let mut rows = Vec::new();
        for ask in &self.snapshot.asks {
            rows.push((
                if ask.resolution == AskResolution::Open {
                    "ask"
                } else {
                    "ask-answered"
                },
                ask.id.clone(),
            ));
        }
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

    /// Everything still running under the shown captain: the crew its conversations have on
    /// the roster first — live machinery is closer to the moment than any filing — then its
    /// filings in progress. One line each.
    pub fn running(&self) -> Vec<String> {
        let mut rows: Vec<String> = Vec::new();
        let Some(captain) = self.shown_captain() else {
            return rows;
        };
        if self.shows_crew_roster() {
            for thread in &captain.threads {
                for entry in &thread.entries {
                    for part in &entry.parts {
                        if let PartView::Crew { name, line } = part {
                            let row = format!("{name} · {line}");
                            if !rows.contains(&row) {
                                rows.push(row);
                            }
                        }
                    }
                }
            }
        }
        rows.extend(
            self.issues_of(&captain.id)
                .filter(|issue| issue.status == Status::InProgress)
                .map(|issue| issue.title.clone()),
        );
        rows
    }

    /// Answers a waiting row in place: the row's own words quoted into the composer, on the
    /// captain's conversation, ready to send.
    pub fn answer(&mut self, what: &str) {
        let quote: String = what.chars().take(64).collect();
        if let Some(captain) = self.shown_captain() {
            let id = captain.id.clone();
            self.open_captain(&id);
        }
        self.draft = TextEdit::new(format!("On “{quote}” — "));
    }

    /// The inline answer a free-text Home card is holding, by ask id.
    pub fn home_ask_draft_mut(&mut self, ask: &str) -> &mut TextEdit {
        self.home_ask_drafts.entry(ask.to_string()).or_default()
    }

    /// Submits the inline answer a free-text Home card holds through the ask's own answer
    /// route. Blank text sends nothing; a refusal leaves the draft in place to retry.
    pub fn submit_home_ask_answer(&mut self, ask: &str) {
        let answer = self
            .home_ask_drafts
            .get(ask)
            .map(|draft| draft.text.trim().to_string())
            .unwrap_or_default();
        if answer.is_empty() {
            return;
        }
        self.answer_ask(ask, &answer);
    }

    /// Answers an ask by typing: the ask's own words quoted into the composer on the
    /// conversation the ask belongs to, ready to send. The wired route resolves the ask
    /// when that message arrives.
    pub fn answer_in_thread(&mut self, what: &str, thread: &str) {
        let quote: String = what.chars().take(64).collect();
        self.open_thread(thread);
        self.draft = TextEdit::new(format!("On “{quote}” — "));
    }

    /// Opens the conversation with a captain: its oldest thread is the page.
    pub fn open_captain(&mut self, id: &str) {
        let thread = self
            .snapshot
            .captains
            .iter()
            .find(|captain| captain.id == id)
            .and_then(|captain| captain.threads.first())
            .map(|thread| thread.id.clone());
        if let Some(thread) = thread {
            self.open_thread(&thread);
        } else {
            self.goto(Page::Thread);
        }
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

    /// Puts this conversation's draft, pending files and reply target away under `key`.
    fn stash_composer(&mut self, key: &str) {
        self.conversation_drafts.insert(key.to_string(), self.draft.clone());
        self.composer_extras.insert(
            key.to_string(),
            ComposerExtras {
                attachments: self.pending_attachments.clone(),
                reply_to: self.reply_to.clone(),
            },
        );
    }

    /// Returns the draft, pending files and reply target kept under `key`. The inline attach
    /// field closes on a switch so it never follows the person into another thread.
    fn load_composer(&mut self, key: &str) {
        self.draft = self.conversation_drafts.get(key).cloned().unwrap_or_default();
        let extras = self.composer_extras.get(key).cloned().unwrap_or_default();
        self.pending_attachments = extras.attachments;
        self.reply_to = extras.reply_to;
        self.attach_open = false;
        self.attach_path = TextEdit::default();
    }

    /// Moves to a page. The window keeps no history: the rail is always one click away.
    pub fn goto(&mut self, page: Page) {
        let changed_page = self.page != page;
        if changed_page {
            if matches!(self.page, Page::Home | Page::Thread | Page::BotInbox(_)) {
                let key = self.conversation_key();
                self.stash_composer(&key);
            }
            let next = match &page {
                Page::BotInbox(id) => format!("__inbox:{id}"),
                _ => "__home".to_string(),
            };
            self.load_composer(&next);
        }
        self.page = page;
        self.issues_full = false;
        self.pulls_scope_menu_open = false;
        self.close_issue_popover();
        self.sync_bot_inbox_watch();
        if changed_page {
            self.refresh_page_digest();
            self.refresh_page_digest_inbox();
        }
    }

    pub fn conversation_key(&self) -> String {
        match &self.page {
            Page::Thread => self.thread.clone(),
            Page::BotInbox(id) => format!("__inbox:{id}"),
            _ => "__home".to_string(),
        }
    }

    /// Whether the conversation's transcript is showing its bottom. A conversation not yet
    /// measured reads as at the bottom: the jump-to-latest control never flashes on mount.
    pub fn transcript_at_bottom(&self) -> bool {
        self.transcript_at_bottom
            .get(&self.conversation_key())
            .copied()
            .unwrap_or(true)
    }

    /// Records whether a conversation's transcript stands at its bottom; true when the
    /// reading changed and the view must rebuild.
    pub fn set_transcript_at_bottom(&mut self, key: &str, at_bottom: bool) -> bool {
        let previous = self.transcript_at_bottom.get(key).copied().unwrap_or(true);
        self.transcript_at_bottom.insert(key.to_string(), at_bottom);
        previous != at_bottom
    }

    /// Whether an entry's Copy control is showing its brief "Copied" state.
    pub fn copied_entry(&self, entry: &str) -> bool {
        self.copied_entry
            .as_ref()
            .is_some_and(|copied| copied.entry == entry && self.clock < copied.until)
    }

    /// Marks an entry as just copied: its Copy control says "Copied" for a brief moment.
    pub fn mark_copied(&mut self, entry: &str) {
        self.copied_entry = Some(CopiedEntry {
            entry: entry.to_string(),
            until: self.clock + COPIED_FEEDBACK.as_secs_f64(),
        });
    }

    /// Shows one quiet confirmation. A newer toast replaces the visible one and restarts the
    /// timer, so a quick pair of actions never stacks duplicate chrome.
    pub fn show_toast(&mut self, kind: ToastKind, message: impl Into<String>) {
        self.toast_next += 1;
        let lifetime = TOAST_LIFETIME.as_secs_f64();
        self.toast = Some(Toast {
            id: self.toast_next,
            kind,
            message: message.into(),
            until: self.clock + lifetime,
            remaining: lifetime,
            hovered: false,
            focused: false,
        });
    }

    pub fn toast(&self) -> Option<&Toast> {
        self.toast.as_ref()
    }

    pub fn toast_id(&self) -> Option<u64> {
        self.toast.as_ref().map(|toast| toast.id)
    }

    /// Dismisses the visible toast. True when one was showing, so a key handler can say it
    /// consumed Escape.
    pub fn dismiss_toast(&mut self) -> bool {
        self.toast.take().is_some()
    }

    fn set_toast_pause(&mut self, hovered: Option<bool>, focused: Option<bool>) -> bool {
        let clock = self.clock;
        let Some(toast) = self.toast.as_mut() else {
            return false;
        };
        let was = toast.paused();
        if let Some(inside) = hovered {
            toast.hovered = inside;
        }
        if let Some(within) = focused {
            toast.focused = within;
        }
        let now = toast.paused();
        if now == was {
            return false;
        }
        if now {
            toast.remaining = (toast.until - clock).max(0.0);
        } else {
            toast.until = clock + toast.remaining;
        }
        true
    }

    /// Pauses or resumes the visible toast's timer while the pointer is over it.
    pub fn toast_hover(&mut self, inside: bool) -> bool {
        self.set_toast_pause(Some(inside), None)
    }

    /// Pauses or resumes the visible toast's timer while keyboard focus is inside it.
    pub fn toast_focus(&mut self, within: bool) -> bool {
        self.set_toast_pause(None, Some(within))
    }

    /// How long until the visible toast dismisses on its own, or `None` when there is none or
    /// it is paused. The poll arms a wake for this so dismissal happens without an input.
    pub fn toast_remaining(&self) -> Option<Duration> {
        let toast = self.toast.as_ref()?;
        if toast.paused() {
            return None;
        }
        Some(Duration::from_secs_f64((toast.until - self.clock).max(0.0)))
    }

    /// Opens or closes the running/queued chip's real detail above the composer.
    pub fn toggle_live_chip(&mut self) {
        self.live_chip_open = !self.live_chip_open;
    }

    /// What the running/queued chip above the open conversation's composer can honestly say:
    /// the live state's working flag, the active `works[]` rows the window already draws and
    /// the queued count. `None` when the conversation has none of them. The detail names only
    /// those real rows and the queued count — the wire carries no per-message queue list.
    pub fn live_chip(&self) -> Option<LiveChip> {
        if self.page != Page::Thread {
            return None;
        }
        if self.issues_full && self.has_issue_surface() {
            return None;
        }
        let thread = self.shown_thread()?;
        let working = thread.live.state == TurnState::Working;
        let queued = thread.live.queued;
        let rows = self.live_works();
        let running = rows.iter().filter(|row| row.running).count();
        if !working && running == 0 && queued == 0 {
            return None;
        }
        let mut words = Vec::new();
        if running > 0 {
            words.push(format!("{running} running"));
        } else if working {
            words.push("Working".to_string());
        }
        if queued > 0 {
            words.push(format!("{queued} queued"));
        }
        let bot = self
            .shown_bot()
            .map(|bot| bot.name.trim().to_string())
            .filter(|name| !name.is_empty())
            .or_else(|| self.conversation_title());
        let mut details = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let mut meta = Vec::new();
            let label = if let Some(dispatch) = &row.dispatch {
                let bot_name = self
                    .snapshot
                    .bots
                    .iter()
                    .find(|bot| bot.id == dispatch.bot)
                    .map(|bot| bot.name.trim())
                    .filter(|name| !name.is_empty())
                    .unwrap_or(dispatch.bot.trim());
                if !dispatch.state.trim().is_empty() {
                    meta.push(dispatch_state_word(&dispatch.state).to_string());
                }
                if let Some(tool) = row.last_tool.as_deref().filter(|tool| !tool.trim().is_empty()) {
                    meta.push(tool.to_string());
                }
                if let Some(steps) = row.steps {
                    meta.push(format!("{steps} steps"));
                }
                let assignment = dispatch.assignment.trim();
                if !assignment.is_empty() {
                    format!("{bot_name} · {assignment}")
                } else if !dispatch.project.trim().is_empty() {
                    let project = self.project_name(&dispatch.project);
                    if bot_name.is_empty() || bot_name == project {
                        project
                    } else {
                        format!("{bot_name} · {project}")
                    }
                } else {
                    bot_name.to_string()
                }
            } else {
                let title = bot.clone().unwrap_or_else(|| "Conversation".to_string());
                match thread.live.state {
                    TurnState::Working => meta.push("working".to_string()),
                    TurnState::Waiting => meta.push("waiting".to_string()),
                    TurnState::Idle => {}
                }
                if let Some(tool) = row.last_tool.as_deref().filter(|tool| !tool.trim().is_empty()) {
                    meta.push(tool.to_string());
                }
                if let Some(steps) = row.steps {
                    meta.push(format!("{steps} steps"));
                }
                title
            };
            details.push(LiveChipDetail {
                key: row
                    .work
                    .clone()
                    .map(|id| format!("work-{id}"))
                    .unwrap_or_else(|| format!("turn-{index}")),
                label,
                meta: meta.join(" · "),
            });
        }
        if details.is_empty() && working {
            details.push(LiveChipDetail {
                key: "turn".to_string(),
                label: bot.unwrap_or_else(|| "Conversation".to_string()),
                meta: "working".to_string(),
            });
        }
        if queued > 0 {
            details.push(LiveChipDetail {
                key: "queued".to_string(),
                label: format!("{queued} queued messages"),
                meta: String::new(),
            });
        }
        Some(LiveChip {
            running,
            working,
            queued,
            label: words.join(" · "),
            details,
        })
    }

    pub fn open_thread(&mut self, id: &str) {
        if self.captain_of(id).is_none() {
            return;
        }
        if self.thread != id {
            self.live_chip_open = false;
        }
        if matches!(self.page, Page::Home | Page::Thread | Page::BotInbox(_)) {
            let key = self.conversation_key();
            self.stash_composer(&key);
        }
        if !self.conversation_tabs.iter().any(|known| known == id) {
            self.conversation_tabs.push(id.to_string());
        }
        self.conversation_scrolls.entry(id.to_string()).or_insert_with(|| rune::Live::new(-1.0));
        self.thread = id.to_string();
        self.load_composer(id);
        self.page = Page::Thread;
        self.issues_full = false;
        self.close_issue_popover();
        self.sync_bot_inbox_watch();
        self.seen_refused.retain(|(known, _)| known != id);
        let _ = self.note_thread_opened(id);
    }

    /// The daemon's unread reading for one thread, without the optimistic clear.
    pub fn daemon_unread(&self, thread: &str) -> crate::attention::Unread {
        self.snapshot
            .unread
            .get(thread)
            .copied()
            .unwrap_or_default()
            .normalized()
    }

    /// The last entry on a loaded thread: the one shown at the bottom of its transcript.
    fn thread_last_entry_id(&self, thread: &str) -> String {
        self.snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|known| known.id == thread)
            .and_then(|known| known.entries.last())
            .map(|entry| entry.id.clone())
            .unwrap_or_default()
    }

    /// The revision of a thread's unread reading: what a seen mark clears. New activity moves
    /// the last entry, the count or Home's last clock, so the badge returns and a later open
    /// sends a fresh mark.
    pub fn unread_signature(&self, thread: &str) -> String {
        let last_at = self
            .snapshot
            .home
            .threads
            .iter()
            .find(|brief| brief.id == thread)
            .map(|brief| brief.last_at.as_str())
            .unwrap_or_default();
        crate::attention::unread_signature(
            self.daemon_unread(thread),
            &self.thread_last_entry_id(thread),
            last_at,
        )
    }

    /// What the person sees for one thread: the daemon's reading, cleared only while the
    /// exact revision they opened is in flight to the seen endpoint.
    pub fn thread_unread(&self, thread: &str) -> crate::attention::Unread {
        let daemon = self.daemon_unread(thread);
        if !daemon.is_unread() {
            return crate::attention::Unread::default();
        }
        let signature = self.unread_signature(thread);
        if self
            .seen_in_flight
            .contains(&(thread.to_string(), signature))
        {
            return crate::attention::Unread::default();
        }
        daemon
    }

    /// One bot's unread roll-up across every thread it owns or speaks in: unread if any is,
    /// the counts summed so the rail's badge says how much landed.
    pub fn bot_unread(&self, bot: &str) -> crate::attention::Unread {
        let mut ids: Vec<String> = Vec::new();
        if let Some(known) = self.snapshot.bots.iter().find(|known| known.id == bot)
            && let Some(thread) = &known.thread
        {
            ids.push(thread.clone());
        }
        if let Some(captain) = self.snapshot.captains.iter().find(|captain| captain.id == bot) {
            ids.extend(captain.threads.iter().map(|thread| thread.id.clone()));
        }
        ids.extend(
            self.snapshot
                .home
                .threads
                .iter()
                .filter(|brief| brief.bot == bot)
                .map(|brief| brief.id.clone()),
        );
        ids.sort();
        ids.dedup();
        let mut unread = false;
        let mut count = 0;
        for id in ids {
            let reading = self.thread_unread(&id);
            if reading.is_unread() {
                unread = true;
                count += reading.count;
            }
        }
        crate::attention::Unread::new(unread, count)
    }

    /// The bot whose route owns a thread, as the snapshot names it.
    fn thread_owner(&self, thread: &str) -> Option<String> {
        self.snapshot
            .captains
            .iter()
            .find(|captain| captain.threads.iter().any(|known| known.id == thread))
            .map(|captain| captain.id.clone())
            .or_else(|| {
                self.snapshot
                    .home
                    .threads
                    .iter()
                    .find(|brief| brief.id == thread && !brief.bot.trim().is_empty())
                    .map(|brief| brief.bot.clone())
            })
            .or_else(|| {
                self.snapshot
                    .bots
                    .iter()
                    .find(|bot| bot.thread.as_deref() == Some(thread))
                    .map(|bot| bot.id.clone())
            })
            .filter(|bot| !bot.trim().is_empty())
    }

    /// Marks a thread seen when the person opens it, and again when new entries render while
    /// it is the conversation on screen. Only an unread thread posts, only once per unread
    /// revision while that mark is in flight, and nothing here runs on a frame: an unrelated
    /// update never repeats the call. A thread that gains new activity after the mark has a
    /// new revision and reads unread again until the newer entries are seen.
    fn note_thread_opened(&mut self, thread: &str) -> bool {
        if self.fixture || self.scripted {
            return false;
        }
        if !self.daemon_unread(thread).is_unread() {
            return false;
        }
        let Some(bot) = self.thread_owner(thread) else {
            return false;
        };
        let signature = self.unread_signature(thread);
        let key = (thread.to_string(), signature.clone());
        if self.seen_in_flight.contains(&key) || self.seen_refused.contains(&key) {
            return false;
        }
        let entry = self.thread_last_entry_id(thread);
        let sent = self.link.mark_seen(
            bot,
            thread.to_string(),
            (!entry.is_empty()).then_some(entry),
            signature.clone(),
        );
        if sent {
            self.seen_in_flight.insert(key);
        }
        sent
    }

    pub fn close_thread_tab(&mut self, id: &str) {
        let Some(index) = self.conversation_tabs.iter().position(|known| known == id) else { return };
        self.conversation_tabs.remove(index);
        if self.page == Page::Thread && self.thread == id {
            if let Some(next) = self.conversation_tabs.get(index.min(self.conversation_tabs.len().saturating_sub(1))).cloned() {
                self.open_thread(&next);
            } else {
                self.goto(Page::Home);
            }
        }
    }

    /// One issue by its canonical key, accepting a bare id for legacy callers.
    pub fn issue_by_key(&self, key: &str) -> Option<&IssueView> {
        self.snapshot
            .issues
            .iter()
            .find(|issue| issue.matches_key(key))
    }

    /// Opens one issue: its canonical key when the daemon named one, else the key passed.
    /// The detail is read through `GET /issues/{project}/{issue}` beside the poll; a refusal
    /// keeps the list's copy and its words stay in the detail.
    pub fn open_issue(&mut self, key: &str) {
        let found = self.issue_by_key(key).cloned();
        let selected = found
            .as_ref()
            .map(IssueView::qualified)
            .unwrap_or_else(|| key.to_string());
        self.dispatch_diff = None;
        self.active_pull = None;
        self.selected_issue = Some(selected.clone());
        self.last_issue = Some(selected.clone());
        self.issues_open = true;
        self.close_issue_popover();
        self.issue_edit_error = None;
        self.issue_edit_busy = false;
        self.issue_comment = TextEdit::default();
        self.issue_comment_error = None;
        self.issue_comment_busy = false;
        self.issue_assignee_menu_open = false;
        self.issue_detail_error = None;
        if !self.fixture && !self.scripted {
            self.read_issue_detail(found.as_ref(), key, &selected);
        }
    }

    fn read_issue_detail(&self, found: Option<&IssueView>, key: &str, selected: &str) {
        if let Some(issue) = found {
            self.link
                .load_issue_detail(issue.project.clone(), issue.id.clone(), selected.to_string());
            return;
        }
        if let Some((project, issue)) = key.split_once('/')
            && !project.trim().is_empty()
            && !issue.trim().is_empty()
        {
            self.link.load_issue_detail(
                project.to_string(),
                issue.to_string(),
                selected.to_string(),
            );
        }
    }

    /// One open pull request pane by the URL it was opened from.
    pub fn pull(&self, url: &str) -> Option<&PullPane> {
        self.pulls.iter().find(|pane| pane.url == url)
    }

    /// Home's cached pull request status for one linked URL, when it has been read.
    pub fn home_pull(&self, url: &str) -> Option<&HomePullStatus> {
        self.home_pulls.get(url)
    }

    /// Reads each linked pull request on Home's Landing list once, per visible URL: a URL
    /// already cached — loaded, loading or refused — is never asked again here, and nothing
    /// starts a timer. Runs beside the ordinary poll like any other pull read.
    pub fn ensure_home_pulls(&mut self) {
        if !matches!(self.page, Page::Home | Page::BotInbox(_)) || self.fixture || self.daemon_offline {
            return;
        }
        let mut urls: Vec<String> = if self.page == Page::Home {
            self.completed_issues().into_iter().filter_map(|issue| issue.pull_request).collect()
        } else { Vec::new() };
        if self.page == Page::Home && let Some(Ok(briefing)) = &self.briefing {
            urls.extend(briefing.completed.iter().filter_map(|item| item.dispatch.pull.as_ref().map(|pull| pull.url.clone())));
        }
        if let Some((_, Some(Ok(inbox)))) = &self.bot_inbox {
            urls.extend(inbox.completions.iter().filter_map(|item| item.dispatch.pull.as_ref().map(|pull| pull.url.clone())));
        }
        for url in urls {
            if url.trim().is_empty() || self.home_pulls.contains_key(&url) {
                continue;
            }
            self.home_pulls.insert(
                url.clone(),
                HomePullStatus {
                    url: url.clone(),
                    loading: true,
                    ..HomePullStatus::default()
                },
            );
            self.link.load_home_pull(url);
        }
    }

    pub fn pull_mut(&mut self, url: &str) -> Option<&mut PullPane> {
        self.pulls.iter_mut().find(|pane| pane.url == url)
    }

    /// The pull request tab on screen, if the pane is showing one.
    pub fn shown_pull(&self) -> Option<&PullPane> {
        self.active_pull.as_deref().and_then(|url| self.pull(url))
    }

    /// Opens the global pull request list full width beside the rail. One read is asked for
    /// on open; the list never polls. The page it was opened from is kept for its return.
    pub fn open_pulls(&mut self, project: Option<&str>) {
        if self.page != Page::Pulls {
            self.pulls_from = Some(self.page.clone());
        }
        self.page = Page::Pulls;
        self.issues_full = false;
        self.close_issue_popover();
        self.pulls_scope = project
            .map(str::trim)
            .filter(|project| !project.is_empty())
            .map(str::to_string);
        self.pulls_closed = false;
        self.pulls_selected = None;
        self.pulls_folded.clear();
        self.pulls_empty_open = false;
        self.pulls_scope_menu_open = false;
        self.pulls_list = None;
        self.pulls_error = None;
        self.sync_bot_inbox_watch();
        self.request_pulls();
    }

    /// Returns from the global pull request list to the page it was opened from.
    pub fn close_pulls(&mut self) {
        self.pulls_scope_menu_open = false;
        if self.page == Page::Pulls {
            self.page = self.pulls_from.take().unwrap_or(Page::Home);
            self.sync_bot_inbox_watch();
        }
    }

    fn pulls_state_param(&self) -> Option<String> {
        self.pulls_closed.then(|| "closed".to_string())
    }

    fn request_pulls(&mut self) {
        self.pulls_loading = true;
        self.pulls_error = None;
        self.pulls_scope_menu_open = false;
        if self.fixture || self.scripted {
            self.pulls_loading = false;
            return;
        }
        self.link.load_pulls(self.pulls_scope.clone(), self.pulls_state_param());
    }

    /// Re-requests the current scope and state filter. No timer: only the person's press or
    /// a scope/state change asks again.
    pub fn refresh_pulls(&mut self) {
        if self.pulls_loading {
            return;
        }
        self.request_pulls();
    }

    /// Narrows the global list to one project, or all projects when `None`; asks again.
    pub fn set_pulls_scope(&mut self, project: Option<String>) {
        let project = project
            .map(|project| project.trim().to_string())
            .filter(|project| !project.is_empty());
        self.pulls_scope_menu_open = false;
        if self.pulls_scope == project {
            return;
        }
        self.pulls_scope = project;
        self.pulls_selected = None;
        self.pulls_folded.clear();
        self.pulls_empty_open = false;
        self.pulls_list = None;
        self.pulls_error = None;
        self.request_pulls();
    }

    /// Switches between open rows and recently closed/merged rows; asks the wire for
    /// `?state=closed` when the closed view is chosen.
    pub fn set_pulls_closed(&mut self, closed: bool) {
        if self.pulls_closed == closed {
            return;
        }
        self.pulls_closed = closed;
        self.pulls_selected = None;
        self.pulls_folded.clear();
        self.pulls_empty_open = false;
        self.pulls_list = None;
        self.pulls_error = None;
        self.request_pulls();
    }

    pub fn toggle_pulls_scope_menu(&mut self) {
        if self.pulls_scope_menu_open {
            self.pulls_scope_menu_open = false;
        } else {
            self.close_issue_popover();
            self.pulls_scope_menu_open = true;
        }
    }

    pub fn toggle_pulls_group(&mut self, group: PullGroup) {
        if self.pulls_folded.contains(&group) {
            self.pulls_folded.retain(|known| *known != group);
        } else {
            self.pulls_folded.push(group);
        }
    }

    pub fn pull_group_open(&self, group: PullGroup) -> bool {
        !self.pulls_folded.contains(&group)
    }

    pub fn toggle_pulls_empty_group(&mut self) {
        self.pulls_empty_open = !self.pulls_empty_open;
    }

    /// Records one `GET /pulls` answer. A stale answer for an older scope or state filter is
    /// dropped; a refusal keeps the previous list on screen beside its own words.
    pub fn record_pull_list_loaded(
        &mut self,
        project: Option<&str>,
        state: Option<&str>,
        result: Result<PullListView, String>,
    ) -> bool {
        if self.page != Page::Pulls
            || self.pulls_scope.as_deref() != project
            || self.pulls_state_param().as_deref() != state
        {
            return false;
        }
        self.pulls_loading = false;
        match result {
            Ok(list) => {
                if let Some(selected) = &self.pulls_selected
                    && !list.pulls.iter().any(|row| row.key() == *selected)
                {
                    self.pulls_selected = None;
                }
                self.pulls_list = Some(list);
                self.pulls_error = None;
            }
            Err(error) => self.pulls_error = Some(error),
        }
        true
    }

    /// The rows the global list draws in its current scope and state view, in wire order.
    pub fn filtered_pulls(&self) -> Vec<&PullListRow> {
        self.pulls_list
            .as_ref()
            .map(|list| {
                list.pulls
                    .iter()
                    .filter(|row| pull_matches_view(row, self.pulls_scope.as_deref(), self.pulls_closed))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The repository rows in the current scope, readable or not.
    pub fn filtered_pull_repos(&self) -> Vec<&PullRepoRow> {
        self.pulls_list
            .as_ref()
            .map(|list| {
                list.repos
                    .iter()
                    .filter(|repo| pull_repo_matches_scope(repo, self.pulls_scope.as_deref()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Repositories that could not be read: always rendered as honest error rows.
    pub fn unreadable_pull_repos(&self) -> Vec<&PullRepoRow> {
        self.filtered_pull_repos()
            .into_iter()
            .filter(|repo| !repo.readable)
            .collect()
    }

    /// Readable repositories with no rows in the current view: kept quiet in the footer.
    pub fn empty_pull_repos(&self) -> Vec<&PullRepoRow> {
        let rows = self.filtered_pulls();
        self.filtered_pull_repos()
            .into_iter()
            .filter(|repo| repo.readable)
            .filter(|repo| !rows.iter().any(|row| row.repo == repo.repo))
            .collect()
    }

    /// A 200 whose every repository is unreadable: typed degradation, not a generic failure.
    pub fn pulls_all_unreadable(&self) -> bool {
        let repos = self.filtered_pull_repos();
        !repos.is_empty() && repos.iter().all(|repo| !repo.readable)
    }

    /// Opens one global list row in the existing single-PR pane. Selecting the row is kept so
    /// the return to the list still marks it.
    pub fn open_pull_from_list(&mut self, url: &str, key: &str) {
        self.pulls_selected = Some(key.to_string());
        self.open_pull(url);
    }

    /// Opens a pull request in the side pane, reading its overview, checks and comments.
    pub fn open_pull(&mut self, url: &str) {
        let url = url.trim();
        if url.is_empty() {
            return;
        }
        let known = self.pulls.iter().any(|pane| pane.url == url);
        if !known {
            self.pulls.push(PullPane::new(url));
        }
        if self.page == Page::Pulls {
            self.page = self.pulls_from.take().unwrap_or(Page::Home);
            self.pulls_scope_menu_open = false;
        }
        if !matches!(self.page, Page::Home | Page::Thread) {
            self.go_home();
        }
        self.dispatch_diff = None;
        self.active_pull = Some(url.to_string());
        self.issues_open = true;
        self.close_issue_popover();
        if !known {
            self.read_pull(url);
        }
    }

    /// Re-reads one open pull request from the daemon.
    pub fn retry_pull(&mut self, url: &str) {
        self.read_pull(url);
    }

    fn read_pull(&mut self, url: &str) {
        let Some(pane) = self.pull_mut(url) else { return };
        pane.loading = true;
        pane.overview_error = None;
        pane.checks_error = None;
        pane.comments_error = None;
        self.link.load_pull(url.to_string());
    }

    /// Shows the issues list in the side pane.
    pub fn show_issue_list(&mut self) {
        self.active_pull = None;
        self.selected_issue = None;
        self.close_issue_popover();
        self.issue_edit_error = None;
        self.issue_edit_busy = false;
        self.issue_comment_error = None;
        self.issue_comment_busy = false;
        self.issue_assignee_menu_open = false;
        self.issue_detail_error = None;
    }

    /// Shows one issue in the side pane.
    pub fn show_issue(&mut self, id: &str) {
        let found = self.issue_by_key(id).cloned();
        let selected = found
            .as_ref()
            .map(IssueView::qualified)
            .unwrap_or_else(|| id.to_string());
        self.dispatch_diff = None;
        self.active_pull = None;
        self.selected_issue = Some(selected.clone());
        self.last_issue = Some(selected.clone());
        self.issues_open = true;
        self.close_issue_popover();
        self.issue_edit_error = None;
        self.issue_edit_busy = false;
        self.issue_comment = TextEdit::default();
        self.issue_comment_error = None;
        self.issue_comment_busy = false;
        self.issue_assignee_menu_open = false;
        self.issue_detail_error = None;
        if !self.fixture && !self.scripted {
            self.read_issue_detail(found.as_ref(), id, &selected);
        }
    }

    /// The issues the list shows: every project's, unless the pane is pinned to one.
    /// Legacy rows stamped with no project stay visible instead of disappearing.
    pub fn visible_issues(&self) -> Vec<&IssueView> {
        self.snapshot
            .issues
            .iter()
            .filter(|issue| match &self.issue_pin {
                Some(project) => issue.project == *project || issue.project.is_empty(),
                None => true,
            })
            .collect()
    }

    /// Whether the local search box holds anything worth matching.
    pub fn issue_search_query(&self) -> String {
        self.issue_search.text.trim().to_lowercase()
    }

    /// Whether a row survives the chip row's assignee filter and local search: its loaded
    /// title, id, qualified id, labels or project (id or display name). Client-side over the
    /// issues the daemon already sent; it is not a daemon query.
    pub fn issue_matches_filters(&self, issue: &IssueView) -> bool {
        if let Some(bot) = self.issue_assignee_filter.as_deref()
            && issue.assignee.as_deref() != Some(bot)
        {
            return false;
        }
        let query = self.issue_search_query();
        if query.is_empty() {
            return true;
        }
        let project_name = self.project_name(&issue.project).to_lowercase();
        issue.title.to_lowercase().contains(&query)
            || issue.id.to_lowercase().contains(&query)
            || issue.short_id().to_lowercase().contains(&query)
            || issue.qualified().to_lowercase().contains(&query)
            || issue.project.to_lowercase().contains(&query)
            || project_name.contains(&query)
            || issue
                .labels
                .iter()
                .any(|label| label.to_lowercase().contains(&query))
    }

    /// The rows the list draws after the pane's pin, the bot-assignee filter and the local
    /// search, in the daemon's order (no sort, no re-derivation here).
    pub fn filtered_issues(&self) -> Vec<&IssueView> {
        self.visible_issues()
            .into_iter()
            .filter(|issue| self.issue_matches_filters(issue))
            .collect()
    }

    /// Whether the chip row is narrowing the list at all.
    pub fn issue_filter_active(&self) -> bool {
        self.issue_assignee_filter.is_some() || !self.issue_search_query().is_empty()
    }

    /// Picks a bot-assignee filter, or `None` for All, and closes the menu.
    pub fn set_issue_assignee_filter(&mut self, bot: Option<String>) {
        self.issue_assignee_filter = bot;
        self.issue_assignee_menu_open = false;
    }

    /// Opens or closes the bot-assignee filter menu.
    pub fn toggle_issue_assignee_menu(&mut self) {
        self.issue_assignee_menu_open = !self.issue_assignee_menu_open;
    }

    /// Clears the bot-assignee filter and the local search, returning the list to All.
    pub fn clear_issue_filters(&mut self) {
        self.issue_assignee_filter = None;
        self.issue_search = TextEdit::default();
        self.issue_assignee_menu_open = false;
    }

    /// Clears a pinned project filter so the sidebar lists issues across every project.
    pub fn show_all_issue_projects(&mut self) {
        self.issue_pin = None;
        self.show_issue_list();
    }

    /// Whether the issues sidebar can be drawn at all.
    pub fn has_issue_surface(&self) -> bool {
        self.snapshot.project.is_some() || !self.snapshot.issues.is_empty()
    }

    /// Records one canonical issue detail read: a success replaces the list's copy with
    /// the full payload (chips included), a refusal stays as its own honest line.
    pub fn record_issue_detail(
        &mut self,
        key: &str,
        project: &str,
        issue: &str,
        result: Result<IssueView, String>,
    ) -> bool {
        match result {
            Ok(full) => {
                let qualified = full.qualified();
                if let Some(existing) = self
                    .snapshot
                    .issues
                    .iter_mut()
                    .find(|known| known.matches_key(key) || known.matches_key(&qualified))
                {
                    *existing = full;
                } else {
                    self.snapshot.issues.push(full);
                }
                if self.selected_issue.as_deref() == Some(key) {
                    self.selected_issue = Some(qualified.clone());
                }
                if self.last_issue.as_deref() == Some(key) {
                    self.last_issue = Some(qualified);
                }
                self.issue_detail_error = None;
                true
            }
            Err(error) => {
                let _ = (project, issue);
                self.issue_detail_error = Some(error);
                true
            }
        }
    }

    /// Upserts one full issue the daemon answered with, keeping the list's row, the
    /// selected/last keys and Home's project rows in step with the route's record.
    fn store_issue(&mut self, full: IssueView) {
        let qualified = full.qualified();
        if let Some(existing) = self
            .snapshot
            .issues
            .iter_mut()
            .find(|known| known.matches_key(&qualified) || known.matches_key(&full.id))
        {
            *existing = full.clone();
        } else {
            self.snapshot.issues.push(full.clone());
        }
        if self
            .selected_issue
            .as_deref()
            .is_some_and(|key| full.matches_key(key) || key == qualified)
        {
            self.selected_issue = Some(qualified.clone());
        }
        if self
            .last_issue
            .as_deref()
            .is_some_and(|key| full.matches_key(key) || key == qualified)
        {
            self.last_issue = Some(qualified);
        }
        for project in &mut self.snapshot.home.projects {
            for row in project.issues.iter_mut().filter(|row| {
                row.id == full.id
                    && (row.project == full.project
                        || row.project.is_empty()
                        || full.project.is_empty())
            }) {
                row.title = full.title.clone();
                row.status = full.status.as_str().to_string();
                row.priority = full.priority;
                row.labels = full.labels.clone();
                row.assignee = full.assignee.clone();
                row.pull_request = full.pull_request.clone();
            }
        }
    }

    /// Records one edit route answer. A success replaces the list's copy with the route's
    /// issue and clears the last refusal; a refusal keeps the current value and shows the
    /// daemon's words inline under the property bar.
    pub fn record_issue_edit(
        &mut self,
        target: &PropertyTarget,
        result: Result<IssueView, String>,
        clear_label_input: bool,
    ) -> bool {
        self.issue_edit_busy = false;
        match result {
            Ok(full) => {
                self.store_issue(full);
                self.issue_edit_error = None;
                if clear_label_input {
                    match target {
                        PropertyTarget::Issue(_) => {
                            self.issue_label_input = TextEdit::default();
                        }
                        PropertyTarget::Compose => {
                            if let Some(compose) = self.issue_compose.as_mut() {
                                compose.label_input = TextEdit::default();
                            }
                        }
                    }
                }
            }
            Err(error) => {
                self.issue_edit_error = Some(error);
            }
        }
        true
    }

    /// Records one comment route answer. A success lands the route's issue (with the new
    /// comment) and clears the draft; a refusal keeps the draft and shows its words.
    pub fn record_issue_comment(&mut self, result: Result<IssueView, String>) -> bool {
        self.issue_comment_busy = false;
        match result {
            Ok(full) => {
                self.store_issue(full);
                self.issue_comment = TextEdit::default();
                self.issue_comment_error = None;
                self.show_toast(ToastKind::Success, "Comment posted");
            }
            Err(error) => {
                self.issue_comment_error = Some(error);
            }
        }
        true
    }

    /// Shows one open pull request tab in the side pane.
    pub fn show_pull(&mut self, url: &str) {
        if self.pull(url).is_none() {
            self.open_pull(url);
            return;
        }
        self.dispatch_diff = None;
        self.active_pull = Some(url.to_string());
        self.issues_open = true;
        self.close_issue_popover();
    }

    /// Records one linked-PR status answer for Home's Landing list, keeping the typed
    /// overview and checks and the daemon's words for whichever read failed.
    pub fn record_home_pull_loaded(
        &mut self,
        url: &str,
        overview: Result<PullOverviewView, String>,
        checks: Result<PullChecksView, String>,
    ) {
        let Some(entry) = self.home_pulls.get_mut(url) else { return };
        entry.loading = false;
        match overview {
            Ok(overview) => {
                entry.overview = Some(overview);
                entry.overview_error = None;
            }
            Err(error) => {
                entry.overview = None;
                entry.overview_error = Some(error);
            }
        }
        match checks {
            Ok(checks) => {
                entry.checks = Some(checks);
                entry.checks_error = None;
            }
            Err(error) => {
                entry.checks = None;
                entry.checks_error = Some(error);
            }
        }
    }

    /// Records one pull request read: whatever succeeded becomes typed data and whatever the
    /// daemon refused keeps the daemon's own words.
    pub fn record_pull_loaded(
        &mut self,
        url: &str,
        overview: Result<PullOverviewView, String>,
        checks: Result<PullChecksView, String>,
        comments: Result<PullCommentsView, String>,
    ) {
        // A PR pane read is the same two routes, so a cached Landing row takes the fresh
        // answer too: opening the pane refreshes the row without a second request.
        if let Some(entry) = self.home_pulls.get_mut(url) {
            entry.loading = false;
            match &overview {
                Ok(overview) => {
                    entry.overview = Some(overview.clone());
                    entry.overview_error = None;
                }
                Err(error) => {
                    entry.overview = None;
                    entry.overview_error = Some(error.clone());
                }
            }
            match &checks {
                Ok(checks) => {
                    entry.checks = Some(checks.clone());
                    entry.checks_error = None;
                }
                Err(error) => {
                    entry.checks = None;
                    entry.checks_error = Some(error.clone());
                }
            }
        }
        let Some(pane) = self.pull_mut(url) else { return };
        pane.loading = false;
        match overview {
            Ok(overview) => {
                pane.overview = Some(overview);
                pane.overview_error = None;
            }
            Err(error) => {
                pane.overview = None;
                pane.overview_error = Some(error);
            }
        }
        match checks {
            Ok(checks) => {
                pane.checks = Some(checks);
                pane.checks_error = None;
            }
            Err(error) => {
                pane.checks = None;
                pane.checks_error = Some(error);
            }
        }
        match comments {
            Ok(comments) => {
                pane.comments = Some(comments);
                pane.comments_error = None;
            }
            Err(error) => {
                pane.comments = None;
                pane.comments_error = Some(error);
            }
        }
    }

    pub fn record_pull_comment(
        &mut self,
        url: &str,
        posted: Result<(), String>,
        comments: Option<Result<PullCommentsView, String>>,
    ) {
        let Some(pane) = self.pull_mut(url) else { return };
        pane.reply_sending = false;
        match posted {
            Ok(()) => {
                pane.reply = rune::TextEdit::default();
                pane.reply_error = None;
            }
            Err(error) => {
                pane.reply_error = Some(error);
                return;
            }
        }
        if let Some(result) = comments {
            match result {
                Ok(comments) => {
                    pane.comments = Some(comments);
                    pane.comments_error = None;
                }
                Err(error) => {
                    pane.comments = None;
                    pane.comments_error = Some(error);
                }
            }
        }
        self.show_toast(ToastKind::Success, "Comment posted");
    }

    pub fn record_pull_edit(
        &mut self,
        url: &str,
        result: Result<PullOverviewView, String>,
    ) {
        let Some(pane) = self.pull_mut(url) else { return };
        pane.edit_saving = false;
        match result {
            Ok(overview) => {
                pane.edit_title = rune::TextEdit::new(overview.title.clone());
                pane.edit_body = rune::TextEdit::new(overview.body.clone());
                pane.overview = Some(overview);
                pane.editing = false;
                pane.edit_error = None;
            }
            Err(error) => pane.edit_error = Some(error),
        }
    }

    /// Folds or unfolds one open pull request pane's Checks section.
    pub fn toggle_pull_checks(&mut self, url: &str) {
        if let Some(pane) = self.pull_mut(url) {
            pane.checks_open = !pane.checks_open;
        }
    }

    /// Opens or closes the title and description editor for one pane.
    pub fn toggle_pull_edit(&mut self, url: &str) {
        let Some(pane) = self.pull_mut(url) else { return };
        if pane.editing {
            pane.editing = false;
            pane.edit_error = None;
            return;
        }
        let Some(overview) = pane.overview.as_ref() else { return };
        pane.edit_title = rune::TextEdit::new(overview.title.clone());
        pane.edit_body = rune::TextEdit::new(overview.body.clone());
        pane.editing = true;
        pane.edit_error = None;
    }

    /// Sends the edited title and description through `POST /pulls/edit`.
    pub fn save_pull_edit(&mut self, url: &str) {
        let Some(pane) = self.pull_mut(url) else { return };
        if pane.edit_saving || pane.overview.is_none() {
            return;
        }
        let title = pane.edit_title.text.clone();
        let body = pane.edit_body.text.clone();
        pane.edit_saving = true;
        pane.edit_error = None;
        self.link.edit_pull(url.to_string(), Some(title), Some(body));
    }

    /// Posts the reply in a pull request pane through `POST /pulls/comment`.
    pub fn post_pull_comment(&mut self, url: &str) {
        let Some(pane) = self.pull_mut(url) else { return };
        if pane.reply_sending {
            return;
        }
        let body = pane.reply.text.clone();
        pane.reply_sending = true;
        pane.reply_error = None;
        self.link.post_pull_comment(url.to_string(), body);
    }

    /// Opens a bot: its conversation when it has one, its charter when it does not.
    pub fn open_bot(&mut self, id: &str) {
        if let Some(thread) = self.bot(id).and_then(|bot| bot.thread.clone()) {
            self.open_thread(&thread);
            return;
        }
        self.goto(Page::Bot(id.to_string()));
    }

    pub fn open_bot_inbox(&mut self, id: &str) {
        if !self.bot_inbox_tabs.iter().any(|known| known == id) {
            self.bot_inbox_tabs.push(id.to_string());
        }
        let already_open = matches!(&self.page, Page::BotInbox(current) if current == id);
        if !already_open {
            self.bot_inbox = Some((id.to_string(), None));
        }
        self.bot_inbox_generation = self.bot_inbox_generation.wrapping_add(1);
        self.goto(Page::BotInbox(id.to_string()));
        if already_open {
            self.refresh_bot_digest(id);
        }
        self.sync_bot_inbox_watch();
    }

    fn sync_bot_inbox_watch(&mut self) {
        let current = match &self.page {
            Page::BotInbox(id) => Some((id.clone(), self.bot_inbox_generation)),
            _ => None,
        };
        match current {
            Some(wanted) => {
                if self.watched_bot_inbox.as_ref() != Some(&wanted) {
                    self.watched_bot_inbox = Some(wanted.clone());
                    self.link.watch_bot_inbox(wanted.0, wanted.1);
                }
            }
            None => {
                if self.watched_bot_inbox.take().is_some() {
                    self.link.stop_bot_inbox_watch();
                }
            }
        }
    }

    pub fn refresh_briefing(&mut self) {
        self.briefing_generation = self.briefing_generation.wrapping_add(1);
        self.briefing = None;
        self.link.load_briefing(self.briefing_generation);
    }

    /// Reads one bot's stored digest without ever generating. A page open, an explicit
    /// refresh or an action's follow-up read uses this; only `generate_digest` posts.
    pub fn refresh_bot_digest(&mut self, bot: &str) {
        if self.fixture || self.scripted {
            return;
        }
        let slot = self.digests.entry(bot.to_string()).or_default();
        slot.load_request = slot.load_request.wrapping_add(1);
        let generation = slot.load_request;
        slot.loading = true;
        self.link.load_bot_digest(bot.to_string(), generation);
    }

    /// Runs one explicit model-backed generation for this bot. Never called by a page load,
    /// a poll or an action; the person presses the digest button.
    pub fn generate_digest(&mut self, bot: &str) {
        if self.fixture || self.scripted {
            return;
        }
        let Some(slot) = self.digests.get_mut(bot) else {
            return;
        };
        if slot.generating || slot.loading || !slot.available() {
            return;
        }
        slot.generating = true;
        slot.generate_error = None;
        slot.generate_notice = None;
        slot.generate_request = slot.generate_request.wrapping_add(1);
        let generation = slot.generate_request;
        self.link.generate_bot_digest(bot.to_string(), generation);
    }

    /// Reads the bot's raw inbox once beside the window so digest suggestions on Home can
    /// resolve their targets and fresh completion revisions without opening the inbox page.
    pub fn refresh_digest_inbox(&mut self, bot: &str) {
        if self.fixture || self.scripted {
            return;
        }
        if matches!(&self.page, Page::BotInbox(current) if current == bot) {
            return;
        }
        if self.bot_inbox.as_ref().is_none_or(|(current, _)| current != bot) {
            self.bot_inbox = Some((bot.to_string(), None));
        }
        self.bot_inbox_generation = self.bot_inbox_generation.wrapping_add(1);
        self.link.load_bot_inbox(bot.to_string(), self.bot_inbox_generation);
    }

    /// Retries the raw source behind digest actions: a fresh one-shot inbox read on Home,
    /// or a full inbox-page refresh when that bot's inbox is already open.
    pub fn retry_digest_inbox(&mut self, bot: &str) {
        if self.fixture || self.scripted {
            return;
        }
        if matches!(&self.page, Page::BotInbox(current) if current == bot) {
            self.open_bot_inbox(bot);
            return;
        }
        self.refresh_digest_inbox(bot);
    }

    pub fn digest_inbox_loading(&self, bot: &str) -> bool {
        self.bot_inbox
            .as_ref()
            .is_none_or(|(current, result)| current != bot || result.is_none())
    }

    pub fn digest_inbox_error(&self, bot: &str) -> Option<&str> {
        match &self.bot_inbox {
            Some((current, Some(Err(error)))) if current == bot => Some(error.as_str()),
            _ => None,
        }
    }

    fn digest_bot_for_page(&self) -> Option<String> {
        match &self.page {
            Page::Home | Page::Triage => self.root_bot_id(),
            Page::BotInbox(id) => Some(id.clone()),
            _ => None,
        }
    }

    fn refresh_page_digest_inbox(&mut self) {
        if self.fixture || self.scripted {
            return;
        }
        if self.page == Page::Home
            && let Some(bot) = self.root_bot_id()
        {
            self.refresh_digest_inbox(&bot);
        }
    }

    fn ensure_visible_digest_inbox(&mut self) {
        if self.fixture || self.scripted {
            return;
        }
        if self.page != Page::Home {
            return;
        }
        let Some(bot) = self.root_bot_id() else {
            return;
        };
        if self.bot_inbox.as_ref().is_none_or(|(current, _)| current != &bot) {
            self.refresh_digest_inbox(&bot);
        }
    }

    fn refresh_page_digest(&mut self) {
        if self.fixture || self.scripted {
            return;
        }
        if let Some(bot) = self.digest_bot_for_page() {
            self.refresh_bot_digest(&bot);
        }
    }

    fn ensure_visible_digest(&mut self) {
        if self.fixture || self.scripted {
            return;
        }
        if let Some(bot) = self.digest_bot_for_page()
            && !self.digests.contains_key(&bot)
        {
            self.refresh_bot_digest(&bot);
        }
    }

    pub fn digest_slot(&self, bot: &str) -> Option<&BotDigestSlot> {
        self.digests.get(bot)
    }

    pub fn digest_ask(&self, bot: &str, ask_id: &str) -> Option<&AskView> {
        if self.cleared_home_asks.contains(ask_id) {
            return None;
        }
        self.bot_inbox
            .as_ref()
            .filter(|(current, _)| current == bot)
            .and_then(|(_, result)| result.as_ref())
            .and_then(|result| result.as_ref().ok())
            .and_then(|inbox| {
                inbox.asks.iter().find(|row| {
                    row.ask.id == ask_id
                        && row.actionable
                        && row.ask.resolution == AskResolution::Open
                })
            })
            .map(|row| &row.ask)
    }

    pub fn digest_completion_revision(&self, bot: &str, dispatch_id: &str) -> Option<u64> {
        self.bot_inbox
            .as_ref()
            .filter(|(current, _)| current == bot)
            .and_then(|(_, result)| result.as_ref())
            .and_then(|result| result.as_ref().ok())
            .and_then(|inbox| {
                inbox
                    .completions
                    .iter()
                    .find(|item| item.dispatch.id == dispatch_id)
                    .map(|item| item.revision)
            })
    }

    pub fn digest_dispatch(&self, id: &str) -> Option<&ConversationDispatch> {
        self.dispatch_ref(id)
    }

    pub fn digest_thread_belongs(&self, bot: &str, thread: &str) -> bool {
        self.captain_of(thread).is_some_and(|captain| captain.id == bot)
    }

    pub fn digest_pull_recorded(&self, url: &str) -> bool {
        let url = url.trim();
        if url.is_empty() {
            return false;
        }
        let on_dispatch = |dispatch: &ConversationDispatch| {
            dispatch.pull.as_ref().is_some_and(|pull| pull.url == url)
        };
        self.snapshot.home.changed_dispatches.iter().any(on_dispatch)
            || self
                .briefing
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|briefing| {
                    briefing.completed.iter().any(|row| on_dispatch(&row.dispatch))
                })
            || self
                .bot_inbox
                .as_ref()
                .and_then(|(_, result)| result.as_ref())
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|inbox| {
                    inbox.completions.iter().any(|row| on_dispatch(&row.dispatch))
                })
            || self
                .snapshot
                .home
                .projects
                .iter()
                .flat_map(|project| project.issues.iter())
                .any(|issue| issue.pull_request.as_deref() == Some(url))
            || self
                .snapshot
                .issues
                .iter()
                .any(|issue| issue.pull_request.as_deref() == Some(url))
    }

    pub fn acknowledge_completion(&mut self, bot: &str, dispatch: &str, revision: u64) {
        let key = (bot.to_string(), dispatch.to_string(), revision);
        let present = self.bot_inbox.as_ref().is_some_and(|(current, result)| {
            current == bot && result.as_ref().and_then(|result| result.as_ref().ok())
                .is_some_and(|inbox| inbox.completions.iter().any(|item| item.dispatch.id == dispatch && item.revision == revision))
        });
        if !present || !self.pending_completions.insert(key.clone()) {
            return;
        }
        self.completion_errors.remove(&key);
        self.link.acknowledge_completion(key.0, key.1, revision);
    }

    /// One bot by id, as the rail's route gave it.
    pub fn bot(&self, id: &str) -> Option<&BotView> {
        self.snapshot.bots.iter().find(|bot| bot.id == id)
    }

    /// Whether this id names the root conversation's bot: as `/bots` gives its kind, or as
    /// `/home` names it when the daemon has no `/bots` route.
    pub fn is_root(&self, id: &str) -> bool {
        self.bot(id).is_some_and(|bot| bot.kind == BotKind::Root)
            || (!self.snapshot.home.root_bot.is_empty() && self.snapshot.home.root_bot == id)
    }

    /// The root conversation: the root bot's own thread, else its captain's first.
    pub fn root_conversation(&self) -> Option<String> {
        let root = self.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root);
        let root_id = root
            .map(|bot| bot.id.as_str())
            .filter(|id| !id.is_empty())
            .or_else(|| {
                (!self.snapshot.home.root_bot.is_empty())
                    .then_some(self.snapshot.home.root_bot.as_str())
            })?;
        if let Some(thread) = root.and_then(|bot| bot.thread.as_ref())
            && self.captain_of(thread).is_some()
        {
            return Some(thread.clone());
        }
        self.snapshot
            .captains
            .iter()
            .find(|captain| captain.id == root_id)
            .and_then(|captain| captain.threads.first())
            .map(|thread| thread.id.clone())
    }

    /// The bots the rail draws, each with the turn state `/live` rolls up for it. The order is
    /// the route's — root, then a bot per project, then the specialists — never a sort here.
    pub fn rail(&self) -> Vec<(&BotView, TurnState)> {
        self.snapshot
            .bots
            .iter()
            .map(|bot| (bot, self.turn_of(&bot.id)))
            .collect()
    }

    /// One bot's turn as the daemon names it: the live rollup first, then the Home payload's
    /// own thread status and live work rows for a bot the rollup has not named yet. `idle`
    /// when none of the daemon's readings names it working or waiting.
    pub fn turn_of(&self, bot: &str) -> TurnState {
        let rollup = self
            .snapshot
            .captains
            .iter()
            .find(|captain| captain.id == bot)
            .map(|captain| captain.turn)
            .unwrap_or(TurnState::Idle);
        if rollup != TurnState::Idle {
            return rollup;
        }
        let threads = self
            .snapshot
            .home
            .threads
            .iter()
            .filter(|brief| brief.bot == bot)
            .map(|brief| brief.status)
            .fold(TurnState::Idle, worse_turn);
        if threads != TurnState::Idle {
            return threads;
        }
        if self.home_active_work().iter().any(|work| work.bot == bot) {
            return TurnState::Working;
        }
        TurnState::Idle
    }

    /// The root bot's id, as `/bots` names it else `/home` does.
    pub fn root_bot_id(&self) -> Option<String> {
        self.snapshot
            .bots
            .iter()
            .find(|bot| bot.kind == BotKind::Root)
            .map(|bot| bot.id.clone())
            .or_else(|| {
                (!self.snapshot.home.root_bot.is_empty())
                    .then(|| self.snapshot.home.root_bot.clone())
            })
    }

    /// The bot whose page is on screen, or the one whose thread is.
    pub fn shown_bot(&self) -> Option<&BotView> {
        match &self.page {
            Page::Bot(id) | Page::BotInbox(id) => self.bot(id),
            _ => {
                let thread = self.shown_thread_id();
                self.captain_of(&thread).and_then(|owner| self.bot(&owner.id))
            }
        }
    }

    /// The bot whose conversation is on screen, as the daemon named it, when the page is not
    /// Home. Home keeps the wordmark; every other conversation names its bot, so a page with
    /// the rail closed still says where the person is.
    pub fn conversation_title(&self) -> Option<String> {
        match &self.page {
            Page::Home
            | Page::Work
            | Page::Triage
            | Page::Issue(_)
            | Page::Mark
            | Page::Settings
            | Page::Pulls => None,
            Page::Bot(_) | Page::BotInbox(_) | Page::Thread => self
                .shown_bot()
                .map(|bot| bot.name.clone())
                .or_else(|| self.shown_captain().map(|captain| captain.name.clone()))
                .filter(|name| !name.trim().is_empty()),
        }
    }

    /// A bot's project as a name the person reads.
    pub fn project_name(&self, project: &str) -> String {
        match &self.snapshot.project {
            Some(known) if known.id == project => known.name.clone(),
            _ => self
                .snapshot
                .project_names
                .iter()
                .find(|(id, _)| id == project)
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| project.to_string()),
        }
    }

    /// The asks the conversation on screen carries, open and answered: an ask is drawn where
    /// it was put — in the bot's own conversation — and nowhere else. The route's own order,
    /// never a sort.
    pub fn asks_here(&self) -> Vec<&AskView> {
        let thread = self.shown_thread_id();
        self.snapshot
            .asks
            .iter()
            .filter(|ask| ask.thread == thread)
            .collect()
    }

    /// Where a cited line was said, as the person knows it: the conversation it is in and the
    /// entry's clock. A citation from the conversation already on screen needs only the
    /// clock — naming that conversation again under every row would be noise, and the row
    /// itself is what the person is reading. An id is never printed; a thread the window has
    /// not read says nothing rather than a number.
    pub fn citation_source(&self, citation: &CitationView) -> String {
        let at = citation.at.trim();
        if citation.thread == self.shown_thread_id() {
            return at.to_string();
        }
        let thread = self
            .snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|known| known.id == citation.thread)
            .map(|known| known.title.clone())
            .filter(|title| !title.trim().is_empty());
        match (thread, at) {
            (Some(thread), "") => short_title(&thread),
            (Some(thread), at) => format!("{} · {at}", short_title(&thread)),
            (None, at) => at.to_string(),
        }
    }

    /// The asks home's needs band draws: the route's open asks in its own order first, then
    /// the asks it has stopped listing because they are answered — those keep the place they
    /// asked in, with their record, which is the whole point of answering in place.
    pub fn asks_in_order(&self) -> Vec<&AskView> {
        let mut rows: Vec<&AskView> = self
            .snapshot
            .home
            .needs_asks
            .iter()
            .filter_map(|id| self.snapshot.asks.iter().find(|ask| &ask.id == id))
            .collect();
        for ask in &self.snapshot.asks {
            if !rows.iter().any(|known| known.id == ask.id) {
                rows.push(ask);
            }
        }
        rows
    }

    /// What changed, in the route's order: each bot's catch-up, then the dispatches in
    /// flight, then the plans at their gates.
    pub fn changed(&self) -> Vec<ChangedRow> {
        // The daemon's standing sentence for a bot with no news is not news. When the band
        // carries real rows under it, the sentence is dropped rather than contradicting them;
        // alone, it stays, because then it is the only true thing to say.
        let mut quiet = Vec::new();
        let mut rows = Vec::new();
        for catch in &self.snapshot.home.changed_bots {
            if catch.catch_up.trim().is_empty() {
                continue;
            }
            if is_no_changes(&catch.catch_up) {
                quiet.push(ChangedRow::Bot(catch.clone()));
            } else {
                rows.push(ChangedRow::Bot(catch.clone()));
            }
        }
        for dispatch in &self.snapshot.home.changed_dispatches {
            rows.push(ChangedRow::Dispatch(Box::new(dispatch.clone())));
        }
        for plan in &self.snapshot.home.changed_plans {
            rows.push(ChangedRow::Plan(plan.clone()));
        }
        if rows.is_empty() {
            rows = quiet;
        }
        rows
    }

    /// What is running now on Home: every live work row the live routes' `works[]` carry for
    /// Home's threads, then any non-terminal dispatch record the live route does not cover
    /// yet, with its record's own progress. A work already superseded by a terminal record is
    /// not repeated here.
    pub fn home_active_work(&self) -> Vec<HomeWork> {
        let mut rows: Vec<HomeWork> = Vec::new();
        for work in &self.snapshot.home_works {
            if work.settled {
                continue;
            }
            if let Some(id) = &work.work
                && self
                    .snapshot
                    .home
                    .changed_dispatches
                    .iter()
                    .any(|dispatch| &dispatch.id == id && dispatch.terminal())
            {
                continue;
            }
            rows.push(work.clone());
        }
        for dispatch in &self.snapshot.home.changed_dispatches {
            if dispatch.terminal() {
                continue;
            }
            if rows.iter().any(|row| row.work.as_deref() == Some(dispatch.id.as_str())) {
                continue;
            }
            let progress = dispatch.progress.as_ref();
            rows.push(HomeWork {
                thread: dispatch.thread.clone().unwrap_or_default(),
                bot: dispatch.bot.clone(),
                project: (!dispatch.project.is_empty()).then(|| dispatch.project.clone()),
                work: Some(dispatch.id.clone()),
                text: progress.map(|progress| progress.text.clone()).unwrap_or_default(),
                streaming: !dispatch.state.is_empty(),
                dispatch: Some(dispatch.clone()),
                ..HomeWork::default()
            });
        }
        rows
    }

    /// The terminal dispatch records Home lists, in the route's order, one per id.
    pub fn home_settled_dispatches(&self) -> Vec<&ConversationDispatch> {
        let mut rows: Vec<&ConversationDispatch> = Vec::new();
        for dispatch in &self.snapshot.home.changed_dispatches {
            if dispatch.terminal() && !rows.iter().any(|known| known.id == dispatch.id) {
                rows.push(dispatch);
            }
        }
        rows
    }

    /// The recently completed issues Home's Landing list draws: every row of the route's
    /// `projects[].recently_completed[]` in the daemon's own order (newest-first, Done only;
    /// no sort, no re-filter and no cap here). A row's linked pull request is the issue's own
    /// `pull_request`, else a tied dispatch's draft; its no-PR landed state is the tied
    /// dispatch's `applied` flag.
    pub fn completed_issues(&self) -> Vec<CompletedIssue> {
        let mut rows = Vec::new();
        for project in &self.snapshot.home.projects {
            let project_name = if project.name.trim().is_empty() {
                project.id.clone()
            } else {
                project.name.clone()
            };
            for issue in &project.recently_completed {
                let tied: Vec<&ConversationDispatch> = self
                    .snapshot
                    .home
                    .changed_dispatches
                    .iter()
                    .filter(|dispatch| dispatch.issue.as_deref() == Some(issue.id.as_str()))
                    .collect();
                let applied = tied.iter().any(|dispatch| dispatch.applied);
                let pull_request = issue.pull_request.clone().or_else(|| {
                    tied.iter()
                        .find_map(|dispatch| dispatch.pull.as_ref().map(|pull| pull.url.clone()))
                });
                let assignee = issue.assignee.clone().or_else(|| {
                    tied.iter()
                        .map(|dispatch| dispatch.bot.as_str())
                        .find(|bot| !bot.trim().is_empty())
                        .map(str::to_string)
                });
                rows.push(CompletedIssue {
                    id: issue.id.clone(),
                    title: issue.title.clone(),
                    project: project_name.clone(),
                    assignee,
                    pull_request,
                    applied,
                });
            }
        }
        rows
    }

    /// The conversations home lists, in the route's order: the root bot's first.
    pub fn threads_in_order(&self) -> &[ThreadBrief] {
        &self.snapshot.home.threads
    }

    /// The issue the page is on, if it is on one.
    pub fn open(&self) -> Option<&IssueView> {
        let Page::Issue(id) = &self.page else {
            return None;
        };
        self.issue_by_key(id)
    }

    /// Takes or releases the hold on the streamed block, from the reading that just landed.
    /// The hold is taken when a turn that was streaming has handed its words to the store,
    /// and released the moment the transcript carries them, the next turn opens, or the hold
    /// window passes.
    fn hold_after_settle(&mut self) {
        let Some(thread) = self
            .snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|thread| thread.id == self.thread)
        else {
            self.held_live = None;
            return;
        };
        let live = thread.live.clone();
        let entries = thread.entries.len();
        if live.streaming && !live.text.trim().is_empty() {
            self.held_live = None;
            return;
        }
        let Some(held) = &self.held_live else {
            return;
        };
        // The store's row under the same id is the truth the moment it is there: the block
        // that streamed and the block that settled are one entry, and the held copy of it
        // has nothing left to show.
        let carried = !held.entry.is_empty()
            && thread.entries.iter().any(|entry| entry.id == held.entry);
        if live.streaming || carried || entries > held.entries || held.at.elapsed() > LIVE_HOLD {
            self.held_live = None;
        }
    }

    /// The block to draw for the streamed reply: the daemon's own words while it writes, or
    /// the held ones across a settle. `None` once the transcript is the only truth.
    pub fn live_row(&self) -> Option<LiveRow> {
        let thread = self.shown_thread()?;
        // A store read and a live read are separate requests, so the store can carry the
        // entry the wire is still naming: its row is the truth, and the streamed copy would
        // be the same block drawn twice under one key.
        if !thread.live.entry.is_empty()
            && thread
                .entries
                .iter()
                .any(|entry| entry.id == thread.live.entry)
        {
            return None;
        }
        if thread.live.streaming && (!thread.live.text.trim().is_empty()
            || !thread.live.thinking.trim().is_empty() || !thread.live.tools.is_empty()) {
            return Some(LiveRow {
                entry: thread.live.entry.clone(),
                text: thread.live.text.clone(),
                tools: thread.live.tools.clone(),
                running: true,
            });
        }
        let held = self.held_live.as_ref()?;
        (held.thread == thread.id).then(|| LiveRow {
            entry: held.entry.clone(),
            text: held.text.clone(),
            tools: held.tools.clone(),
            running: false,
        })
    }

    /// Every work item in flight on the conversation on screen, in start order. When the
    /// daemon publishes `works`, each item is its own row: the conversation turn, then a
    /// dispatch, so two things running never collapse into one block. A daemon that predates
    /// `works` draws the one legacy live row the window has always drawn.
    pub fn live_works(&self) -> Vec<LiveWorkRow> {
        let Some(thread) = self.shown_thread() else {
            return Vec::new();
        };
        let mut rows: Vec<LiveWorkRow> = Vec::new();
        for work in &thread.live.works {
            if work.settled {
                continue;
            }
            if let Some(id) = &work.work
                && thread.entries.iter().any(|entry| entry.parts.iter().any(|part| {
                    matches!(part, PartView::WorkJournal { work, state: Some(state), .. }
                        if work == id && matches!(state.as_str(), "settled" | "failed" | "cancelled"))
                }))
            {
                continue;
            }
            // A store read and a live read are separate requests, so the store can carry the
            // entry the wire is still naming: its row is the truth, and the streamed copy
            // would be the same block drawn twice under one key.
            if work.work.is_none()
                && !work.entry.is_empty()
                && thread.entries.iter().any(|entry| entry.id == work.entry)
            {
                continue;
            }
            let dispatch = work
                .work
                .as_ref()
                .and_then(|id| thread.live.dispatches.get(id))
                .cloned();
            rows.push(LiveWorkRow {
                entry: work.entry.clone(),
                work: work.work.clone(),
                thinking: work.thinking.clone(),
                thinking_blocks: work.thinking_blocks.clone(),
                text: work.text.clone(),
                tools: work.tools.clone(),
                running: work.streaming && !work.settled,
                dispatch,
                steps: work.steps,
                last_tool: work.last_tool.clone(),
                last_activity: work.last_activity.clone(),
                started_at: work.started_at,
            });
        }
        if !thread.live.works.is_empty() {
            return rows;
        }
        if let Some(row) = self.live_row() {
            let thinking = if row.running { thread.live.thinking.clone() } else { String::new() };
            let thinking_blocks = if row.running { thread.live.thinking_blocks.clone() } else { Vec::new() };
            rows.push(LiveWorkRow {
                entry: row.entry,
                work: None,
                thinking,
                thinking_blocks,
                text: row.text,
                tools: row.tools,
                running: row.running,
                dispatch: None,
                steps: None,
                last_tool: None,
                last_activity: None,
                started_at: thread.live.started_at,
            });
        }
        rows
    }

    /// Whether any live row is still running, so the poll keeps a one-second wake armed
    /// for the working header's duration.
    pub fn has_running_work(&self) -> bool {
        self.live_works().iter().any(|row| row.running)
    }

    /// Whether the working header's displayed second changed since the last tick: the poll
    /// then commits an instant view so the duration ticks from the real start while the
    /// turn runs. False when nothing is running or the second has not moved.
    pub fn tick_working_duration(&mut self) -> bool {
        let running = self
            .live_works()
            .iter()
            .any(|row| row.running && row.started_at.is_some());
        let tick = running.then(|| now_ms() / 1000);
        if tick != self.working_tick {
            self.working_tick = tick;
            true
        } else {
            false
        }
    }

    /// The shown turn's wire start, from the live conversation work item when it carries
    /// one and the legacy top-level live reading otherwise. `None` when no turn is running.
    pub fn running_turn_started_at(&self) -> Option<u64> {
        let thread = self.shown_thread()?;
        thread
            .live
            .works
            .iter()
            .find(|work| work.work.is_none() && !work.settled && (work.streaming || !work.text.is_empty() || !work.thinking.is_empty() || !work.tools.is_empty()))
            .and_then(|work| work.started_at)
            .or(thread.live.started_at)
    }

    /// Whether a dispatch is already drawn as its own live row. Its record is then said once,
    /// in the live row, and the settled group returns when the work does.
    pub fn dispatch_work_live(&self, id: &str) -> bool {
        self.live_works().iter().any(|work| work.work.as_deref() == Some(id))
    }

    /// Applies whatever the daemon last said. True when anything changed. In a scene run the
    /// fixture owns the state and the link is quiescent, so there is nothing to apply.
    pub fn apply(&mut self) -> bool {
        let setup_changed = self.apply_setup();
        let doctor_changed = self.apply_doctor();
        let route_changed = self.apply_route();
        let mut decoded = false;
        for (id, (_, image)) in &self.avatars {
            if image.size().is_some() && self.avatar_ready.insert(id.clone()) {
                decoded = true;
            }
        }
        let ready = self
            .default_avatars
            .iter()
            .chain(self.default_stills.iter())
            .filter_map(|slot| slot.get())
            .filter(|image| image.size().is_some())
            .count();
        if ready != self.default_avatars_ready {
            self.default_avatars_ready = ready;
            decoded = true;
        }
        for ((id, index), image) in &self.evidence_images {
            if image.is_ready()
                && self
                    .evidence_ready
                    .insert((id.clone(), *index))
            {
                decoded = true;
            }
        }
        let failures = std::mem::take(&mut *self.link.avatar_failures.lock().expect("avatar failures lock"));
        let avatar_changed = decoded || !failures.is_empty();
        self.avatar_errors.extend(failures);
        let completed = std::mem::take(&mut *self.link.completed_sends.lock().expect("completed sends lock"));
        let sends_settled = if completed.is_empty() {
            false
        } else {
            let before = self.send_in_flight.len();
            self.send_in_flight
                .retain(|known| !completed.iter().any(|done| done == known));
            before != self.send_in_flight.len()
        };
        // A held block outlives its turn by a bounded window even if no reading arrives to
        // release it: a row that can stick forever is worse than a hard cut.
        let expired = match &self.held_live {
            Some(held) if held.at.elapsed() > LIVE_HOLD => {
                self.held_live = None;
                true
            }
            _ => false,
        };
        let expired = expired
            || avatar_changed
            || setup_changed
            || doctor_changed
            || route_changed
            || sends_settled
            || self.apply_update();
        if self.fixture {
            return self.refresh_dispatch_diff() || expired;
        }
        let changed = match self.link.take() {
            Some(Message::ProjectCreated(result)) => {
                self.project_adding = false;
                match result {
                    Ok(folder) => {
                        self.add_project_open = false;
                        self.project_created_folder = Some(folder);
                        self.project_repo = TextEdit::default();
                        self.project_folder = TextEdit::default();
                    }
                    Err(error) => {
                        self.error = Some(error);
                        self.error_of_command = true;
                    }
                }
                true
            }
            Some(Message::Snapshot(snapshot)) => {
                let snapshot = *snapshot;
                let was_offline = self.daemon_offline;
                self.daemon_offline = false;
                let changed = snapshot != self.snapshot;
                // What the stream had written before this reading, so a settle can hold the
                // block on screen for the poll the store needs to carry the same words.
                let before = self.shown_thread().map(|thread| {
                    (thread.id.clone(), thread.live.clone(), thread.entries.len())
                });
                let known = snapshot
                    .captains
                    .iter()
                    .flat_map(|captain| captain.threads.iter())
                    .any(|thread| thread.id == self.thread);
                let root_arrived = if self.awaiting_root_thread {
                    snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root)
                        .and_then(|bot| bot.thread.clone())
                } else if !known {
                    self.thread = snapshot
                        .captains
                        .first()
                        .and_then(|captain| captain.threads.first())
                        .map(|thread| thread.id.clone())
                        .unwrap_or_default();
                    None
                } else { None };
                let previous = self.snapshot.clone();
                self.snapshot = snapshot;
                if let Some(thread) = root_arrived {
                    self.awaiting_root_thread = false;
                    self.open_thread(&thread);
                }
                // A live poll and a store read are different copies. The poll can already be
                // writing the reply while the store copy still lacks the message just sent, and
                // replacing the transcript wholesale would drop that row for a frame. Keep every
                // person row the window has already shown until the store's own row replaces it.
                merge_streaming_transcript(&previous, &mut self.snapshot);
                // A decision the window already recorded stays on the page when the next
                // route read no longer lists the resolved ask: the settled line is the
                // person's memory of the answer, not a second route.
                retain_answered_asks(&previous, &mut self.snapshot);
                // A read that started before the post returned must not take a landing back.
                // Applied only moves to true. An issue and a draft, once named, stay.
                retain_landing(&previous, &mut self.snapshot);
                // New entries that rendered in the conversation on screen are seen as they
                // arrive; an unseen thread elsewhere keeps its badge until opened.
                let noted = if self.page == Page::Thread && !self.thread.is_empty() {
                    let shown = self.thread.clone();
                    self.note_thread_opened(&shown)
                } else {
                    false
                };
                self.settle_notices();
                let diff_changed = self.refresh_dispatch_diff();
                self.sync_avatars();
                if let Some((id, live, entries)) = before
                    && live.streaming
                    && !live.text.trim().is_empty()
                {
                    self.held_live = Some(HeldLive {
                        thread: id,
                        entry: live.entry,
                        text: live.text,
                        tools: live.tools,
                        entries,
                        at: Instant::now(),
                    });
                }
                self.hold_after_settle();
                let had_error = if self.error_of_command {
                    false
                } else {
                    self.error.take().is_some()
                };
                changed || noted || had_error || was_offline || expired || diff_changed
            }
            Some(Message::BotInboxLoaded { bot, generation, result }) => {
                if generation == self.bot_inbox_generation && self.bot_inbox.as_ref().is_some_and(|(current, _)| *current == bot) {
                    if let Err(error) = &result
                        && self.bot_inbox.as_ref().is_some_and(|(_, current)| matches!(current, Some(Ok(_))))
                    {
                        self.bot_inbox_refresh_errors.insert(bot, error.clone());
                        return true;
                    }
                    self.bot_inbox_refresh_errors.remove(&bot);
                    if let Ok(inbox) = &result {
                        self.bot_inbox_expanded.entry(bot.clone()).or_insert_with(|| {
                            inbox.asks.iter().find(|item| item.actionable && !self.cleared_home_asks.contains(&item.ask.id))
                                .map(|item| item.ask.id.clone())
                        });
                    }
                    if self.page == Page::Home && !self.home_decision_initialized
                        && let Ok(inbox) = &result
                    {
                        self.home_decision_initialized = true;
                        self.home_decision = inbox.asks.iter()
                            .find(|item| item.actionable && matches!(item.ask.resolution, AskResolution::Open))
                            .map(|item| (item.bot.clone(), item.ask.id.clone()));
                    }
                    let next = (bot, Some(result));
                    if self.bot_inbox.as_ref() == Some(&next) {
                        false
                    } else {
                        self.bot_inbox = Some(next);
                        true
                    }
                } else {
                    false
                }
            }
            Some(Message::BriefingLoaded { generation, result }) => {
                if generation == self.briefing_generation {
                    self.briefing = Some(result);
                    true
                } else {
                    false
                }
            }
            Some(Message::BotDigestLoaded { bot, generation, result }) => {
                match self.digests.get_mut(&bot) {
                    Some(slot) if generation == slot.load_request => {
                        slot.loading = false;
                        let next = Some(result);
                        if slot.view == next {
                            false
                        } else {
                            slot.view = next;
                            true
                        }
                    }
                    _ => false,
                }
            }
            Some(Message::BotDigestGenerated { bot, generation, result }) => {
                let mut refresh = false;
                let changed = match self.digests.get_mut(&bot) {
                    Some(slot) if generation == slot.generate_request => {
                        slot.generating = false;
                        match result {
                            Ok(BotDigestGenerateOutcome::Empty) => {
                                slot.generate_error = None;
                                slot.generate_notice = Some(DigestGenerationNotice::Empty);
                                refresh = true;
                                true
                            }
                            Ok(BotDigestGenerateOutcome::Stored { regenerated, .. }) => {
                                slot.generate_error = None;
                                slot.generate_notice = Some(if regenerated {
                                    DigestGenerationNotice::Generated
                                } else {
                                    DigestGenerationNotice::Unchanged
                                });
                                refresh = true;
                                true
                            }
                            Err(error) => {
                                slot.generate_error = Some(error.message());
                                true
                            }
                        }
                    }
                    _ => false,
                };
                if refresh {
                    self.refresh_bot_digest(&bot);
                }
                changed
            }
            Some(Message::CompletionAcknowledged { bot, dispatch, revision, result }) => {
                let key = (bot.clone(), dispatch.clone(), revision);
                self.pending_completions.remove(&key);
                match result {
                    Ok(()) => {
                        self.acknowledged_results.insert((bot.clone(), dispatch.clone()));
                        if self.bot_inbox.as_ref().is_some_and(|(current, _)| *current == bot) {
                            self.bot_inbox_generation = self.bot_inbox_generation.wrapping_add(1);
                            if let Some((_, Some(Ok(inbox)))) = &mut self.bot_inbox {
                                inbox.completions.retain(|item| item.dispatch.id != dispatch || item.revision != revision);
                            }
                            if matches!(&self.page, Page::BotInbox(current) if *current == bot) {
                                self.sync_bot_inbox_watch();
                            }
                        }
                        self.completion_errors.remove(&key);
                        if self.digests.contains_key(&bot) {
                            self.refresh_bot_digest(&bot);
                        }
                    }
                    Err(error) => { self.completion_errors.insert(key, error); }
                }
                true
            }
            Some(Message::AskAnswered(ask)) => {
                self.pending_ask_answers.remove(&ask);
                self.cleared_home_asks.insert(ask);
                if let Some(root) = self.root_bot_id()
                    && self.digests.contains_key(&root)
                {
                    self.refresh_bot_digest(&root);
                }
                true
            }
            Some(Message::SendFailed { error, restore }) => {
                self.send_in_flight.retain(|known| known != &restore.send_key());
                self.awaiting_root_thread = false;
                self.drop_pending(&restore);
                self.restore_sent(restore);
                self.error = Some(error);
                self.error_of_command = true;
                true
            }
            Some(Message::Failed {
                error,
                of_command,
                ask,
            }) => {
                let offline_changed = if of_command {
                    self.awaiting_root_thread = false;
                    false
                } else {
                    let was = self.daemon_offline;
                    self.daemon_offline = true;
                    !was
                };
                let mut changed = offline_changed;
                if let Some(ask) = ask {
                    self.pending_ask_answers.remove(&ask);
                    // The optimistic decision was never recorded: put the card back to open so
                    // the controls stay as they were and the daemon's words can be retried.
                    if let Some(open) = self.snapshot.asks.iter_mut().find(|known| known.id == ask) {
                        open.resolution = AskResolution::Open;
                        if let Some(proposal) = open.proposal.as_mut() {
                            proposal.state = ProposalState::Open;
                        }
                    }
                    self.ask_failures.insert(ask, error.clone());
                    changed = true;
                }
                // A read failure is the banner's news; it never replaces a refusal the
                // person still has to see or answer.
                if !of_command && self.error_of_command {
                    return changed || expired;
                }
                changed |= self.error.as_deref() != Some(error.as_str());
                self.error = Some(error);
                self.error_of_command = of_command;
                changed || expired
            }
            Some(Message::DispatchFiled { result, restore }) => {
                let key = send_key_of(&restore.0, &restore.1);
                self.send_in_flight.retain(|known| known != &key);
                if let Err(error) = result {
                    self.restore_draft(&restore.0, restore.1);
                    self.error = Some(error);
                    self.error_of_command = true;
                }
                true
            }
            Some(Message::DispatchRetried { id, result }) => {
                if let Err(error) = result {
                    self.dispatch_retries.retain(|known| known != &id);
                    self.error = Some(error);
                    self.error_of_command = true;
                }
                true
            }
            Some(Message::IssueFiled {
                project,
                result,
                restore,
            }) => {
                if let Some(restore) = &restore {
                    let key = send_key_of(&restore.0, &restore.1);
                    self.send_in_flight.retain(|known| known != &key);
                }
                match result {
                    Ok(issue) => {
                        let key = issue.qualified();
                        if let Some(existing) = self
                            .snapshot
                            .issues
                            .iter_mut()
                            .find(|known| known.matches_key(&key) || known.matches_key(&issue.id))
                        {
                            *existing = issue.clone();
                        } else {
                            self.snapshot.issues.push(issue.clone());
                        }
                        // The filing may belong to a project other than the one the
                        // sidebar was pinned to; drop a conflicting pin so the opened
                        // detail stays reachable when the list returns.
                        if self
                            .issue_pin
                            .as_deref()
                            .is_some_and(|pin| pin != project.as_str())
                        {
                            self.issue_pin = None;
                        }
                        self.dismiss_error();
                        if self
                            .issue_compose
                            .as_ref()
                            .is_some_and(|compose| compose.create_more)
                        {
                            self.reset_issue_compose_after_create();
                        } else {
                            self.issue_compose = None;
                            self.show_issue(&key);
                        }
                        self.show_toast(ToastKind::Success, "Issue created");
                    }
                    Err(error) => {
                        if let Some((key, text)) = restore {
                            self.restore_draft(&key, text);
                            self.error = Some(error);
                            self.error_of_command = true;
                        } else if let Some(compose) = self.issue_compose.as_mut() {
                            compose.busy = false;
                            compose.error = Some(error);
                        } else {
                            self.error = Some(error);
                            self.error_of_command = true;
                        }
                    }
                }
                true
            }
            Some(Message::IssueDetail {
                key,
                project,
                issue,
                result,
            }) => self.record_issue_detail(&key, &project, &issue, result),
            Some(Message::IssueEdited {
                target,
                project: _,
                issue: _,
                result,
                clear_label_input,
            }) => self.record_issue_edit(&target, result, clear_label_input),
            Some(Message::IssueCommented {
                key: _,
                project: _,
                issue: _,
                result,
            }) => self.record_issue_comment(result),
            // One live call's whole output, asked for by a person opening its tail. A call
            // whose turn settled answers so: the store's own tool row is the output then,
            // and it is already in the transcript.
            Some(Message::Seen {
                thread,
                signature,
                result,
            }) => {
                let key = (thread.clone(), signature.clone());
                let known = self.seen_in_flight.remove(&key);
                let mut changed = known;
                if known {
                    match result {
                        Ok(reply) => {
                            // The daemon's answer is authoritative for the revision that was
                            // marked; if newer activity already arrived, the snapshot keeps it.
                            self.seen_refused.retain(|(known, _)| known != &thread);
                            if self.unread_signature(&thread) == signature {
                                self.snapshot.unread.insert(thread, reply.unread());
                            }
                            changed = true;
                        }
                        Err(_) => {
                            // Nothing was recorded: the optimistic clear is dropped so the
                            // badge returns to what the daemon still says, and the same open
                            // revision is not retried on every snapshot until reopened.
                            self.seen_refused.insert(key);
                        }
                    }
                }
                changed || expired
            }
            Some(Message::ToolOutput(call, output)) => {
                let lines = match output {
                    ToolOutput::Lines(lines) => Some(lines),
                    ToolOutput::Settled => self
                        .shown_thread()
                        .and_then(|thread| {
                            thread
                                .entries
                                .iter()
                                .flat_map(|entry| entry.parts.iter())
                                .find_map(|part| match part {
                                    PartView::Tool {
                                        call: stored,
                                        output,
                                        ..
                                    } if *stored == call => Some(output.clone()),
                                    _ => None,
                                })
                        })
                        .or_else(|| self.live_outputs.get(&call).cloned()),
                };
                let changed = match lines {
                    Some(lines) if self.live_outputs.get(&call) != Some(&lines) => {
                        self.live_outputs.insert(call, lines);
                        true
                    }
                    _ => false,
                };
                changed || expired
            }
            Some(Message::Landed { id, kind, result }) => {
                self.record_landing(&id, kind, *result);
                true
            }
            Some(Message::DispatchDiff { id, requested, result }) => {
                self.record_dispatch_diff(&id, &requested, *result)
            }
            Some(Message::EvidenceRaw { id, index, result }) => {
                self.record_evidence_raw(&id, index, *result)
            }
            Some(Message::PullLoaded {
                url,
                overview,
                checks,
                comments,
            }) => {
                self.record_pull_loaded(&url, overview, checks, comments);
                true
            }
            Some(Message::HomePullLoaded {
                url,
                overview,
                checks,
            }) => {
                self.record_home_pull_loaded(&url, overview, checks);
                true
            }
            Some(Message::PullListLoaded {
                project,
                state,
                result,
            }) => self.record_pull_list_loaded(project.as_deref(), state.as_deref(), result),
            Some(Message::PullCommented {
                url,
                posted,
                comments,
            }) => {
                self.record_pull_comment(&url, posted, comments);
                true
            }
            Some(Message::PullEdited { url, result }) => {
                self.record_pull_edit(&url, result);
                true
            }
            None => expired,
        };
        self.ensure_home_pulls();
        self.sync_bot_inbox_watch();
        self.ensure_visible_digest();
        self.ensure_visible_digest_inbox();
        changed
    }

    /// Sends what is in the box, if anything is. In a scene run the fixture plays the
    /// engine: a message to a streaming captain is held for its next turn (engine steers it,
    /// the composer counts it), a message on a thread waiting at one of its own answers
    /// resolves that ask and takes its place on the record, and any other message starts a
    /// turn. Against a real daemon the link does all of this and the window only reads what
    /// comes back.
    pub fn submit(&mut self) {
        let text = self.draft.text.trim().to_string();
        let attachments = self.pending_attachments.clone();
        let reply_to = self.reply_to.clone();
        if text.is_empty() && attachments.is_empty() {
            return;
        }
        if attachments.is_empty() && reply_to.is_none() && self.submit_slash(&text) {
            return;
        }
        let target = if matches!(self.page, Page::Home | Page::Triage) {
            self.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root)
                .map(|bot| (bot.id.clone(), bot.thread.clone()))
        } else if self.page == Page::Thread {
            self.captain_of(&self.shown_thread_id())
                .and_then(|owner| self.bot(&owner.id))
                .map(|bot| (bot.id.clone(), Some(self.shown_thread_id())))
        } else { None };
        if matches!(self.page, Page::Home | Page::Triage) && target.is_none() {
            self.error = Some("The root bot is not available yet.".to_string());
            return;
        }
        let thread_id = target
            .as_ref()
            .and_then(|(_, thread)| thread.clone())
            .unwrap_or_else(|| self.shown_thread_id());
        let turn_state = self
            .snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|thread| thread.id == thread_id)
            .map(|thread| thread.live.state);
        if !self.daemon_offline
            && turn_state == Some(TurnState::Working)
            && !self.can_steer_mid_turn()
        {
            return;
        }
        let restore_key = target
            .as_ref()
            .and_then(|(_, thread)| thread.clone())
            .filter(|thread| !thread.is_empty())
            .unwrap_or_else(|| self.conversation_key());
        let restore = SentDraft {
            key: restore_key,
            text: self.draft.text.clone(),
            attachments: attachments.clone(),
            reply_to: reply_to.clone(),
        };
        let send_key = restore.send_key();
        if self.send_in_flight.contains(&send_key) {
            return;
        }
        self.draft = TextEdit::default();
        self.pending_attachments.clear();
        self.reply_to = None;
        self.attach_open = false;
        self.attach_path = TextEdit::default();
        self.dismiss_error();
        if self.scripted {
            self.submit_scripted(&text, &attachments, reply_to);
            return;
        }
        self.send_in_flight.push(send_key);
        // The row is the window's until the store's own row arrives. A streaming snapshot that
        // does not carry it yet must not be the frame where it disappears.
        self.show_pending(&text, &attachments, reply_to.clone());
        let message = OutgoingMessage {
            text,
            attachments,
            reply_to,
        };
        if let Some((bot, thread)) = target {
            if let Some(id) = &thread {
                self.open_thread(id);
            } else {
                self.thread.clear();
                self.awaiting_root_thread = true;
                self.goto(Page::Thread);
            }
            self.link.send_message_to_bot(bot, thread, message, restore);
        } else {
            self.link.send_message(message, restore);
        }
    }

    /// Handles the two slash verbs in a bot conversation. Unknown slash text returns false
    /// and is sent as an ordinary line; a spoken refusal returns true and sends nothing.
    fn submit_slash(&mut self, text: &str) -> bool {
        let (word, rest) = match text.split_once(|c: char| c.is_whitespace()) {
            Some((word, rest)) => (word, rest.trim()),
            None => (text, ""),
        };
        if word != "/dispatch" && word != "/issue" {
            return false;
        }
        let Some(target) = self.composer_target() else {
            return false;
        };
        let Some(project) = target.project.clone() else {
            let refusal = if word == "/dispatch" {
                "No project in this conversation: add a project or switch to a project bot to dispatch."
            } else {
                "No project in this conversation: add a project or switch to a project bot to file an issue."
            };
            self.refuse_in_composer(refusal);
            return true;
        };
        if word == "/issue" {
            self.open_issue_compose(
                &project,
                Some(target.bot.clone()),
                rest.to_string(),
                String::new(),
            );
            self.draft = TextEdit::default();
            self.dismiss_error();
            return true;
        }
        if rest.is_empty() {
            self.refuse_in_composer("Write an instruction after /dispatch.");
            return true;
        }
        let restore = (self.conversation_key(), self.draft.text.clone());
        let key = send_key_of(&restore.0, &restore.1);
        if self.send_in_flight.contains(&key) {
            return true;
        }
        self.draft = TextEdit::default();
        self.dismiss_error();
        if !self.scripted {
            self.send_in_flight.push(key);
        }
        self.link
            .dispatch(target.bot, project, rest.to_string(), target.thread, restore);
        true
    }

    /// A typed refusal belongs in the composer, with the draft left where it was.
    fn refuse_in_composer(&mut self, words: &str) {
        self.error = Some(words.to_string());
        self.error_of_command = true;
    }

    /// Whether the composer's current draft is already on its way to the daemon. The send
    /// control reads this so a failing send cannot be pressed twice.
    pub fn send_busy(&self) -> bool {
        let draft = SendKey {
            key: self.conversation_key(),
            text: self.draft.text.clone(),
            attachments: self.pending_attachments.iter().map(|file| file.path.clone()).collect(),
            reply_to: self.reply_to.clone(),
        };
        self.send_in_flight.contains(&draft)
    }

    /// Takes back the optimistic person row a failed send was drawing: the daemon never
    /// stored it, so it must not outlive the failure.
    fn drop_pending(&mut self, sent: &SentDraft) {
        let want = (
            sent.text.trim().to_string(),
            sent.attachments.iter().map(|file| file.name.clone()).collect::<Vec<_>>(),
            sent.reply_to.clone(),
        );
        for captain in &mut self.snapshot.captains {
            for thread in &mut captain.threads {
                thread.entries.retain(|entry| {
                    !(entry.id.starts_with("pending-")
                        && entry.role == "person"
                        && entry_identity(entry) == want)
                });
            }
        }
    }

    /// Puts a refused draft back where it was typed, if the person has not already written
    /// over it. A conversation that is no longer on screen keeps it for when it returns.
    fn restore_draft(&mut self, key: &str, text: String) {
        if self.conversation_key() == key {
            if self.draft.text.is_empty() {
                self.draft = TextEdit::new(text);
            }
        } else {
            let held = self
                .conversation_drafts
                .entry(key.to_string())
                .or_insert_with(|| TextEdit::new(text.clone()));
            if held.text.is_empty() {
                *held = TextEdit::new(text);
            }
        }
    }

    /// Puts a refused message's whole draft back — words, pending files and reply target —
    /// if the person has not already written over it. A conversation no longer on screen
    /// keeps it for when it returns.
    fn restore_sent(&mut self, sent: SentDraft) {
        if self.conversation_key() == sent.key {
            if self.draft.text.is_empty() {
                self.draft = TextEdit::new(sent.text);
            }
            if self.pending_attachments.is_empty() {
                self.pending_attachments = sent.attachments;
            }
            if self.reply_to.is_none() {
                self.reply_to = sent.reply_to;
            }
        } else {
            let held = self
                .conversation_drafts
                .entry(sent.key.clone())
                .or_insert_with(|| TextEdit::new(sent.text.clone()));
            if held.text.is_empty() {
                *held = TextEdit::new(sent.text);
            }
            let extras = self.composer_extras.entry(sent.key).or_default();
            if extras.attachments.is_empty() {
                extras.attachments = sent.attachments;
            }
            if extras.reply_to.is_none() {
                extras.reply_to = sent.reply_to;
            }
        }
    }

    /// Adds the inline attach field's path as a pending chip and clears the field.
    pub fn attach_pending(&mut self) -> bool {
        let path = self.attach_path.text.trim().to_string();
        if path.is_empty() {
            return false;
        }
        self.add_attachment(&path);
        self.attach_path = TextEdit::default();
        true
    }

    /// Adds one pending attachment, absolute or relative to the thread's project root,
    /// labelled by its basename. The daemon resolves and validates it on send.
    pub fn add_attachment(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            return;
        }
        let name = attachment_name(path);
        self.pending_attachments.push(PendingAttachment {
            path: path.to_string(),
            name,
        });
    }

    pub fn remove_attachment(&mut self, index: usize) {
        if index < self.pending_attachments.len() {
            self.pending_attachments.remove(index);
        }
    }

    pub fn toggle_attach_field(&mut self) {
        if self.attach_open {
            self.attach_open = false;
            self.attach_path = TextEdit::default();
        } else {
            self.attach_open = true;
        }
    }

    pub fn close_attach_field(&mut self) {
        self.attach_open = false;
        self.attach_path = TextEdit::default();
    }

    /// Sets the entry the composer replies to. Only an entry in the shown thread is a
    /// valid target; nothing is invented for an unknown id.
    pub fn set_reply_target(&mut self, entry_id: &str) {
        let known = self.shown_thread().is_some_and(|thread| {
            thread
                .entries
                .iter()
                .any(|entry| entry.id == entry_id && !entry.id.starts_with("pending-"))
        });
        if known {
            self.reply_to = Some(entry_id.to_string());
        }
    }

    pub fn clear_reply_target(&mut self) {
        self.reply_to = None;
    }

    /// The entry the composer's reply bar names, when it is in the shown thread.
    pub fn reply_target_entry(&self) -> Option<&EntryView> {
        let id = self.reply_to.as_deref()?;
        self.shown_thread()?
            .entries
            .iter()
            .find(|entry| entry.id == id)
    }

    /// Whether the composer has something to send: words, or at least one pending file.
    pub fn has_composer_content(&self) -> bool {
        !self.draft.text.trim().is_empty() || !self.pending_attachments.is_empty()
    }

    /// The person's words, on screen at the moment of send, under an id the store will never use.
    fn show_pending(&mut self, text: &str, attachments: &[PendingAttachment], reply_to: Option<String>) {
        let thread = self.shown_thread_id();
        if thread.is_empty() {
            return;
        }
        self.pending_n += 1;
        let id = format!("pending-{}", self.pending_n);
        let Some(shown) = self
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|known| known.id == thread)
        else {
            return;
        };
        let mut parts = Vec::new();
        if !text.is_empty() || attachments.is_empty() {
            parts.push(PartView::Text(text.to_string()));
        }
        for file in attachments {
            parts.push(pending_file_part(file));
        }
        shown.entries.push(EntryView {
            id,
            role: "person".to_string(),
            parts,
            route: None,
            reply_to,
            duration_ms: None,
        });
    }

    /// The fixture's message route. Exact about the case the wire must one day carry.
    fn submit_scripted(&mut self, text: &str, attachments: &[PendingAttachment], reply_to: Option<String>) {
        let thread = self.shown_thread_id();
        let state = self
            .snapshot
            .captains
            .iter()
            .flat_map(|captain| captain.threads.iter())
            .find(|known| known.id == thread)
            .map(|known| known.live.state)
            .unwrap_or(TurnState::Idle);
        let open_ask = self
            .snapshot
            .asks
            .iter()
            .find(|ask| ask.thread == thread && ask.resolution == AskResolution::Open)
            .cloned();
        match state {
            TurnState::Working => self.hold_queued(&thread),
            TurnState::Waiting => {
                if let Some(ask) = open_ask
                    && !text.is_empty()
                {
                    self.answer_ask(&ask.id, text);
                }
                self.say_on(&thread, text, attachments, reply_to);
            }
            TurnState::Idle => {
                self.say_on(&thread, text, attachments, reply_to);
                if let Some((entry, steps)) = crate::demo::turn(&thread) {
                    let mut cues = Cues::new(&thread, entry, steps);
                    cues.offset = self.clock;
                    self.cues = Some(cues);
                }
            }
        }
    }

    /// Holds one message for the streaming captain's next turn: the engine steers it, the
    /// composer counts it.
    fn hold_queued(&mut self, thread: &str) {
        if let Some(shown) = self
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|known| known.id == thread)
        {
            shown.live.queued += 1;
        }
    }

    /// The person's words take their place on a thread's record.
    fn say_on(&mut self, thread: &str, text: &str, attachments: &[PendingAttachment], reply_to: Option<String>) {
        if let Some(shown) = self
            .snapshot
            .captains
            .iter_mut()
            .flat_map(|captain| captain.threads.iter_mut())
            .find(|known| known.id == thread)
        {
            let mut parts = Vec::new();
            if !text.is_empty() || attachments.is_empty() {
                parts.push(PartView::Text(text.to_string()));
            }
            for file in attachments {
                parts.push(pending_file_part(file));
            }
            shown.entries.push(EntryView {
                id: format!("p{}", shown.entries.len() + 1),
                role: "person".to_string(),
                parts,
                route: None,
                reply_to,
                duration_ms: None,
            });
        }
    }

    /// Opens the palette over whatever page is showing.
    pub fn open_palette(&mut self) {
        self.palette = Some(Palette::open());
        self.close_issue_popover();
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

    /// Puts the daemon's complaint away. The strip's own control does this, and so does the
    /// next thing the person asks for: a complaint they have already answered is noise.
    pub fn dismiss_error(&mut self) {
        self.error = None;
        self.error_of_command = false;
        self.ask_failures.clear();
    }

    /// Whether the error on screen is already carried under a Home inbox ask, so the
    /// composer's strip does not say the same refusal twice.
    pub fn error_shown_inline(&self) -> bool {
        self.page == Page::Home
            && self
                .error
                .as_deref()
                .is_some_and(|error| self.ask_failures.values().any(|known| known == error))
    }

    /// What to do next about the error, when the daemon's own words give no instruction.
    pub fn error_hint(&self) -> Option<&'static str> {
        let error = self.error.as_deref()?.to_lowercase();
        let names_its_own_fix = error.contains("attachment")
            || error.contains("reply")
            || (error.contains("entry ") && error.contains("not found"));
        let says_what_to_do = names_its_own_fix
            || [
                "run ", "start ", "write ", "create ", "config", "check ", "add ", "install ",
                "connect", "set ",
            ]
            .iter()
            .any(|word| error.contains(word));
        (!says_what_to_do).then_some("Check that monkeyd is running, then try again.")
    }

    /// Closes any property popover, the "+" menu, the compatibility status flag and the
    /// pulls scope menu.
    pub fn close_issue_popover(&mut self) {
        self.issue_popover = None;
        self.issue_add_property = None;
        self.status_menu = false;
        self.pulls_scope_menu_open = false;
    }

    fn sync_status_menu(&mut self) {
        self.status_menu = matches!(
            &self.issue_popover,
            Some(OpenPopover {
                target: PropertyTarget::Issue(_),
                kind: PropertyKind::Status,
            })
        );
    }

    /// Opens or closes one property popover over the detail or the compose modal.
    pub fn toggle_property_popover(&mut self, target: PropertyTarget, kind: PropertyKind) {
        let same = self
            .issue_popover
            .as_ref()
            .is_some_and(|open| open.target == target && open.kind == kind);
        self.issue_add_property = None;
        if same {
            self.issue_popover = None;
        } else {
            if matches!(kind, PropertyKind::Labels) {
                self.reset_label_input(&target);
            }
            self.issue_popover = Some(OpenPopover { target, kind });
            self.issue_edit_error = None;
        }
        self.sync_status_menu();
    }

    /// Opens or closes the detail's "+" add-property menu.
    pub fn toggle_add_property_menu(&mut self, target: PropertyTarget) {
        if self.issue_add_property.is_some() {
            self.issue_add_property = None;
        } else {
            self.issue_popover = None;
            self.issue_add_property = Some(OpenAddProperty { target });
        }
        self.status_menu = false;
    }

    /// Picks one of the four properties from the "+" menu: swaps to its popover.
    pub fn open_property_from_add(&mut self, target: PropertyTarget, kind: PropertyKind) {
        self.issue_add_property = None;
        if matches!(kind, PropertyKind::Labels) {
            self.reset_label_input(&target);
        }
        self.issue_popover = Some(OpenPopover { target, kind });
        self.issue_edit_error = None;
        self.sync_status_menu();
    }

    fn reset_label_input(&mut self, target: &PropertyTarget) {
        match target {
            PropertyTarget::Issue(_) => self.issue_label_input = TextEdit::default(),
            PropertyTarget::Compose => {
                if let Some(compose) = self.issue_compose.as_mut() {
                    compose.label_input = TextEdit::default();
                }
            }
        }
    }

    /// The label input's TextEdit for whichever popover is editing labels.
    pub fn property_label_input(&self, target: &PropertyTarget) -> Option<&TextEdit> {
        match target {
            PropertyTarget::Issue(_) => Some(&self.issue_label_input),
            PropertyTarget::Compose => self.issue_compose.as_ref().map(|compose| &compose.label_input),
        }
    }

    pub fn property_label_input_mut(&mut self, target: &PropertyTarget) -> Option<&mut TextEdit> {
        match target {
            PropertyTarget::Issue(_) => Some(&mut self.issue_label_input),
            PropertyTarget::Compose => self.issue_compose.as_mut().map(|compose| &mut compose.label_input),
        }
    }

    pub fn target_status(&self, target: &PropertyTarget) -> Option<Status> {
        match target {
            PropertyTarget::Issue(key) => self.issue_by_key(key).map(|issue| issue.status),
            PropertyTarget::Compose => self.issue_compose.as_ref().map(|compose| compose.status),
        }
    }

    pub fn target_priority(&self, target: &PropertyTarget) -> Option<Option<IssuePriority>> {
        match target {
            PropertyTarget::Issue(key) => self.issue_by_key(key).map(|issue| issue.priority),
            PropertyTarget::Compose => self.issue_compose.as_ref().map(|compose| compose.priority),
        }
    }

    pub fn target_assignee(&self, target: &PropertyTarget) -> Option<Option<String>> {
        match target {
            PropertyTarget::Issue(key) => self.issue_by_key(key).map(|issue| issue.assignee.clone()),
            PropertyTarget::Compose => self.issue_compose.as_ref().map(|compose| compose.assignee.clone()),
        }
    }

    pub fn target_labels(&self, target: &PropertyTarget) -> Vec<String> {
        match target {
            PropertyTarget::Issue(key) => self
                .issue_by_key(key)
                .map(|issue| issue.labels.clone())
                .unwrap_or_default(),
            PropertyTarget::Compose => self
                .issue_compose
                .as_ref()
                .map(|compose| compose.labels.clone())
                .unwrap_or_default(),
        }
    }

    /// Labels the popover offers: the current ones, then every label in use across the
    /// loaded issues, first-seen order kept and duplicates dropped.
    pub fn property_label_options(&self, target: &PropertyTarget) -> Vec<String> {
        let mut rows = self.target_labels(target);
        for issue in &self.snapshot.issues {
            for label in &issue.labels {
                let label = label.trim();
                if !label.is_empty() && !rows.iter().any(|known| known == label) {
                    rows.push(label.to_string());
                }
            }
        }
        rows
    }

    /// The assignee roster: the real bots read for an issue, the compose project's own bots
    /// plus the root bot for the modal.
    pub fn property_assignee_options(&self, target: &PropertyTarget) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = Vec::new();
        match target {
            PropertyTarget::Compose => {
                if let Some(compose) = self.issue_compose.as_ref() {
                    return self.issue_compose_assignees(&compose.project);
                }
            }
            PropertyTarget::Issue(_) => {}
        }
        for bot in &self.snapshot.bots {
            if rows.iter().any(|(id, _)| id == &bot.id) {
                continue;
            }
            rows.push((bot.id.clone(), bot.name.clone()));
        }
        if rows.is_empty() {
            for captain in &self.snapshot.captains {
                if !rows.iter().any(|(id, _)| id == &captain.id) {
                    rows.push((captain.id.clone(), captain.name.clone()));
                }
            }
        }
        rows
    }

    /// Whether any text field currently holds focus, so a single-key property shortcut never
    /// steals a letter from typing.
    pub fn text_input_focused(&self) -> bool {
        self.draft.focused
            || self.attach_path.focused
            || self.project_repo.focused
            || self.project_folder.focused
            || self.issue_search.focused
            || self.issue_label_input.focused
            || self.issue_comment.focused
            || self.palette.as_ref().is_some_and(|palette| palette.query.focused)
            || self.home_ask_drafts.values().any(|draft| draft.focused)
            || self.conversation_drafts.values().any(|draft| draft.focused)
            || self.issue_compose.as_ref().is_some_and(|compose| {
                compose.title.focused
                    || compose.body.focused
                    || compose.label_input.focused
                    || compose.pull_request.focused
            })
    }

    /// Opens the matching detail property popover from its single-key shortcut (`S`, `P`,
    /// `A`, `L`) when the issue detail is focused and no text input has focus.
    pub fn open_property_shortcut(&mut self, kind: PropertyKind) -> bool {
        if self.issue_compose.is_some()
            || self.active_pull.is_some()
            || !self.issues_open
            || !matches!(self.page, Page::Home | Page::Thread)
            || self.text_input_focused()
        {
            return false;
        }
        let Some(target) = self
            .selected_issue
            .as_deref()
            .and_then(|key| self.issue_by_key(key))
            .map(|issue| PropertyTarget::Issue(issue.qualified()))
        else {
            return false;
        };
        if matches!(kind, PropertyKind::Labels) {
            self.reset_label_input(&target);
        }
        self.issue_add_property = None;
        self.issue_popover = Some(OpenPopover { target, kind });
        self.issue_edit_error = None;
        self.sync_status_menu();
        true
    }

    fn apply_issue_changes_local(&mut self, key: &str, changes: &IssueChanges) -> bool {
        let Some(mut issue) = self.issue_by_key(key).cloned() else {
            return false;
        };
        if let Some(title) = &changes.title {
            issue.title = title.clone();
        }
        if let Some(description) = &changes.description {
            issue.body = description.clone();
        }
        if let Some(status) = &changes.status {
            issue.status = Status::parse(status);
        }
        if let Some(assignee) = &changes.assignee {
            issue.assignee = assignee.clone();
        }
        if let Some(priority) = &changes.priority {
            issue.priority = *priority;
        }
        if let Some(labels) = &changes.labels {
            issue.labels = labels.clone();
        }
        self.store_issue(issue);
        true
    }

    /// Sends one partial edit through `POST /issues/{project}/{issue}/edit` with only the
    /// changed key; in fixture scenes the issue updates locally. A second submit while one
    /// is in flight is ignored, and the current value is never changed before the answer.
    fn send_issue_edit(
        &mut self,
        target: &PropertyTarget,
        changes: IssueChanges,
        clear_label_input: bool,
        close_popover: bool,
    ) -> bool {
        let PropertyTarget::Issue(key) = target else {
            return false;
        };
        let Some(issue) = self.issue_by_key(key).cloned() else {
            return false;
        };
        if self.fixture || self.scripted {
            let qualified = issue.qualified();
            if !self.apply_issue_changes_local(&qualified, &changes) {
                return false;
            }
            if clear_label_input {
                self.issue_label_input = TextEdit::default();
            }
            if close_popover {
                self.close_issue_popover();
            }
            return true;
        }
        if self.issue_edit_busy {
            return false;
        }
        let project = if !issue.project.trim().is_empty() {
            issue.project.clone()
        } else {
            self.snapshot
                .project
                .as_ref()
                .map(|project| project.id.clone())
                .unwrap_or_default()
        };
        self.issue_edit_busy = true;
        self.issue_edit_error = None;
        if close_popover {
            self.close_issue_popover();
        }
        self.link
            .edit_issue(target.clone(), project, issue.id.clone(), changes, clear_label_input);
        true
    }

    /// Chooses a status from the popover: sends `{"status": ...}` through the edit route.
    pub fn select_issue_status(&mut self, target: PropertyTarget, status: Status) {
        match &target {
            PropertyTarget::Compose => {
                if let Some(compose) = self.issue_compose.as_mut() {
                    compose.status = status;
                    compose.escape_armed = false;
                }
                self.close_issue_popover();
            }
            PropertyTarget::Issue(key) => {
                if self.issue_by_key(key).map(|issue| issue.status) == Some(status) {
                    self.close_issue_popover();
                    return;
                }
                let changes = IssueChanges {
                    status: Some(status.as_str().to_string()),
                    ..IssueChanges::default()
                };
                let _ = self.send_issue_edit(&target, changes, false, true);
            }
        }
    }

    /// Chooses a priority (or None to clear): sends `{"priority": ...}` or null.
    pub fn select_issue_priority(&mut self, target: PropertyTarget, priority: Option<IssuePriority>) {
        match &target {
            PropertyTarget::Compose => {
                if let Some(compose) = self.issue_compose.as_mut() {
                    compose.priority = priority;
                    compose.escape_armed = false;
                }
                self.close_issue_popover();
            }
            PropertyTarget::Issue(key) => {
                if self.issue_by_key(key).map(|issue| issue.priority) == Some(priority) {
                    self.close_issue_popover();
                    return;
                }
                let changes = IssueChanges {
                    priority: Some(priority),
                    ..IssueChanges::default()
                };
                let _ = self.send_issue_edit(&target, changes, false, true);
            }
        }
    }

    /// Chooses an assignee bot (or None to unassign): sends `{"assignee": bot}` or null.
    pub fn select_issue_assignee(&mut self, target: PropertyTarget, assignee: Option<String>) {
        let assignee = assignee.filter(|value| !value.trim().is_empty());
        match &target {
            PropertyTarget::Compose => {
                if let Some(compose) = self.issue_compose.as_mut() {
                    compose.assignee = assignee;
                    compose.escape_armed = false;
                }
                self.close_issue_popover();
            }
            PropertyTarget::Issue(key) => {
                if self.issue_by_key(key).map(|issue| issue.assignee.clone()) == Some(assignee.clone()) {
                    self.close_issue_popover();
                    return;
                }
                let changes = IssueChanges {
                    assignee: Some(assignee),
                    ..IssueChanges::default()
                };
                let _ = self.send_issue_edit(&target, changes, false, true);
            }
        }
    }

    fn send_issue_labels(&mut self, target: &PropertyTarget, labels: Vec<String>, clear_label_input: bool) {
        match target {
            PropertyTarget::Compose => {
                if let Some(compose) = self.issue_compose.as_mut() {
                    compose.labels = labels;
                    compose.escape_armed = false;
                    if clear_label_input {
                        compose.label_input = TextEdit::default();
                    }
                }
            }
            PropertyTarget::Issue(_) => {
                let changes = IssueChanges {
                    labels: Some(labels),
                    ..IssueChanges::default()
                };
                let _ = self.send_issue_edit(target, changes, clear_label_input, false);
            }
        }
    }

    /// Toggles one label off or on, sending the whole resulting list (empty clears labels).
    pub fn toggle_issue_label(&mut self, target: PropertyTarget, label: &str) {
        if self.issue_edit_busy {
            return;
        }
        let label = label.trim();
        if label.is_empty() {
            return;
        }
        let mut labels = self.target_labels(&target);
        if let Some(index) = labels.iter().position(|known| known == label) {
            labels.remove(index);
        } else {
            labels.push(label.to_string());
        }
        self.send_issue_labels(&target, labels, false);
    }

    /// Removes one label; removing the last sends `[]`, which clears the issue's labels.
    pub fn remove_issue_label(&mut self, target: PropertyTarget, label: &str) {
        if self.issue_edit_busy {
            return;
        }
        let labels = self.target_labels(&target);
        let next: Vec<String> = labels.into_iter().filter(|known| known != label).collect();
        self.send_issue_labels(&target, next, false);
    }

    /// Adds the trimmed label typed in the popover's input on Enter. Blank or duplicate
    /// input sends nothing.
    pub fn add_issue_label(&mut self, target: PropertyTarget) {
        if self.issue_edit_busy {
            return;
        }
        let Some(raw) = self
            .property_label_input(&target)
            .map(|input| input.text.trim().to_string())
        else {
            return;
        };
        if raw.is_empty() {
            return;
        }
        let mut labels = self.target_labels(&target);
        if labels.iter().any(|known| known == &raw) {
            self.reset_label_input(&target);
            return;
        }
        labels.push(raw);
        self.send_issue_labels(&target, labels, true);
    }

    /// The bot that posts a comment on an issue: the filing bot as the payload names it,
    /// else the root bot. No person identity is invented.
    pub fn issue_comment_bot(&self, issue: &IssueView) -> Option<String> {
        let filing = issue.captain.trim();
        if !filing.is_empty() {
            return Some(filing.to_string());
        }
        if let Some(root) = self.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root) {
            return Some(root.id.clone());
        }
        let home_root = self.snapshot.home.root_bot.trim();
        (!home_root.is_empty()).then(|| home_root.to_string())
    }

    /// Posts the pinned comment composer's draft through the existing comment route. A
    /// refusal keeps the draft and shows the daemon's words; a success clears it.
    pub fn submit_issue_comment(&mut self, key: &str) {
        if self.issue_comment_busy {
            return;
        }
        let body = self.issue_comment.text.trim().to_string();
        if body.is_empty() {
            return;
        }
        let Some(issue) = self.issue_by_key(key).cloned() else {
            return;
        };
        let Some(bot) = self.issue_comment_bot(&issue) else {
            self.issue_comment_error =
                Some("No bot is available to comment on this issue.".to_string());
            return;
        };
        let project = if !issue.project.trim().is_empty() {
            issue.project.clone()
        } else {
            self.snapshot
                .project
                .as_ref()
                .map(|project| project.id.clone())
                .unwrap_or_default()
        };
        if self.fixture || self.scripted {
            let mut full = issue.clone();
            full.comments.push(IssueCommentView {
                id: format!("local-{}", full.comments.len() + 1),
                bot,
                at: String::new(),
                body,
                dispatch: None,
            });
            self.store_issue(full);
            self.issue_comment = TextEdit::default();
            self.issue_comment_error = None;
            self.show_toast(ToastKind::Success, "Comment posted");
            return;
        }
        self.issue_comment_busy = true;
        self.issue_comment_error = None;
        self.link
            .comment_issue(issue.qualified(), project, issue.id.clone(), bot, body);
    }

    /// Opens or closes the issues surface full-width beside the rail.
    pub fn toggle_issues_full(&mut self) {
        self.issues_full = !self.issues_full;
        if self.issues_full {
            self.issues_open = true;
            self.close_issue_popover();
        }
    }

    /// Opens one issue from a Home or Work row: leaves a page that has no sidebar for
    /// Home first, then shows the issue detail in the pane.
    pub fn open_issue_from_home(&mut self, key: &str) {
        if !matches!(self.page, Page::Home | Page::Thread) {
            self.go_home();
        }
        self.open_issue(key);
    }

    /// Moves the palette's selection by `step`, clamped to the rows there are.
    pub fn move_palette(&mut self, step: isize) {
        let captains = self.snapshot.captains.clone();
        let projects = self.palette_projects();
        let places = self.places();
        let Some(palette) = &mut self.palette else {
            return;
        };
        let count = palette.items(&captains, &projects, places).len();
        palette.selected = step_selectable(palette.selected, count, step, |_| true);
    }

    /// The palette's effective selected row, clamped to the rows matching the query.
    pub fn palette_selected_index(&self) -> Option<usize> {
        let palette = self.palette.as_ref()?;
        let projects = self.palette_projects();
        let count = palette
            .items(&self.snapshot.captains, &projects, self.places())
            .len();
        (count > 0).then(|| palette.selected.min(count - 1))
    }

    /// The key of the palette's selected row, for `aria-activedescendant` and scrolling it
    /// into view.
    pub fn palette_selected_key(&self) -> Option<String> {
        self.palette_selected_index()
            .map(|index| format!("palette-item-{index}"))
    }

    /// The command under the palette's selection, if the palette is open.
    pub fn chosen(&self) -> Option<PaletteCommand> {
        let palette = self.palette.as_ref()?;
        let projects = self.palette_projects();
        let items = palette.items(&self.snapshot.captains, &projects, self.places());
        items
            .get(palette.selected.min(items.len().saturating_sub(1)))
            .cloned()
    }

    pub fn places(&self) -> Places {
        Places {
            rail_open: self.rail_open,
            plan_open: self.plan_open,
        }
    }

    /// The projects the palette names: the active project first, then every project the
    /// window has read a name for. Duplicates collapse so one project is one entry.
    pub fn palette_projects(&self) -> Vec<(String, String)> {
        let mut projects: Vec<(String, String)> = Vec::new();
        let mut add = |id: &str, name: &str| {
            if !id.is_empty() && !projects.iter().any(|(known, _)| known == id) {
                projects.push((id.to_string(), name.to_string()));
            }
        };
        if let Some(project) = &self.snapshot.project {
            add(&project.id, &project.name);
        }
        for (id, name) in &self.snapshot.project_names {
            add(id, name);
        }
        for project in &self.snapshot.home.projects {
            add(&project.id, &project.name);
        }
        projects
    }

    /// The palette query being edited.
    pub fn palette_query_edit(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.palette.as_mut()?.query)
    }

    /// Runs the command under the palette's selection and closes it. Returns the control that
    /// should take focus when the command opened a prefilled flow.
    pub fn run_palette(&mut self) -> Option<&'static str> {
        let command = self.chosen()?;
        self.palette = None;
        match command.action {
            PaletteAction::Settings => {
                self.open_settings();
                None
            }
            PaletteAction::ToggleRail => {
                self.rail_open = !self.rail_open;
                None
            }
            PaletteAction::TogglePlan => {
                self.plan_open = !self.plan_open;
                None
            }
            PaletteAction::Home => {
                self.go_home();
                None
            }
            PaletteAction::Pulls => {
                self.open_pulls(None);
                None
            }
            PaletteAction::Talk(id) => {
                if self.bot(&id).is_some() {
                    self.open_bot(&id);
                } else {
                    self.open_captain(&id);
                }
                None
            }
            PaletteAction::Issues(project) => {
                self.open_project_issues(&project);
                None
            }
            PaletteAction::FileIssue(project) => {
                self.file_issue_in(&project);
                Some("issue-compose-title")
            }
            PaletteAction::Dispatch(project) => {
                self.prefill_dispatch(&project);
                Some("draft")
            }
        }
    }

    /// Shows a project's issue list in the pane beside the page, pinned to that project.
    /// The pane lives beside Home and a conversation, so another page goes Home first.
    pub fn open_project_issues(&mut self, project: &str) {
        if !matches!(self.page, Page::Home | Page::Thread) {
            self.go_home();
        }
        self.issue_compose = None;
        self.active_pull = None;
        self.selected_issue = None;
        self.close_issue_popover();
        self.issue_edit_error = None;
        self.issue_detail_error = None;
        self.issue_pin = (!project.trim().is_empty()).then(|| project.to_string());
        self.issues_open = true;
        self.issues_full = false;
    }

    /// The bot the composer would speak to on this page, with its conversation and project.
    pub fn composer_target(&self) -> Option<ComposerTarget> {
        match &self.page {
            Page::Home | Page::Triage => {
                let bot = self.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root)?;
                Some(ComposerTarget {
                    bot: bot.id.clone(),
                    name: bot.name.clone(),
                    thread: bot.thread.clone().or_else(|| self.root_conversation()),
                    project: bot.project.clone().filter(|project| !project.is_empty()),
                })
            }
            Page::Thread => {
                let thread = self.shown_thread_id();
                let captain = self.captain_of(&thread)?;
                let id = captain.id.clone();
                let name = captain.name.clone();
                if let Some(bot) = self.bot(&id) {
                    return Some(ComposerTarget {
                        bot: id,
                        name: bot.name.clone(),
                        thread: (!thread.is_empty()).then_some(thread),
                        project: bot.project.clone().filter(|project| !project.is_empty()),
                    });
                }
                let root = self.is_root(&id)
                    || (self.snapshot.bots.is_empty()
                        && self.snapshot.home.root_bot.is_empty()
                        && self
                            .snapshot
                            .captains
                            .first()
                            .is_some_and(|first| first.id == id));
                let project = self
                    .snapshot
                    .home
                    .threads
                    .iter()
                    .find(|brief| brief.id == thread)
                    .and_then(|brief| brief.project.clone())
                    .filter(|project| !project.is_empty())
                    .or_else(|| {
                        (!root)
                            .then(|| self.snapshot.project.as_ref().map(|project| project.id.clone()))
                            .flatten()
                    });
                Some(ComposerTarget {
                    bot: id,
                    name,
                    thread: (!thread.is_empty()).then_some(thread),
                    project,
                })
            }
            Page::Bot(id) | Page::BotInbox(id) => {
                let bot = self.bot(id)?;
                Some(ComposerTarget {
                    bot: bot.id.clone(),
                    name: bot.name.clone(),
                    thread: bot.thread.clone(),
                    project: bot.project.clone().filter(|project| !project.is_empty()),
                })
            }
            _ => None,
        }
    }

    /// The two slash commands, filtered as the draft is typed. Only a bot conversation's
    /// composer offers them.
    pub fn slash_suggestions(&self) -> Vec<(&'static str, &'static str)> {
        if self.composer_target().is_none() {
            return Vec::new();
        }
        slash_suggestions(&self.draft.text)
    }

    /// Completes a slash command into the composer, ready for its argument.
    pub fn complete_slash(&mut self, name: &str) {
        self.draft = TextEdit::new(format!("{name} "));
        self.suggestions_changed();
    }

    /// The visible composer suggestion rows: slash verbs first, then bot mentions, and none
    /// while Escape has put the list away for the current draft.
    pub fn suggestion_rows(&self) -> Vec<ComposerSuggestion> {
        if self.suggestions_dismissed {
            return Vec::new();
        }
        let mut rows: Vec<ComposerSuggestion> = self
            .slash_suggestions()
            .into_iter()
            .map(|(name, hint)| ComposerSuggestion::Slash { name, hint })
            .collect();
        rows.extend(
            self.mention_suggestions()
                .into_iter()
                .map(|suggestion| ComposerSuggestion::Mention {
                    id: suggestion.id,
                    name: suggestion.name,
                    detail: suggestion.detail,
                }),
        );
        rows
    }

    /// The highlighted row among the visible suggestion rows, clamped to the list that exists.
    pub fn highlighted_suggestion(&self) -> Option<usize> {
        let count = self.suggestion_rows().len();
        (count > 0).then(|| self.suggestion_selected.min(count - 1))
    }

    /// The key of the highlighted suggestion row, for `aria-activedescendant` and scrolling it
    /// into view.
    pub fn highlighted_suggestion_key(&self) -> Option<String> {
        let rows = self.suggestion_rows();
        let index = self.highlighted_suggestion()?;
        Some(rows[index].key(index))
    }

    /// Moves the highlighted suggestion row by `step`, clamped to the selectable rows.
    pub fn move_suggestion(&mut self, step: isize) {
        let count = self.suggestion_rows().len();
        self.suggestion_selected = step_selectable(self.suggestion_selected, count, step, |_| true);
    }

    /// Accepts the highlighted suggestion row: completes the slash command or picks the
    /// mention. False when no row is visible.
    pub fn accept_suggestion(&mut self) -> bool {
        let rows = self.suggestion_rows();
        let Some(index) = self.highlighted_suggestion() else {
            return false;
        };
        match rows[index].clone() {
            ComposerSuggestion::Slash { name, .. } => {
                self.complete_slash(name);
                true
            }
            ComposerSuggestion::Mention { id, name, .. } => {
                self.pick_mention(&id, &name);
                true
            }
        }
    }

    /// Escape puts the suggestion list away without touching the draft; typing opens it again.
    pub fn dismiss_suggestions(&mut self) {
        self.suggestions_dismissed = true;
    }

    /// The draft changed: the filtered list is a new list, so its first row leads and a
    /// dismissed list opens again.
    pub fn suggestions_changed(&mut self) {
        self.suggestion_selected = 0;
        self.suggestions_dismissed = false;
    }

    /// The bot names the active `@` fragment matches, from the bots read.
    pub fn mention_suggestions(&self) -> Vec<MentionSuggestion> {
        if !matches!(self.page, Page::Home | Page::Triage | Page::Thread | Page::Bot(_) | Page::BotInbox(_)) {
            return Vec::new();
        }
        let Some(fragment) = active_mention(&self.draft.text) else {
            return Vec::new();
        };
        let fragment = fragment.to_lowercase();
        let bots: Vec<(String, String, Option<String>)> = if !self.snapshot.bots.is_empty() {
            self.snapshot
                .bots
                .iter()
                .map(|bot| {
                    let detail = match &bot.project {
                        Some(project) if !project.is_empty() => {
                            format!("{} · {}", bot.kind.label(), self.project_name(project))
                        }
                        _ => bot.kind.label().to_string(),
                    };
                    (bot.id.clone(), bot.name.clone(), Some(detail))
                })
                .collect()
        } else {
            self.snapshot
                .captains
                .iter()
                .map(|captain| (captain.id.clone(), captain.name.clone(), None))
                .collect()
        };
        bots.into_iter()
            .filter(|(_, name, _)| fragment.is_empty() || name.to_lowercase().contains(&fragment))
            .map(|(id, name, detail)| MentionSuggestion { id, name, detail })
            .collect()
    }

    /// Picks a mention: the bot's conversation opens and its name replaces the fragment in
    /// the composer. Navigation only — nothing is sent.
    pub fn pick_mention(&mut self, id: &str, name: &str) {
        let inserted = insert_mention(&self.draft.text, name);
        if self.bot(id).is_some() {
            self.open_bot(id);
        } else {
            self.open_captain(id);
        }
        self.draft = TextEdit::new(inserted);
        self.suggestions_changed();
        self.dismiss_error();
    }

    /// The title and description the issue compose starts with, drawn from the shown
    /// conversation: the latest person line as the title, the latest bot reply as the body.
    fn issue_compose_seed(&self) -> (String, String) {
        let Some(thread) = self.shown_thread() else {
            return (String::new(), String::new());
        };
        let mut title = String::new();
        let mut description = String::new();
        for entry in thread.entries.iter().rev() {
            let Some(text) = entry.parts.iter().find_map(|part| match part {
                PartView::Text(text) => {
                    let text = text.trim();
                    (!text.is_empty()).then_some(text)
                }
                _ => None,
            }) else {
                continue;
            };
            if entry.role == "person" && title.is_empty() {
                title = text.lines().next().unwrap_or_default().trim().to_string();
            } else if entry.role != "person" && entry.role != "routine" && description.is_empty() {
                description = text.to_string();
            }
            if !title.is_empty() && !description.is_empty() {
                break;
            }
        }
        if title.is_empty() {
            let thread_title = thread.title.trim();
            if !thread_title.is_empty() && thread_title != "New thread" {
                title = thread_title.to_string();
            }
        }
        (title, description)
    }

    /// Opens the issue compose in the issues pane, prefilled from conversation context.
    pub fn file_issue_in(&mut self, project: &str) {
        let seed = self.issue_compose_seed();
        let target = self.composer_target();
        let bot = target
            .as_ref()
            .filter(|target| target.project.as_deref() == Some(project))
            .map(|target| target.bot.clone())
            .or_else(|| {
                self.snapshot
                    .bots
                    .iter()
                    .find(|bot| {
                        bot.kind == BotKind::Project && bot.project.as_deref() == Some(project)
                    })
                    .map(|bot| bot.id.clone())
            })
            .or_else(|| {
                self.snapshot
                    .bots
                    .iter()
                    .find(|bot| bot.project.as_deref() == Some(project))
                    .map(|bot| bot.id.clone())
            });
        self.open_issue_compose(project, bot, seed.0, seed.1);
    }

    /// Opens the new-issue modal over the window for one project and bot, prefilled with
    /// the title and description given (the conversation's words or a slash command's).
    pub fn open_issue_compose(
        &mut self,
        project: &str,
        bot: Option<String>,
        title: String,
        body: String,
    ) {
        if !matches!(self.page, Page::Home | Page::Thread) {
            self.go_home();
        }
        self.issue_compose = Some(IssueCompose {
            project: project.to_string(),
            bot,
            title: TextEdit::new(title),
            body: TextEdit::new(body),
            status: Status::Todo,
            priority: None,
            labels: Vec::new(),
            label_input: TextEdit::default(),
            assignee: None,
            pull_request: TextEdit::default(),
            dispatch: None,
            thread: None,
            details_open: false,
            picker: None,
            create_more: false,
            escape_armed: false,
            busy: false,
            error: None,
        });
        self.active_pull = None;
        self.selected_issue = None;
        self.close_issue_popover();
        self.issue_edit_error = None;
        self.issue_detail_error = None;
        self.issues_open = true;
    }

    /// The bots allowed in a project, as the window's own bots read names them: the
    /// project's own bots and the root bot (which acts everywhere).
    pub fn issue_compose_assignees(&self, project: &str) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = Vec::new();
        for bot in &self.snapshot.bots {
            let allowed = bot.kind == BotKind::Root
                || bot.project.as_deref() == Some(project);
            if !allowed {
                continue;
            }
            if rows.iter().any(|(id, _)| id == &bot.id) {
                continue;
            }
            rows.push((bot.id.clone(), bot.name.clone()));
        }
        rows
    }

    /// The dispatches this project already carries, from the window's dispatch records:
    /// Home's changed list and the thread live maps.
    pub fn issue_compose_dispatches(&self, project: &str) -> Vec<(String, String)> {
        let mut records: Vec<&ConversationDispatch> = Vec::new();
        for dispatch in &self.snapshot.home.changed_dispatches {
            records.push(dispatch);
        }
        for captain in &self.snapshot.captains {
            for thread in &captain.threads {
                for dispatch in thread.live.dispatches.values() {
                    records.push(dispatch);
                }
            }
        }
        let mut rows: Vec<(String, String)> = Vec::new();
        for dispatch in records {
            if dispatch.id.trim().is_empty() || rows.iter().any(|(id, _)| id == &dispatch.id) {
                continue;
            }
            if dispatch.project != project {
                continue;
            }
            let state = match dispatch.state.as_str() {
                "queued" => "waiting",
                "running" => "working",
                other => other,
            };
            let detail = dispatch
                .result
                .as_ref()
                .map(|result| result.summary.lines().next().unwrap_or_default().trim().to_string())
                .filter(|summary| !summary.is_empty())
                .unwrap_or_else(|| dispatch.assignment.clone());
            let label = if detail.is_empty() {
                format!("{state} · {}", short_issue_id(&dispatch.id))
            } else {
                format!("{state} · {detail}")
            };
            rows.push((dispatch.id.clone(), label));
        }
        rows
    }

    /// The threads this project already carries, from Home's thread briefs and the bots the
    /// rail read.
    pub fn issue_compose_threads(&self, project: &str) -> Vec<(String, String)> {
        let bot_name = |bot: &str| {
            self.snapshot
                .bots
                .iter()
                .find(|known| known.id == bot)
                .map(|known| known.name.clone())
                .or_else(|| {
                    self.snapshot
                        .captains
                        .iter()
                        .find(|known| known.id == bot)
                        .map(|known| known.name.clone())
                })
                .unwrap_or_else(|| bot.to_string())
        };
        let bot_project = |bot: &str| {
            self.snapshot
                .bots
                .iter()
                .find(|known| known.id == bot)
                .and_then(|known| known.project.clone())
        };
        let mut rows: Vec<(String, String)> = Vec::new();
        for brief in &self.snapshot.home.threads {
            if brief.project.as_deref() != Some(project) {
                continue;
            }
            if rows.iter().any(|(id, _)| id == &brief.id) {
                continue;
            }
            let name = bot_name(&brief.bot);
            let last = brief.last_text.trim();
            let detail = if last.is_empty() {
                short_issue_id(&brief.id)
            } else {
                short_title(last)
            };
            rows.push((brief.id.clone(), format!("{name} · {detail}")));
        }
        for captain in &self.snapshot.captains {
            let Some(owner_project) = bot_project(&captain.id) else {
                continue;
            };
            if owner_project != project {
                continue;
            }
            for thread in &captain.threads {
                if rows.iter().any(|(id, _)| id == &thread.id) {
                    continue;
                }
                let title = thread.title.trim();
                let detail = if title.is_empty() || title == "New thread" {
                    short_issue_id(&thread.id)
                } else {
                    short_title(title)
                };
                rows.push((thread.id.clone(), format!("{} · {detail}", captain.name)));
            }
        }
        for bot in &self.snapshot.bots {
            if bot.project.as_deref() != Some(project) {
                continue;
            }
            let Some(thread) = bot.thread.as_ref() else {
                continue;
            };
            if rows.iter().any(|(id, _)| id == thread) {
                continue;
            }
            rows.push((thread.clone(), format!("{} · {}", bot.name, short_issue_id(thread))));
        }
        rows
    }

    /// Files the issue compose through the project's issue route: title and description
    /// plus whichever optional enrichment fields the person set. Refusals keep the whole
    /// form (and every typed value) in place.
    pub fn submit_issue_compose(&mut self) {
        let Some(compose) = self.issue_compose.as_mut() else {
            return;
        };
        if compose.busy {
            return;
        }
        let title = compose.title.text.trim().to_string();
        if title.is_empty() {
            compose.error = Some("Write a title before filing the issue.".to_string());
            return;
        }
        let pull_request = compose.pull_request.text.trim().to_string();
        if !pull_request.is_empty() && !valid_pull_url(&pull_request) {
            compose.error = Some(
                "Enter a pull request URL like https://github.com/owner/repo/pull/12.".to_string(),
            );
            return;
        }
        let project = compose.project.clone();
        let bot = compose.bot.clone();
        let fields = IssueCreate {
            title,
            description: compose.body.text.trim().to_string(),
            status: (compose.status != Status::Todo).then_some(compose.status),
            priority: compose.priority,
            labels: compose.labels.clone(),
            assignee: compose.assignee.clone().filter(|value| !value.trim().is_empty()),
            pull_request: (!pull_request.is_empty()).then_some(pull_request),
            dispatch: compose.dispatch.clone().filter(|value| !value.trim().is_empty()),
            thread: compose.thread.clone().filter(|value| !value.trim().is_empty()),
        };
        compose.busy = true;
        compose.error = None;
        self.link.file_issue(project, bot, fields, None);
    }

    /// Clears the modal's fields after a successful filing while "Create more" is on,
    /// keeping the modal open for the next issue.
    pub fn reset_issue_compose_after_create(&mut self) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.title = TextEdit::default();
            compose.body = TextEdit::default();
            compose.status = Status::Todo;
            compose.priority = None;
            compose.labels.clear();
            compose.label_input = TextEdit::default();
            compose.assignee = None;
            compose.pull_request = TextEdit::default();
            compose.dispatch = None;
            compose.thread = None;
            compose.picker = None;
            compose.escape_armed = false;
            compose.busy = false;
            compose.error = None;
        }
        self.close_issue_popover();
        self.issue_edit_error = None;
    }

    pub fn cancel_issue_compose(&mut self) {
        self.issue_compose = None;
        self.close_issue_popover();
        self.issue_edit_error = None;
    }

    /// Escape in the new-issue modal: closes at once when nothing would be lost; otherwise
    /// the first press only arms close and a second Escape closes. Cancel always closes.
    pub fn escape_issue_compose(&mut self) -> bool {
        let Some(compose) = self.issue_compose.as_mut() else {
            return false;
        };
        if !compose.has_content() || compose.escape_armed {
            self.cancel_issue_compose();
            return true;
        }
        compose.escape_armed = true;
        true
    }

    pub fn toggle_issue_compose_create_more(&mut self) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.create_more = !compose.create_more;
            compose.escape_armed = false;
        }
    }

    pub fn issue_compose_title_mut(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.issue_compose.as_mut()?.title)
    }

    pub fn issue_compose_body_mut(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.issue_compose.as_mut()?.body)
    }

    pub fn issue_compose_pull_request_mut(&mut self) -> Option<&mut TextEdit> {
        Some(&mut self.issue_compose.as_mut()?.pull_request)
    }

    /// Typing in any compose field disarms the modal's second-Escape-to-discard guard: the
    /// content changed, so a fresh close is asked for again.
    pub fn disarm_issue_compose_escape(&mut self) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.escape_armed = false;
        }
    }

    pub fn toggle_issue_compose_details(&mut self) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.details_open = !compose.details_open;
            compose.escape_armed = false;
            if !compose.details_open {
                compose.picker = None;
            }
        }
    }

    pub fn toggle_issue_compose_picker(&mut self, picker: ComposePicker) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.details_open = true;
            compose.escape_armed = false;
            compose.picker = if compose.picker == Some(picker) {
                None
            } else {
                Some(picker)
            };
        }
    }

    pub fn set_issue_compose_dispatch(&mut self, dispatch: Option<String>) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.dispatch = dispatch;
            compose.picker = None;
            compose.escape_armed = false;
        }
    }

    pub fn set_issue_compose_thread(&mut self, thread: Option<String>) {
        if let Some(compose) = self.issue_compose.as_mut() {
            compose.thread = thread;
            compose.picker = None;
            compose.escape_armed = false;
        }
    }

    /// Prefills the composer with `/dispatch ` for a project, opening that project's bot
    /// conversation when the composer is on another page or another project.
    pub fn prefill_dispatch(&mut self, project: &str) {
        let target = self.composer_target();
        if target
            .as_ref()
            .and_then(|target| target.project.as_deref())
            != Some(project)
        {
            let bot = self
                .snapshot
                .bots
                .iter()
                .find(|bot| {
                    bot.project.as_deref() == Some(project) && bot.thread.is_some()
                })
                .or_else(|| {
                    self.snapshot
                        .bots
                        .iter()
                        .find(|bot| bot.project.as_deref() == Some(project))
                })
                .map(|bot| bot.id.clone());
            if let Some(id) = bot {
                if self.bot(&id).is_some() {
                    self.open_bot(&id);
                } else {
                    self.open_captain(&id);
                }
            } else if !matches!(self.page, Page::Home | Page::Thread) {
                self.go_home();
            }
        }
        self.draft = TextEdit::new("/dispatch ");
        self.dismiss_error();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_label_formats_milliseconds_seconds_and_minutes_compactly() {
        assert_eq!(duration_label(0), "0s");
        assert_eq!(duration_label(700), "0.7s");
        assert_eq!(duration_label(999), "1.0s");
        assert_eq!(duration_label(1_000), "1s");
        assert_eq!(duration_label(1_200), "1.2s");
        assert_eq!(duration_label(19_000), "19s");
        assert_eq!(duration_label(59_900), "59.9s");
        assert_eq!(duration_label(60_000), "1m");
        assert_eq!(duration_label(63_000), "1m 3s");
        assert_eq!(duration_label(134_000), "2m 14s");
        assert_eq!(duration_label(3_600_000), "1h");
        assert_eq!(duration_label(4_260_000), "1h 11m");
    }

    #[test]
    fn the_palette_offers_the_navigation_and_the_two_prefilled_actions() {
        let captains = vec![
            CaptainView {
                id: "c1".to_string(),
                name: "monkey".to_string(),
                threads: Vec::new(),
                turn: TurnState::Idle,
            },
            CaptainView {
                id: "c2".to_string(),
                name: "reviewer".to_string(),
                threads: Vec::new(),
                turn: TurnState::Idle,
            },
        ];
        let projects = vec![("p1".to_string(), "demo".to_string())];
        let closed = Places { rail_open: false, plan_open: false };
        let labels: Vec<String> = matching("", &captains, &projects, closed)
            .into_iter()
            .map(|command| command.label)
            .collect();
        assert_eq!(
            labels,
            [
                "Settings",
                "Open bots sidebar",
                "Home",
                "Pull requests",
                "Talk to monkey",
                "Talk to reviewer",
                "Issues in demo",
                "File issue in demo",
                "Dispatch in demo",
            ]
        );
        assert_eq!(matching("review", &captains, &projects, closed).len(), 1);
        assert!(matching("nothing like this", &captains, &projects, closed).is_empty());
        assert_eq!(
            matching("set", &captains, &projects, closed)
                .iter()
                .map(|command| command.label.as_str())
                .collect::<Vec<_>>(),
            ["Settings"]
        );
        let demo_commands = matching("in demo", &captains, &projects, closed);
        let actions: Vec<&str> = demo_commands
            .iter()
            .filter(|command| command.is_action())
            .map(|command| command.label.as_str())
            .collect();
        assert_eq!(actions, ["File issue in demo", "Dispatch in demo"]);
    }

    #[test]
    fn slash_suggestions_are_only_the_two_verbs_while_the_word_is_typed() {
        assert_eq!(
            slash_suggestions("/"),
            SLASH_COMMANDS.to_vec()
        );
        assert_eq!(slash_suggestions("/d"), vec![("/dispatch", "send a dispatch to this bot")]);
        assert_eq!(slash_suggestions("/i"), vec![("/issue", "file an issue with this bot")]);
        assert!(slash_suggestions("/dispatch tighten the loop").is_empty());
        assert!(slash_suggestions("/unknown").is_empty());
        assert!(slash_suggestions("hello /d").is_empty());
    }

    #[test]
    fn a_mention_is_the_last_at_token_and_inserts_the_name() {
        assert_eq!(active_mention("please @rev"), Some("rev"));
        assert_eq!(active_mention("please @"), Some(""));
        assert_eq!(active_mention("mail me at a@b"), None);
        assert_eq!(active_mention("done @reviewer now"), None);
        assert_eq!(insert_mention("please @rev", "reviewer"), "please @reviewer ");
    }

    fn demo_state() -> State {
        let mut state =
            State::new(Link::new(std::sync::Arc::new(crate::demo::DemoBackend::new())));
        state.snapshot = crate::demo::snapshot();
        state.page = Page::Thread;
        state.thread = "worst-thread".to_string();
        state.rail_open = false;
        state.issues_open = false;
        state
    }

    #[test]
    fn a_keyboard_move_skips_headers_and_clamps_at_the_ends() {
        let selectable = |index: usize| matches!(index, 1 | 2 | 4);
        assert_eq!(step_selectable(1, 5, 1, selectable), 2);
        assert_eq!(step_selectable(2, 5, 1, selectable), 4, "the header between rows is skipped");
        assert_eq!(step_selectable(4, 5, 1, selectable), 4, "clamped at the last row");
        assert_eq!(step_selectable(4, 5, -1, selectable), 2);
        assert_eq!(step_selectable(2, 5, -1, selectable), 1, "up skips the header too");
        assert_eq!(step_selectable(1, 5, -1, selectable), 1, "clamped at the first row");
        assert_eq!(step_selectable(0, 5, 1, selectable), 1, "a header is never the highlight");
        assert_eq!(step_selectable(3, 5, -1, selectable), 2, "up from a header lands on a row");
        assert_eq!(step_selectable(0, 0, 1, selectable), 0, "an empty list has no highlight");
        assert_eq!(step_selectable(0, 3, 1, |_| false), 0, "no selectable lines leaves 0");
    }

    #[test]
    fn composer_suggestion_highlight_moves_accepts_resets_and_dismisses() {
        let mut state = demo_state();
        state.draft = TextEdit::new("/");
        assert_eq!(state.suggestion_rows().len(), 2);
        assert_eq!(state.highlighted_suggestion(), Some(0), "the first row leads by default");
        assert_eq!(
            state.highlighted_suggestion_key().as_deref(),
            Some("slash-suggestion-0")
        );
        assert_eq!(
            state.suggestion_rows()[0].label(),
            "/dispatch — send a dispatch to this bot"
        );

        state.move_suggestion(1);
        assert_eq!(
            state.highlighted_suggestion_key().as_deref(),
            Some("slash-suggestion-1")
        );
        state.move_suggestion(1);
        assert_eq!(state.highlighted_suggestion(), Some(1), "no wrap past the last row");
        state.move_suggestion(-5);
        assert_eq!(state.highlighted_suggestion(), Some(0), "no wrap before the first row");
        assert!(state.accept_suggestion());
        assert_eq!(state.draft.text, "/dispatch ", "the highlighted row is accepted");
        assert!(state.suggestion_rows().is_empty(), "the command waits for its argument");
        assert!(!state.accept_suggestion(), "nothing is left to accept");

        state.draft = TextEdit::new("@");
        state.suggestions_changed();
        assert_eq!(state.suggestion_rows().len(), 6);
        state.move_suggestion(4);
        assert_eq!(
            state.highlighted_suggestion_key().as_deref(),
            Some("mention-suggestion-4")
        );
        state.draft = TextEdit::new("@jo");
        state.suggestions_changed();
        assert_eq!(state.suggestion_rows().len(), 1);
        assert_eq!(state.highlighted_suggestion(), Some(0), "typing resets to the first match");
        assert_eq!(
            state.highlighted_suggestion_key().as_deref(),
            Some("mention-suggestion-0")
        );
        assert!(state.accept_suggestion());
        assert_eq!(state.draft.text, "@Jo ");
        assert_eq!(state.page, Page::Thread);
        assert_eq!(state.thread, "empty-thread", "the picked bot's conversation opens");
        assert!(state.suggestion_rows().is_empty());

        state.draft = TextEdit::new("@");
        state.suggestions_changed();
        state.move_suggestion(5);
        state.draft = TextEdit::new("@jo");
        assert_eq!(
            state.highlighted_suggestion(),
            Some(0),
            "a shrunk list clamps even when the edit hook did not run"
        );

        state.draft = TextEdit::new("/");
        state.suggestions_changed();
        state.move_suggestion(1);
        state.dismiss_suggestions();
        assert!(state.suggestion_rows().is_empty(), "Escape puts the list away");
        assert_eq!(state.draft.text, "/", "without touching the typed text");
        assert_eq!(state.highlighted_suggestion(), None);
        assert!(!state.accept_suggestion());
        state.suggestions_changed();
        assert_eq!(state.suggestion_rows().len(), 2, "typing opens the list again");
        assert_eq!(state.highlighted_suggestion(), Some(0));
    }

    #[test]
    fn suggestion_details_and_palette_descriptions_name_real_behavior() {
        let mut state = demo_state();
        state.draft = TextEdit::new("@");
        let suggestions = state.mention_suggestions();
        let root = suggestions.iter().find(|item| item.name == "Monkey").expect("root bot");
        assert_eq!(root.detail.as_deref(), Some("root bot"));
        let project = suggestions
            .iter()
            .find(|item| item.name == "Performance Reviews Quarterly Insights")
            .expect("project bot");
        assert_eq!(
            project.detail.as_deref(),
            Some("project bot · Aleksandra Wiśniewska-Kowalczyk")
        );
        let rows = state.suggestion_rows();
        assert!(rows.iter().any(|row| row.label().contains("root bot")));

        let projects = state.palette_projects();
        let commands = commands(&state.snapshot.captains, &projects, state.places());
        assert_eq!(
            commands
                .iter()
                .find(|command| command.label == "Settings")
                .expect("settings command")
                .description(),
            "Choose the engine and review setup"
        );
        assert!(
            commands
                .iter()
                .find(|command| command.label == "Dispatch in Aleksandra Wiśniewska-Kowalczyk")
                .expect("dispatch command")
                .description()
                .contains("dispatch")
        );
        assert!(commands.iter().all(|command| !command.description().is_empty()));
    }

    #[test]
    fn palette_selection_clamps_and_tracks_the_matching_rows() {
        let mut state = demo_state();
        state.open_palette();
        assert_eq!(state.palette_selected_index(), Some(0));
        assert_eq!(state.palette_selected_key().as_deref(), Some("palette-item-0"));
        state.move_palette(-1);
        assert_eq!(state.palette_selected_index(), Some(0), "clamped at the first row");
        state.move_palette(100);
        let projects = state.palette_projects();
        let count = state
            .palette
            .as_ref()
            .unwrap()
            .items(&state.snapshot.captains, &projects, state.places())
            .len();
        assert!(count > 2);
        assert_eq!(state.palette_selected_index(), Some(count - 1), "clamped at the last row");
        assert_eq!(
            state.palette_selected_key(),
            Some(format!("palette-item-{}", count - 1))
        );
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
    fn the_no_change_sentence_never_contradicts_the_rows_under_it() {
        let catch = BotCatchUp {
            bot: "monkey".into(),
            name: "Monkey".into(),
            kind: BotKind::Root,
            catch_up: "Nothing has changed since you were last here.".into(),
            updated_at: String::new(),
        };
        let mut state = State::new(Link::new(std::sync::Arc::new(crate::demo::DemoBackend::new())));
        state.snapshot.home.changed_bots = vec![catch.clone()];
        state.snapshot.home.changed_plans.clear();
        state.snapshot.home.changed_dispatches = vec![ConversationDispatch {
            id: "d1".into(),
            bot: "monkey".into(),
            assignment: "Summarize this project in one line.".into(),
            state: "failed".into(),
            at: "11:25".into(),
            cost: String::new(),
            ..ConversationDispatch::default()
        }];
        let rows = state.changed();
        assert!(
            rows.iter().all(|row| !matches!(row, ChangedRow::Bot(_))),
            "dispatch rows exist, so the verdict is dropped: {rows:?}"
        );
        state.snapshot.home.changed_dispatches.clear();
        assert_eq!(state.changed(), vec![ChangedRow::Bot(catch)]);
    }

    #[test]
    fn a_short_id_is_the_tail_of_the_id_in_capitals() {
        let issue = IssueView {
            id: "01m9gbfrtk000".to_string(),
            captain: "c1".to_string(),
            title: "Draw the parts".to_string(),
            status: Status::Todo,
            body: String::new(),
            pull_request: None,
            ..Default::default()
        };
        assert_eq!(issue.short_id(), "K000");
        assert_eq!(issue.body(), None);
    }

    #[test]
    fn pull_overview_reads_every_wire_field_and_names_its_state() {
        let value = serde_json::json!({
            "repo": "charliemartin0/monkey",
            "number": 84,
            "title": "Add the pull request pane",
            "state": "open",
            "draft": true,
            "url": "https://github.com/charliemartin0/monkey/pull/84",
            "base": "main",
            "head": "feat/pr-pane",
            "mergeable": "mergeable",
            "review_decision": null,
            "approvals": 2,
            "additions": 412,
            "deletions": 37,
            "body": "## Summary\n\nBody text."
        });
        let overview = parse_pull_overview(&value).expect("the overview parses");
        assert_eq!(overview.repo, "charliemartin0/monkey");
        assert_eq!(overview.number, 84);
        assert_eq!(overview.title, "Add the pull request pane");
        assert_eq!(overview.state, "open");
        assert!(overview.draft);
        assert_eq!(overview.url, "https://github.com/charliemartin0/monkey/pull/84");
        assert_eq!(overview.base, "main");
        assert_eq!(overview.head, "feat/pr-pane");
        assert_eq!(overview.mergeable.as_deref(), Some("mergeable"));
        assert!(overview.review_decision.is_none());
        assert_eq!(overview.approvals, 2);
        assert_eq!(overview.additions, 412);
        assert_eq!(overview.deletions, 37);
        assert_eq!(overview.body, "## Summary\n\nBody text.");
        assert_eq!(overview.state_label(), "Draft", "a draft open pull request is Draft");

        let mut open = overview.clone();
        open.draft = false;
        assert_eq!(open.state_label(), "Open");
        open.state = "merged".into();
        assert_eq!(open.state_label(), "Merged");
        open.draft = true;
        assert_eq!(open.state_label(), "Merged", "draft never hides a merged state");
        open.state = "closed".into();
        assert_eq!(open.state_label(), "Closed");
        open.state = "queued".into();
        assert_eq!(open.state_label(), "Queued", "an unknown word is only capitalised");
        assert!(overview.issues.is_empty(), "an old payload without issues[] reads as none");
    }

    #[test]
    fn pull_overview_reads_issue_links_both_ways() {
        let value = serde_json::json!({
            "repo": "charliemartin0/monkey",
            "number": 84,
            "title": "Add the pull request pane",
            "state": "open",
            "draft": true,
            "url": "https://github.com/charliemartin0/monkey/pull/84",
            "base": "main",
            "head": "feat/issues-window",
            "mergeable": "mergeable",
            "review_decision": null,
            "approvals": 0,
            "additions": 1,
            "deletions": 0,
            "body": "",
            "issues": [
                {
                    "id": "01m9brk0001",
                    "project": "brk1",
                    "qualified_id": "brk1/01m9brk0001",
                    "title": "Incorrect handling in the nightly sweep",
                    "status": "in_progress"
                },
                {
                    "id": "01m9other001",
                    "project": "billing",
                    "title": "Send the receipt after the retry settles",
                    "status": "todo"
                }
            ]
        });
        let overview = parse_pull_overview(&value).expect("the overview parses");
        assert_eq!(overview.issues.len(), 2);
        assert_eq!(overview.issues[0].qualified(), "brk1/01m9brk0001");
        assert_eq!(overview.issues[0].status, Status::InProgress);
        assert_eq!(overview.issues[1].qualified(), "billing/01m9other001");
        assert_eq!(overview.issues[1].status, Status::Todo);
        let refs = parse_pr_issue_refs(&value);
        assert_eq!(refs.len(), 2);
        assert!(parse_pr_issue_refs(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn pull_checks_parse_and_every_verdict_derives_its_line() {
        let value = serde_json::json!({
            "repo": "charliemartin0/monkey",
            "number": 84,
            "verdict": "failing",
            "total": 4,
            "failing": [
                {"name": "test", "status": "completed", "conclusion": "failure", "url": "https://github.com/charliemartin0/monkey/runs/9"}
            ],
            "pending": [
                {"name": "lint", "status": "in_progress", "conclusion": null, "url": null},
                {"name": "ci/legacy", "status": "pending", "conclusion": null, "url": "https://ci.example/1"}
            ]
        });
        let checks = parse_pull_checks(&value).expect("checks parse");
        assert_eq!(checks.repo, "charliemartin0/monkey");
        assert_eq!(checks.number, 84);
        assert_eq!(checks.verdict, PullVerdict::Failing);
        assert_eq!(checks.total, 4);
        assert_eq!(checks.failing.len(), 1);
        assert_eq!(checks.failing[0].name, "test");
        assert_eq!(checks.failing[0].detail(), "failure");
        assert_eq!(checks.failing[0].url.as_deref(), Some("https://github.com/charliemartin0/monkey/runs/9"));
        assert_eq!(checks.pending.len(), 2);
        assert_eq!(checks.pending[0].name, "lint");
        assert_eq!(checks.pending[0].detail(), "in_progress");
        assert!(checks.pending[0].conclusion.is_none());
        assert_eq!(checks.pending[1].detail(), "pending");
        assert_eq!(checks.verdict_line(), "Failing · 1 of 4 checks");

        let mut other = checks.clone();
        other.verdict = PullVerdict::Pending;
        assert_eq!(other.verdict_line(), "Pending · 2 of 4 checks");
        other.verdict = PullVerdict::Passing;
        other.failing.clear();
        other.pending.clear();
        assert_eq!(other.verdict_line(), "Passing · 4 checks");
        other.verdict = PullVerdict::None;
        other.total = 0;
        assert_eq!(other.verdict_line(), "No checks");
        other.verdict = PullVerdict::Passing;
        other.total = 1;
        assert_eq!(other.verdict_line(), "Passing · 1 check");

        for verdict in ["passing", "failing", "pending", "none"] {
            assert!(PullVerdict::parse(verdict).is_some(), "{verdict} is a wire verdict");
        }
        assert!(PullVerdict::parse("green").is_none());
    }

    #[test]
    fn pull_comments_keep_wire_order_and_optional_fields() {
        let value = serde_json::json!({
            "repo": "charliemartin0/monkey",
            "number": 84,
            "comments": [
                {"id": "IC_2", "kind": "issue", "author": "grace", "body": "newest note", "created_at": "2026-12-17T12:00:00Z", "path": null, "line": null, "resolved": null},
                {"id": "PRRC_1", "kind": "review", "author": "linus", "body": "inline note", "created_at": "2026-12-17T11:00:00Z", "path": "src/lib.rs", "line": 42, "resolved": false},
                {"id": "PRRC_2", "kind": "review", "author": "ada", "body": "old note", "created_at": null, "path": "src/lib.rs", "line": 7, "resolved": true}
            ]
        });
        let comments = parse_pull_comments(&value).expect("comments parse");
        assert_eq!(comments.repo, "charliemartin0/monkey");
        assert_eq!(comments.number, 84);
        let bodies: Vec<&str> = comments.comments.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, ["newest note", "inline note", "old note"], "the daemon's order is kept");
        assert_eq!(comments.comments[0].kind, PullCommentKind::Issue);
        assert!(comments.comments[0].path.is_none());
        assert!(comments.comments[0].line.is_none());
        assert!(comments.comments[0].resolved.is_none());
        assert_eq!(comments.comments[1].kind, PullCommentKind::Review);
        assert_eq!(comments.comments[1].path.as_deref(), Some("src/lib.rs"));
        assert_eq!(comments.comments[1].line, Some(42));
        assert_eq!(comments.comments[1].resolved, Some(false));
        assert!(comments.comments[2].created_at.is_none());
        assert_eq!(comments.comments[2].resolved, Some(true));
    }

    #[test]
    fn pull_wire_parsing_refuses_missing_or_unknown_fields() {
        let overview = serde_json::json!({"repo":"a/b","number":1,"title":"T","state":"open","draft":false,"url":"https://github.com/a/b/pull/1","base":"main","head":"feat","mergeable":null,"review_decision":null,"approvals":0,"additions":0,"deletions":0,"body":""});
        assert!(parse_pull_overview(&overview).is_ok());
        let missing = serde_json::json!({"repo":"a/b","number":1,"state":"open","draft":false,"url":"https://github.com/a/b/pull/1","base":"main","head":"feat","mergeable":null,"review_decision":null,"approvals":0,"additions":0,"deletions":0,"body":""});
        let error = parse_pull_overview(&missing).unwrap_err();
        assert!(error.contains("title"), "{error}");
        let mut wrong = overview.clone();
        wrong["mergeable"] = serde_json::json!(7);
        assert!(parse_pull_overview(&wrong).is_err());

        let checks = serde_json::json!({"repo":"a/b","number":1,"verdict":"green","total":1,"failing":[],"pending":[]});
        let error = parse_pull_checks(&checks).unwrap_err();
        assert!(error.contains("verdict"), "{error}");
        let bad_check = serde_json::json!({"repo":"a/b","number":1,"verdict":"failing","total":1,"failing":[{"name":"test"}],"pending":[]});
        assert!(parse_pull_checks(&bad_check).is_err());

        let comments = serde_json::json!({"repo":"a/b","number":1,"comments":[{"id":"1","kind":"thread","author":"a","body":"b","created_at":null,"path":null,"line":null,"resolved":null}]});
        let error = parse_pull_comments(&comments).unwrap_err();
        assert!(error.contains("kind"), "{error}");
    }

    #[test]
    fn a_pull_tab_names_its_number_and_stays_within_the_url_it_was_opened_from() {
        assert_eq!(pull_number_of_url("https://github.com/acme/demo/pull/12"), Some(12));
        assert_eq!(pull_number_of_url("https://github.com/acme/demo/pull/12/files"), Some(12));
        assert_eq!(pull_number_of_url("https://example.com/acme/demo/issues/12"), None);
        let pane = PullPane::new("https://github.com/acme/demo/pull/12");
        assert_eq!(pane.tab_title(), "#12");
        assert_eq!(pane.tab_name(), "Pull request #12");
        let mut loaded = pane.clone();
        loaded.overview = Some(PullOverviewView {
            repo: "acme/demo".into(),
            number: 12,
            ..PullOverviewView::default()
        });
        assert_eq!(loaded.tab_title(), "#12");
        assert_eq!(loaded.tab_name(), "Pull request #12 in acme/demo");
        assert_eq!(PullPane::new("https://example.com/x").tab_title(), "Pull request");
    }
}
