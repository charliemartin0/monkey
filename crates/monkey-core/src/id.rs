//! Sortable, path-safe identifiers.
//!
//! A Crockford-style base32 of nanoseconds plus a counter: lowercase, no `i l o
//! u`, and ordered by creation time when sorted as strings.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn encode(mut value: u64, width: usize) -> String {
    let mut out = vec![b'0'; width];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
    let _ = value;
    String::from_utf8(out).expect("base32 is ascii")
}

/// A fresh identifier such as `03f4k9d2m1ab7c`.
pub fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed) & 0xfff;
    format!("{}{}", encode(nanos, 10), encode(count, 3))
}

/// Whether `id` is safe to use as a single path component.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_lowercase_and_path_safe() {
        let id = new_id();
        assert_eq!(id.len(), 13);
        assert!(is_valid_id(&id), "{id}");
    }

    #[test]
    fn ids_sort_by_creation() {
        let first = new_id();
        let second = new_id();
        assert!(first < second, "{first} should sort before {second}");
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<String> = (0..1000).map(|_| new_id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 1000);
    }

    #[test]
    fn ids_cannot_escape_a_path() {
        for bad in ["", "..", "../x", "A", "a/b", "a.b", "a b"] {
            assert!(!is_valid_id(bad), "{bad:?} must be rejected");
        }
    }
}
