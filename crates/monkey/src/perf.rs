//! Env-gated launch and frame trace for measuring the real window.
//!
//! Set `MONKEY_TRACE=<path>` and the window writes one JSON object per line: a `start`
//! record, a `marks` record whenever Rune records a new launch mark (its own first-frame
//! marks, text totals, renderer notes, and the window's first real state, Home and thread
//! frames), and a `frame` record for every frame Rune reports through `on_frame_encoded`.
//! Unset, nothing is opened, no frame hook is registered, and the only cost is one
//! `OnceLock` check per poll.

use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Map, json};

/// One trace file open for the process lifetime.
pub struct Trace {
    start: Instant,
    age_at_start: Duration,
    file: std::fs::File,
    marks: usize,
    page: &'static str,
    thread: String,
    entries: usize,
    snapshot: bool,
    home_threads: usize,
    home_projects: usize,
    offline: bool,
    marked_state: bool,
    marked_home: bool,
    marked_thread: bool,
}

static TRACE: OnceLock<Mutex<Trace>> = OnceLock::new();

/// Opens `MONKEY_TRACE` when set. Called first in `main`, so offsets count from the
/// process image's start through `rune::process_age` and this instant.
pub fn init() {
    let Some(path) = std::env::var_os("MONKEY_TRACE") else { return };
    if TRACE.get().is_some() {
        return;
    }
    let start = Instant::now();
    let age_at_start = rune::process_age().unwrap_or_default();
    let Ok(mut file) = std::fs::File::create(&path) else {
        eprintln!(
            "monkey: MONKEY_TRACE {}: cannot create file",
            path.to_string_lossy()
        );
        return;
    };
    let start_line = json!({
        "k": "start",
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "process_age_ms": age_at_start.as_secs_f64() * 1000.0,
    });
    if writeln!(file, "{start_line}").is_err() {
        return;
    }
    let trace = Trace {
        start,
        age_at_start,
        file,
        marks: rune::marks::marks().len(),
        page: "Unknown",
        thread: String::new(),
        entries: 0,
        snapshot: false,
        home_threads: 0,
        home_projects: 0,
        offline: false,
        marked_state: false,
        marked_home: false,
        marked_thread: false,
    };
    let _ = TRACE.set(Mutex::new(trace));
}

/// Whether the trace is on.
pub fn on() -> bool {
    TRACE.get().is_some()
}

/// Registers the frame hook only when tracing is on; otherwise returns the app untouched.
pub fn attach<S: 'static>(app: rune::App<S>) -> rune::App<S> {
    if !on() {
        return app;
    }
    app.on_frame_encoded(|frame| {
        if let Some(lock) = TRACE.get()
            && let Ok(mut trace) = lock.lock()
        {
            trace.on_frame(frame);
        }
    })
}

/// Updates the state fields the next frame record carries. A single `OnceLock` check when
/// tracing is off.
pub fn observe(state: &crate::state::State) {
    let Some(lock) = TRACE.get() else { return };
    let Ok(mut trace) = lock.lock() else { return };
    trace.page = match &state.page {
        crate::state::Page::Home => "Home",
        crate::state::Page::Thread => "Thread",
        crate::state::Page::Work => "Work",
        crate::state::Page::Triage => "Triage",
        crate::state::Page::Settings => "Settings",
        crate::state::Page::Pulls => "Pulls",
        crate::state::Page::Mark => "Mark",
        crate::state::Page::Issue(_) => "Issue",
        crate::state::Page::Bot(_) => "Bot",
        crate::state::Page::BotInbox(_) => "BotInbox",
    };
    trace.thread = state.thread.clone();
    trace.entries = state.shown_thread().map_or(0, |thread| thread.entries.len());
    trace.snapshot = !state.snapshot.bots.is_empty()
        || !state.snapshot.captains.is_empty()
        || !state.snapshot.home.threads.is_empty()
        || state.snapshot.project.is_some();
    trace.home_threads = state.snapshot.home.threads.len();
    trace.home_projects = state.snapshot.home.projects.len();
    trace.offline = state.daemon_offline;
}

/// Milliseconds from the process image's start to `at`.
fn offset_ms(origin: Instant, base_ms: f64, at: Instant) -> f64 {
    base_ms + at.saturating_duration_since(origin).as_secs_f64() * 1000.0
}

impl Trace {
    pub(crate) fn on_frame(&mut self, frame: &rune::FrameEncoded) {
        let at = frame.at();
        let outcome = match frame.outcome() {
            rune::FrameOutcome::Drawn => "drawn",
            rune::FrameOutcome::Unchanged => "unchanged",
            rune::FrameOutcome::Skipped => "skipped",
            _ => "other",
        };
        if outcome == "drawn" {
            if self.snapshot && !self.marked_state {
                self.marked_state = true;
                rune::marks::mark_at("monkey.state.first", at);
            }
            if self.snapshot && self.page == "Home" && !self.marked_home {
                self.marked_home = true;
                rune::marks::mark_at("monkey.home.ready", at);
            }
            if self.page == "Thread" && self.entries > 0 && !self.marked_thread {
                self.marked_thread = true;
                rune::marks::mark_at("monkey.thread.ready", at);
            }
        }
        let base = self.age_at_start.as_secs_f64() * 1000.0;
        let origin = self.start;
        let offset = move |instant: Instant| offset_ms(origin, base, instant);
        let wall_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let line = json!({
            "k": "frame",
            "seq": frame.seq(),
            "outcome": outcome,
            "wall_ms": wall_ms,
            "at_ms": offset(at),
            "started_ms": frame.started().map(offset),
            "present_returned_ms": frame.present_returned().map(offset),
            "update_ms": frame.update_ms(),
            "encode_ms": frame.encode_ms(),
            "input_to_frame_ms": frame.input_to_frame().map(|d| d.as_secs_f64() * 1000.0),
            "refresh_hz": frame.refresh_hz(),
            "page": self.page,
            "thread": self.thread,
            "entries": self.entries,
            "snapshot": self.snapshot,
            "home_threads": self.home_threads,
            "home_projects": self.home_projects,
            "offline": self.offline,
        });
        let _ = writeln!(self.file, "{line}");
        let marks = rune::marks::marks();
        if marks.len() != self.marks {
            self.marks = marks.len();
            let mut mark_map = Map::new();
            for (name, instant) in marks {
                mark_map.insert(name.to_string(), json!(offset(instant)));
            }
            let mut metric_map = Map::new();
            for (name, total) in rune::marks::metrics() {
                metric_map.insert(name.to_string(), json!(total));
            }
            let mut note_map = Map::new();
            for (name, value) in rune::marks::notes() {
                note_map.insert(name.to_string(), json!(value));
            }
            let line = json!({
                "k": "marks",
                "marks": mark_map,
                "metrics": metric_map,
                "notes": note_map,
            });
            let _ = writeln!(self.file, "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_offsets_count_from_main_start_and_process_age() {
        let start = Instant::now();
        let later = start + Duration::from_millis(3);
        assert!((offset_ms(start, 2.0, later) - 5.0).abs() < 0.01);
        assert!((offset_ms(start, 2.0, start) - 2.0).abs() < 0.01);
    }

    #[test]
    fn env_gated_trace_is_off_without_the_variable() {
        assert!(!on());
    }
}
