//! The attention wire's one adapter: per-thread unread state, the seen cursor's reply,
//! decision timestamps on asks and the proposing bot and creation time on Home proposals.
//!
//! The daemon's field names stay in this module; the state and the view speak [`Unread`],
//! plain clock strings and the proposal fields. Everything here is additive over the wire
//! contract in `handoffs/MONK-88/wire-contract.md`.

use std::collections::BTreeMap;

use serde_json::Value;

/// One thread's unread reading: the daemon's `unread` boolean and `unread_count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unread {
    pub unread: bool,
    pub count: usize,
}

impl Unread {
    /// The daemon's reading with `unread` true whenever a count is positive, so an older
    /// payload that drops the boolean still marks the thread.
    pub fn new(unread: bool, count: usize) -> Unread {
        Unread {
            unread: unread || count > 0,
            count,
        }
    }

    pub fn is_unread(self) -> bool {
        self.unread || self.count > 0
    }

    pub fn normalized(self) -> Unread {
        Unread::new(self.unread, self.count)
    }

    /// Two readings of the same thread: unread if either says so, the larger count.
    pub fn merge(self, other: Unread) -> Unread {
        Unread {
            unread: self.unread || other.unread || self.count > 0 || other.count > 0,
            count: self.count.max(other.count),
        }
    }

    /// The badge's visible count. A bare unread flag with no count draws as a dot; counts
    /// above 99 read `99+` so the badge keeps its fixed slot.
    pub fn badge_text(self) -> Option<String> {
        if !self.is_unread() {
            return None;
        }
        if self.count == 0 {
            return Some(String::new());
        }
        if self.count > 99 {
            return Some("99+".to_string());
        }
        Some(self.count.to_string())
    }

    /// The short accessible word: "Read", "Unread", "1 unread" or "3 unread".
    pub fn label(self) -> String {
        if !self.is_unread() {
            return "Read".to_string();
        }
        if self.count == 0 {
            return "Unread".to_string();
        }
        format!("{} unread", self.count)
    }

    /// The longer accessible sentence for a row.
    pub fn accessible(self) -> String {
        if !self.is_unread() {
            return String::new();
        }
        if self.count == 0 {
            return "Unread".to_string();
        }
        if self.count == 1 {
            return "1 unread message".to_string();
        }
        format!("{} unread messages", self.count)
    }
}

/// Appends an unread reading to a label without inventing one when the thread is read.
pub fn with_unread(base: &str, unread: Unread) -> String {
    if unread.is_unread() {
        format!("{base}, {}", unread.label())
    } else {
        base.to_string()
    }
}

/// The reply from `POST /bots/{bot}/threads/{thread}/seen`: the persisted cursor and the
/// authoritative unread state after the mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeenReply {
    pub seen: usize,
    pub unread: bool,
    pub unread_count: usize,
}

impl SeenReply {
    pub fn unread(self) -> Unread {
        Unread::new(self.unread, self.unread_count)
    }
}

/// The per-thread unread reading on any thread row the daemon serves: `unread` and
/// `unread_count`, on thread lists, thread reads, live rows and Home's thread rows.
pub fn parse_unread(value: &Value) -> Unread {
    let unread = value
        .get("unread")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let count = value
        .get("unread_count")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    Unread::new(unread, count)
}

/// The unread rows of a `{"threads": [...]}` object, or of a full thread read that carries
/// its own `id` beside `unread`/`unread_count`.
pub fn parse_unread_rows(value: &Value) -> Vec<(String, Unread)> {
    if let Some(rows) = value.get("threads").and_then(Value::as_array) {
        return rows
            .iter()
            .filter_map(|row| {
                let id = row.get("id").and_then(Value::as_str)?.trim();
                if id.is_empty() {
                    return None;
                }
                Some((id.to_string(), parse_unread(row)))
            })
            .collect();
    }
    let Some(id) = value.get("id").and_then(Value::as_str).map(str::trim) else {
        return Vec::new();
    };
    if id.is_empty() {
        return Vec::new();
    }
    vec![(id.to_string(), parse_unread(value))]
}

/// The unread rows on `GET /projects/{id}`'s `captains[].threads[]` (and the compatibility
/// project lists that carry the same shape).
pub fn parse_captain_unread_rows(value: &Value) -> Vec<(String, Unread)> {
    let mut rows = Vec::new();
    if let Some(captains) = value.get("captains").and_then(Value::as_array) {
        for captain in captains {
            if let Some(threads) = captain.get("threads").and_then(Value::as_array) {
                for thread in threads {
                    let Some(id) = thread.get("id").and_then(Value::as_str).map(str::trim) else {
                        continue;
                    };
                    if id.is_empty() {
                        continue;
                    }
                    rows.push((id.to_string(), parse_unread(thread)));
                }
            }
        }
        return rows;
    }
    parse_unread_rows(value)
}

/// Merges one read's unread rows into the snapshot's map. A reading that says unread wins
/// over a bare read when the two routes disagree for a moment; the larger count wins.
pub fn merge_unread_rows(
    into: &mut BTreeMap<String, Unread>,
    rows: impl IntoIterator<Item = (String, Unread)>,
) {
    for (id, reading) in rows {
        if id.trim().is_empty() {
            continue;
        }
        match into.get_mut(&id) {
            Some(known) => *known = known.merge(reading),
            None => {
                into.insert(id, reading);
            }
        }
    }
}

/// The seen reply's own numbers: `seen`, `unread`, `unread_count`.
pub fn parse_seen_reply(value: &Value) -> SeenReply {
    SeenReply {
        seen: value.get("seen").and_then(Value::as_u64).unwrap_or(0) as usize,
        unread: value
            .get("unread")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        unread_count: value
            .get("unread_count")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
    }
}

/// The revision a seen mark was sent for: the unread reading plus the last displayed entry
/// and the thread's last activity clock. New activity changes one of them, so the thread goes
/// unread again and a later open marks the new revision rather than re-posting the old one.
pub fn unread_signature(unread: Unread, last_entry: &str, last_at: &str) -> String {
    format!(
        "{}:{}:{}:{}",
        if unread.unread { 1 } else { 0 },
        unread.count,
        last_entry,
        last_at
    )
}

/// The clock a person reads: the first five characters of an RFC3339 time, "14:41".
pub fn short_time(stamp: &str) -> String {
    let stamp = stamp.trim();
    if let Some((_, rest)) = stamp.split_once('T')
        && rest.len() >= 5
        && rest.as_bytes()[2] == b':'
    {
        return rest.chars().take(5).collect();
    }
    if let Some((_, time)) = stamp.split_once(' ')
        && time.len() >= 5
        && time.as_bytes()[2] == b':'
    {
        return time.chars().take(5).collect();
    }
    stamp.to_string()
}

/// The full readable stamp behind the short clock: "18 Dec 2026, 14:41 UTC". `None` when the
/// wire gave no RFC3339 moment (a fixture's bare clock, or no time at all), so the view never
/// manufactures a date.
pub fn full_time(stamp: &str) -> Option<String> {
    let stamp = stamp.trim();
    let (date, rest) = stamp.split_once('T')?;
    let mut parts = date.split('-');
    let year = parts.next()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if year.len() != 4 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if rest.len() < 5 || rest.as_bytes()[2] != b':' {
        return None;
    }
    let clock: String = rest.chars().take(5).collect();
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = months[(month - 1) as usize];
    Some(format!("{day} {name} {year}, {clock} UTC"))
}

/// The decision stamp on an ask: `answered_at` for an answered ask, `declined_at` for a
/// declined one. Both are null until decided in the contract; a payload from an older daemon
/// with neither field falls back to its opening clock, as before.
pub fn parse_ask_decision(ask: &Value, declined: bool) -> String {
    let field = if declined { "declined_at" } else { "answered_at" };
    if let Some(value) = ask.get(field) {
        return value
            .as_str()
            .filter(|stamp| !stamp.trim().is_empty())
            .unwrap_or_default()
            .to_string();
    }
    ask.get("at")
        .or_else(|| ask.get("opened_at"))
        .and_then(Value::as_str)
        .map(crate::state::hhmm)
        .unwrap_or_default()
}

/// The bot that raised a proposal, from its row's `bot` (null on an old row reads as none).
pub fn parse_proposal_bot(value: &Value) -> Option<String> {
    value
        .get("bot")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|bot| !bot.is_empty())
        .map(str::to_string)
}

/// The RFC3339 moment a proposal was raised, or empty when the row carries none.
pub fn parse_proposal_created_at(value: &Value) -> String {
    value
        .get("created_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|stamp| !stamp.is_empty())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unread_reads_the_wire_boolean_and_count() {
        let reading = parse_unread(&json!({"unread": true, "unread_count": 3}));
        assert_eq!(reading, Unread { unread: true, count: 3 });
        assert_eq!(reading.badge_text().as_deref(), Some("3"));
        assert_eq!(reading.label(), "3 unread");
        assert_eq!(reading.accessible(), "3 unread messages");
        let legacy = parse_unread(&json!({"id": "t1"}));
        assert!(!legacy.is_unread());
        assert_eq!(legacy.badge_text(), None);
        assert_eq!(Unread::new(false, 0).label(), "Read");
        assert_eq!(Unread::new(true, 0).label(), "Unread");
        assert_eq!(Unread::new(true, 0).accessible(), "Unread");
        assert_eq!(Unread::new(true, 1).accessible(), "1 unread message");
        assert_eq!(Unread::new(true, 120).badge_text().as_deref(), Some("99+"));
    }

    #[test]
    fn rows_merge_and_read_home_lists_and_threads() {
        let home = json!({
            "threads": [
                {"id": "t1", "unread": true, "unread_count": 2},
                {"id": "t2", "unread": false, "unread_count": 0}
            ]
        });
        let mut map = BTreeMap::new();
        merge_unread_rows(&mut map, parse_unread_rows(&home));
        assert_eq!(map["t1"], Unread { unread: true, count: 2 });
        assert!(!map["t2"].is_unread());
        let project = json!({"captains": [{"threads": [{"id": "t3", "unread": true, "unread_count": 1}]}]});
        merge_unread_rows(&mut map, parse_captain_unread_rows(&project));
        assert_eq!(map["t3"], Unread { unread: true, count: 1 });
        let full = json!({"id": "t4", "entries": [], "unread": false, "unread_count": 0});
        merge_unread_rows(&mut map, parse_unread_rows(&full));
        assert!(!map["t4"].is_unread());
    }

    #[test]
    fn timestamps_are_short_clocks_with_full_readable_labels() {
        assert_eq!(short_time("2026-12-18T15:50:00.123Z"), "15:50");
        assert_eq!(short_time("14:14"), "14:14");
        assert_eq!(short_time(""), "");
        assert_eq!(
            full_time("2026-12-18T15:50:00.123Z").as_deref(),
            Some("18 Dec 2026, 15:50 UTC")
        );
        assert_eq!(full_time("14:14"), None);
        assert_eq!(full_time("2026-12-03T09:04:00Z").as_deref(), Some("3 Dec 2026, 09:04 UTC"));
    }

    #[test]
    fn decision_and_proposal_fields_follow_the_contract() {
        let ask = json!({
            "title": "Ship it?",
            "resolution": "answered",
            "at": "2026-12-18T14:12:00Z",
            "answered_at": "2026-12-18T14:14:00.456Z",
            "declined_at": null
        });
        assert_eq!(parse_ask_decision(&ask, false), "2026-12-18T14:14:00.456Z");
        assert_eq!(parse_ask_decision(&ask, true), "");
        let old = json!({"resolution": "declined", "at": "2026-12-18T14:30:00Z"});
        assert_eq!(parse_ask_decision(&old, true), "14:30");
        let undated = json!({"resolution": "declined", "answered_at": null, "declined_at": null});
        assert_eq!(parse_ask_decision(&undated, true), "");

        let row = json!({"id": "p1", "bot": "monkey", "created_at": "2026-12-18T15:50:00.123Z"});
        assert_eq!(parse_proposal_bot(&row).as_deref(), Some("monkey"));
        assert_eq!(parse_proposal_created_at(&row), "2026-12-18T15:50:00.123Z");
        assert_eq!(parse_proposal_bot(&json!({"bot": null})), None);
        assert_eq!(parse_proposal_created_at(&json!({"created_at": null})), "");
    }

    #[test]
    fn seen_reply_and_signature_track_the_servers_numbers() {
        let reply = parse_seen_reply(&json!({
            "id": "t1", "seen": 2, "unread": true, "unread_count": 1
        }));
        assert_eq!(
            reply,
            SeenReply { seen: 2, unread: true, unread_count: 1 }
        );
        assert_eq!(reply.unread(), Unread { unread: true, count: 1 });
        let before = unread_signature(Unread::new(true, 1), "e2", "14:31");
        let seen = unread_signature(Unread::new(false, 0), "e2", "14:31");
        let new_activity = unread_signature(Unread::new(true, 1), "e3", "15:02");
        assert_ne!(before, seen);
        assert_ne!(seen, new_activity);
    }
}
