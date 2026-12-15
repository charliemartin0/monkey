//! The last lines of a tool's output, bounded.
//!
//! A live poll may carry a command's output a thousand times, so what a poll
//! carries is a tail: the last [`LINES`] lines, at most [`BYTES`] of them, whole
//! lines only and never half a character. The rest of the output is kept by the
//! turn for the one route that asks for it, and after the turn settles the
//! transcript holds it.

/// The most lines a tail carries.
pub const LINES: usize = 20;

/// The most bytes a tail carries.
pub const BYTES: usize = 4 * 1024;

/// Bounds a streaming suffix while preserving a trailing newline for the next delta.
pub fn bound_stream(text: &mut String) {
    let body = text.strip_suffix('\n').unwrap_or(text.as_str());
    let mut start = 0;
    let mut breaks = 0;
    for (index, byte) in body.bytes().enumerate().rev() {
        if byte == b'\n' {
            breaks += 1;
            if breaks == LINES {
                start = index + 1;
                break;
            }
        }
    }
    while text.len() - start > BYTES {
        match text[start..].find('\n') {
            Some(end) if start + end + 1 < text.len() => start += end + 1,
            _ => {
                start = text.len() - BYTES;
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                break;
            }
        }
    }
    text.drain(..start);
}

/// The end of a tool's output: as much of it as a poll can afford.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tail {
    text: String,
    lines: usize,
}

impl Tail {
    /// The tail of `output`, and how many lines `output` has in all.
    pub fn of(output: &str) -> Tail {
        let body = output.strip_suffix('\n').unwrap_or(output);
        if body.is_empty() {
            return Tail::default();
        }
        let lines = body.bytes().filter(|byte| *byte == b'\n').count() + 1;

        // Walk back to the start of the twentieth line from the end, or the
        // start of the output when it has fewer.
        let mut start = 0;
        let mut breaks = 0;
        for (index, byte) in body.bytes().enumerate().rev() {
            if byte == b'\n' {
                breaks += 1;
                if breaks == LINES {
                    start = index + 1;
                    break;
                }
            }
        }
        let mut text = &body[start..];

        // Then drop whole lines from the front until what is left fits. A single
        // line longer than the cap is cut at a character boundary instead: the
        // cap wins, and the text stays valid.
        while text.len() > BYTES {
            match text.find('\n') {
                Some(end) => text = &text[end + 1..],
                None => {
                    text = &text[char_boundary(text, text.len() - BYTES)..];
                    break;
                }
            }
        }

        Tail {
            text: text.to_string(),
            lines,
        }
    }

    /// The bounded text, whole lines, no trailing newline.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many lines the whole output had, not how many the tail carries.
    pub fn lines(&self) -> usize {
        self.lines
    }
}

/// Every line of an output, with a trailing newline ending the last line rather
/// than starting an empty one.
pub fn lines(output: &str) -> Vec<String> {
    let body = output.strip_suffix('\n').unwrap_or(output);
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n').map(str::to_string).collect()
}

/// The largest index at or below `index` that does not split a character.
fn char_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(count: usize) -> String {
        let mut output = String::new();
        for line in 1..=count {
            output.push_str(&format!("{line}\n"));
        }
        output
    }

    #[test]
    fn streaming_bound_keeps_last_lines_and_preserves_newline() {
        let mut text = numbered(30);
        bound_stream(&mut text);
        assert!(text.starts_with("11\n"));
        assert!(text.ends_with("30\n"));
        text.push_str(&"é".repeat(3000));
        bound_stream(&mut text);
        assert!(text.len() <= BYTES);
        assert!(text.ends_with('é'));
    }

    #[test]
    fn a_long_output_keeps_its_last_twenty_lines_and_counts_them_all() {
        let tail = Tail::of(&numbered(40));
        assert_eq!(tail.lines(), 40);
        assert_eq!(tail.text().lines().count(), LINES);
        assert_eq!(tail.text().lines().next(), Some("21"));
        assert_eq!(tail.text().lines().last(), Some("40"));
        assert!(!tail.text().ends_with('\n'));
    }

    #[test]
    fn a_short_output_is_carried_whole() {
        let tail = Tail::of("one\ntwo\n");
        assert_eq!(tail.lines(), 2);
        assert_eq!(tail.text(), "one\ntwo");
    }

    #[test]
    fn no_output_is_no_lines() {
        let tail = Tail::of("");
        assert_eq!(tail.lines(), 0);
        assert_eq!(tail.text(), "");
    }

    #[test]
    fn twenty_long_lines_are_cut_to_four_kib_on_a_line_boundary() {
        let line = "x".repeat(300);
        let mut output = String::new();
        for index in 0..20 {
            output.push_str(&format!("{index:02} {line}\n"));
        }
        let tail = Tail::of(&output);
        assert_eq!(tail.lines(), 20);
        assert!(tail.text().len() <= BYTES, "{} bytes", tail.text().len());
        assert!(
            tail.text().starts_with("07 "),
            "the cut drops whole lines: {:?}",
            &tail.text()[..4]
        );
        assert!(tail.text().lines().all(|line| line.len() == 303));
    }

    #[test]
    fn a_cut_never_lands_inside_a_character() {
        let line = "é".repeat(2000);
        let output = format!("first\n{line}\nlast\n");
        let tail = Tail::of(&output);
        assert!(tail.text().len() <= BYTES);
        assert!(tail.text().ends_with("last"));
    }

    #[test]
    fn one_line_longer_than_the_cap_keeps_its_end() {
        let output = format!("{}\n", "é".repeat(4000));
        let tail = Tail::of(&output);
        assert_eq!(tail.lines(), 1);
        assert!(tail.text().len() <= BYTES, "{} bytes", tail.text().len());
        assert!(tail.text().chars().all(|character| character == 'é'));
    }

    #[test]
    fn lines_work_on_slices_too() {
        assert_eq!(lines("a\nb\n"), vec!["a", "b"]);
        assert_eq!(lines("a\nb"), vec!["a", "b"]);
        assert_eq!(lines(""), Vec::<String>::new());
        assert_eq!(lines("a\n\n"), vec!["a", ""]);
    }
}
