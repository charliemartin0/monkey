//! Bounded, loss-tolerant change hints for persisted per-bot inboxes.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

pub const INBOX_WAIT_DEFAULT_TIMEOUT_MS: u64 = 8_000;
pub const INBOX_WAIT_MAX_TIMEOUT_MS: u64 = 30_000;
pub const INBOX_WAIT_MAX_WAITERS: usize = 128;

const DISCONNECT_CHECK_INTERVAL: Duration = Duration::from_millis(100);
const CURSOR_PREFIX: &str = "i1:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxWaitReason {
    Handshake,
    Changed,
    Timeout,
    Reset,
}

impl InboxWaitReason {
    pub fn as_str(self) -> &'static str {
        match self {
            InboxWaitReason::Handshake => "handshake",
            InboxWaitReason::Changed => "changed",
            InboxWaitReason::Timeout => "timeout",
            InboxWaitReason::Reset => "reset",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxWait {
    pub cursor: String,
    pub reason: InboxWaitReason,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InboxWaitError {
    #[error("since is not a valid inbox cursor")]
    MalformedCursor,
    #[error("inbox wait capacity reached; retry shortly")]
    Capacity,
}

#[derive(Default)]
struct State {
    generations: HashMap<String, u64>,
    waiters: usize,
}

pub struct StoreChanges {
    epoch: String,
    state: Mutex<State>,
    changed: Condvar,
    max_waiters: usize,
}

impl Default for StoreChanges {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreChanges {
    pub fn new() -> Self {
        Self::with_max_waiters(INBOX_WAIT_MAX_WAITERS)
    }

    fn with_max_waiters(max_waiters: usize) -> Self {
        Self {
            epoch: uuid::Uuid::new_v4().to_string(),
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            max_waiters,
        }
    }

    pub fn mark(&self, bot: &str) {
        let mut state = self.state.lock().expect("store changes lock poisoned");
        let generation = state.generations.entry(bot.to_string()).or_insert(0);
        *generation = generation.saturating_add(1);
        drop(state);
        self.changed.notify_all();
    }

    pub fn waiters(&self) -> usize {
        self.state
            .lock()
            .expect("store changes lock poisoned")
            .waiters
    }

    pub fn wait(
        &self,
        bot: &str,
        since: Option<&str>,
        timeout_ms: u64,
        disconnected: &dyn Fn() -> bool,
    ) -> Result<InboxWait, InboxWaitError> {
        let timeout_ms = timeout_ms.min(INBOX_WAIT_MAX_TIMEOUT_MS);
        let parsed = since
            .map(|text| parse_cursor(text).ok_or(InboxWaitError::MalformedCursor))
            .transpose()?;
        let mut state = self.state.lock().expect("store changes lock poisoned");
        let current = *state.generations.get(bot).unwrap_or(&0);
        let Some((epoch, cursor_bot, generation)) = parsed else {
            return Ok(InboxWait {
                cursor: self.cursor(bot, current),
                reason: InboxWaitReason::Handshake,
                timeout_ms,
            });
        };
        if epoch != self.epoch || cursor_bot != bot || generation > current {
            return Ok(InboxWait {
                cursor: self.cursor(bot, current),
                reason: InboxWaitReason::Reset,
                timeout_ms,
            });
        }
        if generation < current {
            return Ok(InboxWait {
                cursor: self.cursor(bot, current),
                reason: InboxWaitReason::Changed,
                timeout_ms,
            });
        }
        if state.waiters >= self.max_waiters {
            return Err(InboxWaitError::Capacity);
        }
        state.waiters += 1;
        let _slot = WaiterSlot { changes: self };
        drop(state);

        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let (reason, generation) = loop {
            if disconnected() {
                let state = self.state.lock().expect("store changes lock poisoned");
                break (
                    InboxWaitReason::Timeout,
                    *state.generations.get(bot).unwrap_or(&0),
                );
            }
            let state = self.state.lock().expect("store changes lock poisoned");
            let generation = *state.generations.get(bot).unwrap_or(&0);
            if generation != current {
                break (InboxWaitReason::Changed, generation);
            }
            let now = Instant::now();
            if now >= deadline {
                break (InboxWaitReason::Timeout, generation);
            }
            let patience = deadline
                .saturating_duration_since(now)
                .min(DISCONNECT_CHECK_INTERVAL);
            let _ = self
                .changed
                .wait_timeout(state, patience)
                .expect("store changes lock poisoned");
        };
        Ok(InboxWait {
            cursor: self.cursor(bot, generation),
            reason,
            timeout_ms,
        })
    }

    fn cursor(&self, bot: &str, generation: u64) -> String {
        format!("{CURSOR_PREFIX}{}:{bot}:{generation}", self.epoch)
    }
}

struct WaiterSlot<'a> {
    changes: &'a StoreChanges,
}

impl Drop for WaiterSlot<'_> {
    fn drop(&mut self) {
        let mut state = self
            .changes
            .state
            .lock()
            .expect("store changes lock poisoned");
        state.waiters = state.waiters.saturating_sub(1);
    }
}

fn parse_cursor(text: &str) -> Option<(&str, &str, u64)> {
    let rest = text.strip_prefix(CURSOR_PREFIX)?;
    let (epoch, rest) = rest.split_once(':')?;
    let (bot, generation) = rest.rsplit_once(':')?;
    if epoch.is_empty() || bot.is_empty() {
        return None;
    }
    let generation = generation.parse::<u64>().ok()?;
    Some((epoch, bot, generation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    #[test]
    fn handshake_establishes_a_cursor_before_any_wait() {
        let changes = StoreChanges::new();
        let first = changes.wait("root", None, 100, &|| false).unwrap();
        assert_eq!(first.reason, InboxWaitReason::Handshake);
        assert_eq!(first.timeout_ms, 100);
        assert!(first.cursor.starts_with("i1:"));
        assert_eq!(changes.waiters(), 0);
        let again = changes.wait("root", None, 100, &|| false).unwrap();
        assert_eq!(
            again.cursor, first.cursor,
            "handshake only reads the current generation"
        );
    }

    #[test]
    fn relevant_marks_wake_only_the_marked_bot_and_coalesce() {
        let changes = Arc::new(StoreChanges::new());
        let cursor = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        changes.mark("root");
        changes.mark("root");
        let started = Instant::now();
        let changed = changes
            .wait("root", Some(&cursor), 5_000, &|| false)
            .unwrap();
        assert_eq!(changed.reason, InboxWaitReason::Changed);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_ne!(changed.cursor, cursor);

        let worker = changes.wait("worker", None, 0, &|| false).unwrap().cursor;
        let unrelated = changes
            .wait("worker", Some(&worker), 50, &|| false)
            .unwrap();
        assert_eq!(unrelated.reason, InboxWaitReason::Timeout);
        assert_eq!(unrelated.cursor, worker);
    }

    #[test]
    fn mark_wakes_a_blocked_waiter_immediately() {
        let changes = Arc::new(StoreChanges::new());
        let cursor = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        let waiting = Arc::clone(&changes);
        let since = cursor.clone();
        let waiter = thread::spawn(move || {
            let started = Instant::now();
            let outcome = waiting
                .wait("root", Some(&since), 8_000, &|| false)
                .unwrap();
            (outcome, started.elapsed())
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while changes.waiters() == 0 {
            assert!(Instant::now() < deadline, "waiter never registered");
            thread::sleep(Duration::from_millis(5));
        }
        changes.mark("root");
        let (outcome, elapsed) = waiter.join().unwrap();
        assert_eq!(outcome.reason, InboxWaitReason::Changed);
        assert!(elapsed < Duration::from_secs(1));
    }

    #[test]
    fn malformed_cursors_are_rejected_and_foreign_epochs_reset() {
        let changes = StoreChanges::new();
        let cursor = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        for malformed in [
            "",
            "i1:",
            "i1::root:0",
            "i1:epoch::0",
            "i1:epoch:root:x",
            "other",
        ] {
            assert_eq!(
                changes.wait("root", Some(malformed), 0, &|| false),
                Err(InboxWaitError::MalformedCursor),
                "{malformed:?}"
            );
        }
        let other_epoch = changes
            .wait("root", Some("i1:old-epoch:root:0"), 0, &|| false)
            .unwrap();
        assert_eq!(other_epoch.reason, InboxWaitReason::Reset);
        let other_bot = changes.wait("worker", Some(&cursor), 0, &|| false).unwrap();
        assert_eq!(other_bot.reason, InboxWaitReason::Reset);
        let epoch = cursor
            .strip_prefix("i1:")
            .unwrap()
            .split_once(':')
            .unwrap()
            .0;
        let future = changes
            .wait("root", Some(&format!("i1:{epoch}:root:9")), 0, &|| false)
            .unwrap();
        assert_eq!(future.reason, InboxWaitReason::Reset);
    }

    #[test]
    fn capacity_fails_fast_and_disconnect_releases_the_slot() {
        let changes = Arc::new(StoreChanges::with_max_waiters(1));
        let cursor = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        let waiting = Arc::clone(&changes);
        let since = cursor.clone();
        let waiter = thread::spawn(move || {
            waiting
                .wait("root", Some(&since), 8_000, &|| false)
                .unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while changes.waiters() == 0 {
            assert!(Instant::now() < deadline, "waiter never registered");
            thread::sleep(Duration::from_millis(5));
        }
        let second = changes.wait("root", Some(&cursor), 50, &|| false);
        assert_eq!(second, Err(InboxWaitError::Capacity));
        changes.mark("root");
        let outcome = waiter.join().unwrap();
        assert_eq!(outcome.reason, InboxWaitReason::Changed);
        assert_eq!(changes.waiters(), 0);

        let disconnected = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&disconnected);
        let started = Instant::now();
        let close = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            flag.store(true, Ordering::SeqCst);
        });
        let fresh = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        let outcome = changes
            .wait("root", Some(&fresh), 30_000, &|| {
                disconnected.load(Ordering::SeqCst)
            })
            .unwrap();
        close.join().unwrap();
        assert_eq!(outcome.reason, InboxWaitReason::Timeout);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(changes.waiters(), 0);
    }

    #[test]
    fn timeout_zero_returns_immediately_without_a_waiter() {
        let changes = StoreChanges::new();
        let cursor = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        let started = Instant::now();
        let outcome = changes.wait("root", Some(&cursor), 0, &|| false).unwrap();
        assert_eq!(outcome.reason, InboxWaitReason::Timeout);
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(changes.waiters(), 0);
    }

    #[test]
    fn handshake_cursor_never_returns_waiters_and_marks_are_isolated() {
        let changes = StoreChanges::new();
        let root = changes.wait("root", None, 0, &|| false).unwrap().cursor;
        let child = changes.wait("child", None, 0, &|| false).unwrap().cursor;
        changes.mark("root");
        assert_eq!(changes.waiters(), 0);
        assert_eq!(
            changes
                .wait("child", Some(&child), 0, &|| false)
                .unwrap()
                .reason,
            InboxWaitReason::Timeout
        );
        assert_eq!(
            changes
                .wait("root", Some(&root), 0, &|| false)
                .unwrap()
                .reason,
            InboxWaitReason::Changed
        );
    }
}
