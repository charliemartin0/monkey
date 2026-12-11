//! Just enough markdown to read a plan or a report in the window: headings, bullets,
//! paragraphs, fenced code, and a mermaid block kept whole for the diagram drawer.

/// One block of markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(String),
    Subheading(String),
    Bullet(String),
    Body(String),
    /// A fenced block that is not a diagram, one line per entry.
    Code(Vec<String>),
    /// A ```mermaid fence, its source kept for [`crate::mermaid`].
    Mermaid(String),
}

/// A line a reader sees, after the blocks are flattened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Heading,
    Subheading,
    Bullet,
    Code,
    Body,
}

/// Reads markdown into blocks. Blank lines and the fences themselves are not blocks.
pub fn blocks(markdown: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut fence: Option<(String, Vec<String>)> = None;
    for raw in markdown.lines() {
        let line = raw.trim_end();
        match &mut fence {
            Some((_, body)) => {
                if line.trim_start().starts_with("```") {
                    let (language, body) = fence.take().expect("the open fence");
                    if language == "mermaid" {
                        out.push(Block::Mermaid(body.join("\n")));
                    } else {
                        out.push(Block::Code(body));
                    }
                } else {
                    body.push(line.to_string());
                }
            }
            None => {
                if let Some(language) = line.trim_start().strip_prefix("```") {
                    let language = language.split_whitespace().next().unwrap_or_default();
                    fence = Some((language.to_string(), Vec::new()));
                    continue;
                }
                let trimmed = line.trim_start();
                if let Some(heading) = trimmed.strip_prefix("# ") {
                    out.push(Block::Heading(heading.to_string()));
                } else if let Some(heading) = trimmed.strip_prefix("## ") {
                    out.push(Block::Subheading(heading.to_string()));
                } else if let Some(heading) = trimmed.strip_prefix("### ") {
                    out.push(Block::Subheading(heading.to_string()));
                } else if let Some(bullet) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                    out.push(Block::Bullet(bullet.to_string()));
                } else if trimmed.is_empty() {
                    continue;
                } else {
                    out.push(Block::Body(trimmed.to_string()));
                }
            }
        }
    }
    if let Some((language, body)) = fence {
        if language == "mermaid" {
            out.push(Block::Mermaid(body.join("\n")));
        } else {
            out.push(Block::Code(body));
        }
    }
    out
}

/// The same markdown as one line per line, for a place that only takes lines: a mermaid
/// fence reads as its code, never as a diagram.
pub fn lines(markdown: &str) -> Vec<(LineKind, String)> {
    let mut out = Vec::new();
    for block in blocks(markdown) {
        match block {
            Block::Heading(text) => out.push((LineKind::Heading, text)),
            Block::Subheading(text) => out.push((LineKind::Subheading, text)),
            Block::Bullet(text) => out.push((LineKind::Bullet, text)),
            Block::Body(text) => out.push((LineKind::Body, text)),
            Block::Code(lines) => {
                out.extend(lines.into_iter().map(|line| (LineKind::Code, line)));
            }
            Block::Mermaid(source) => {
                out.extend(source.lines().map(|line| (LineKind::Code, line.to_string())));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_bullets_paragraphs_and_code_become_lines() {
        assert_eq!(
            lines("# Plan\n\nA sentence.\n- one\n```\ncode\n```\n## Later\n"),
            vec![
                (LineKind::Heading, "Plan".to_string()),
                (LineKind::Body, "A sentence.".to_string()),
                (LineKind::Bullet, "one".to_string()),
                (LineKind::Code, "code".to_string()),
                (LineKind::Subheading, "Later".to_string()),
            ]
        );
    }

    #[test]
    fn a_mermaid_fence_stays_a_diagram_and_other_fences_are_code() {
        let blocks = blocks("Report\n\n```mermaid\ngraph TD\n  A --> B\n```\n\n```sh\nls\n```\n");
        assert_eq!(
            blocks,
            vec![
                Block::Body("Report".to_string()),
                Block::Mermaid("graph TD\n  A --> B".to_string()),
                Block::Code(vec!["ls".to_string()]),
            ]
        );
    }

    #[test]
    fn an_unclosed_fence_still_reads() {
        let blocks = blocks("```mermaid\ngraph TD\n  A --> B\n");
        assert_eq!(blocks, vec![Block::Mermaid("graph TD\n  A --> B".to_string())]);
    }
}
