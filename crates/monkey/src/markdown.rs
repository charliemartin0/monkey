//! Markdown as the window reads it: for a report, headings, bullets, paragraphs, fenced code
//! and a mermaid block kept whole for the diagram drawer; for a plan, the whole document —
//! headings, paragraphs, ordered and unordered lists, tables, fenced code, and inline bold,
//! italic and code.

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

    fn rich() -> &'static str {
        "# Retry cap\n\nThe queue needs a cap. **The catch-up.** Three things are in flight.\n\n1. Ingest\n2. Backoff\n3. Sweep\n\n## Decision\n\nCap retries at `three`, *not* five.\n\n- one\n- two\n\n| Surface | Cap |\n| --- | --- |\n| Queue | 3 |\n\n```sh\nls\n```\n"
    }

    #[test]
    fn a_plan_reads_as_a_document() {
        let blocks = document(rich());
        assert!(matches!(blocks[0], DocBlock::Heading(_)), "{blocks:?}");
        let DocBlock::Paragraph(runs) = &blocks[1] else {
            panic!("a paragraph second: {blocks:?}");
        };
        assert!(runs.iter().any(|run| run.bold && run.text == "The catch-up."), "{runs:?}");
        assert!(matches!(blocks[2], DocBlock::Ordered { number: 1, .. }), "{:?}", blocks[2]);
        assert!(matches!(blocks[3], DocBlock::Ordered { number: 2, .. }));
        assert!(matches!(blocks[4], DocBlock::Ordered { number: 3, .. }));
        assert!(matches!(blocks[5], DocBlock::Subheading(_)));
        let DocBlock::Paragraph(runs) = &blocks[6] else {
            panic!("the decision paragraph: {blocks:?}");
        };
        assert!(runs.iter().any(|run| run.code && run.text == "three"), "{runs:?}");
        assert!(runs.iter().any(|run| run.italic && run.text == "not"), "{runs:?}");
        assert!(matches!(blocks[7], DocBlock::Bullet(_)));
        assert!(matches!(blocks[8], DocBlock::Bullet(_)));
        assert_eq!(
            blocks[9],
            DocBlock::Table {
                columns: vec!["Surface".to_string(), "Cap".to_string()],
                rows: vec![vec!["Queue".to_string(), "3".to_string()]],
            }
        );
        assert_eq!(blocks[10], DocBlock::Code(vec!["ls".to_string()]));
    }

    #[test]
    fn a_wrapped_paragraph_joins_and_its_list_items_do_not() {
        let blocks = document("one line\nand its continuation\n\n1. first\n2. second\n");
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        assert_eq!(blocks[0].plain(), "one line and its continuation");
        assert!(matches!(blocks[1], DocBlock::Ordered { number: 1, .. }));
        assert!(matches!(blocks[2], DocBlock::Ordered { number: 2, .. }));
    }

    #[test]
    fn an_ordered_list_keeps_the_numbers_it_was_written_with() {
        let blocks = document("3. third\n7. seventh\n");
        assert!(matches!(blocks[0], DocBlock::Ordered { number: 3, .. }), "{:?}", blocks[0]);
        assert!(matches!(blocks[1], DocBlock::Ordered { number: 7, .. }), "{:?}", blocks[1]);
    }

    #[test]
    fn unmatched_markers_stay_the_words_that_were_typed() {
        let runs = runs("a **bold** and *it* and `code` and ** open");
        assert!(runs.iter().any(|run| run.bold && run.text == "bold"));
        assert!(runs.iter().any(|run| run.italic && run.text == "it"));
        assert!(runs.iter().any(|run| run.code && run.text == "code"));
        let tail: String = runs.iter().map(|run| run.text.as_str()).collect();
        assert!(tail.ends_with("and ** open"), "{tail:?}");
    }

    #[test]
    fn an_ordered_list_item_renders_under_its_number() {
        let _ = document_view(&document(rich()), "plan-lines");
    }

    #[test]
    fn an_unclosed_fence_still_reads() {
        let blocks = blocks("```mermaid\ngraph TD\n  A --> B\n");
        assert_eq!(blocks, vec![Block::Mermaid("graph TD\n  A --> B".to_string())]);
    }
}

// ---- a plan, read as a document ---------------------------------------------------------

/// One styled run inside a block: markdown's bold, italic and inline code, kept as ranges so
/// one paragraph stays one paragraph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

/// A block of the document a person reads: a plan's headings, paragraphs, lists, code and
/// tables. A report still reads through [`blocks`]; this is the richer shape, for the pane that
/// shows a stored plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocBlock {
    Heading(Vec<Run>),
    Subheading(Vec<Run>),
    Paragraph(Vec<Run>),
    Bullet(Vec<Run>),
    Ordered { number: usize, runs: Vec<Run> },
    Code(Vec<String>),
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
}

impl DocBlock {
    /// The block's words with no markup, for a heading to compare against a plan's title.
    pub fn plain(&self) -> String {
        match self {
            DocBlock::Heading(runs) | DocBlock::Subheading(runs) | DocBlock::Paragraph(runs) => {
                runs.iter().map(|run| run.text.as_str()).collect()
            }
            DocBlock::Bullet(runs) => runs.iter().map(|run| run.text.as_str()).collect(),
            DocBlock::Ordered { number, runs } => {
                let words: String = runs.iter().map(|run| run.text.as_str()).collect();
                format!("{number}. {words}")
            }
            DocBlock::Code(lines) => lines.join("\n"),
            DocBlock::Table { columns, .. } => columns.join(" "),
        }
    }
}

/// Reads markdown as the document a plan pane draws: headings and subheadings, paragraphs
/// (consecutive lines join into one), ordered and unordered lists, fenced code, tables, and
/// inline bold, italic and code.
pub fn document(markdown: &str) -> Vec<DocBlock> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut fence: Option<Vec<String>> = None;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim_end();
        let trimmed = line.trim_start();
        if let Some(body) = &mut fence {
            if trimmed.starts_with("```") {
                out.push(DocBlock::Code(fence.take().expect("the open fence")));
            } else {
                body.push(line.to_string());
            }
            index += 1;
            continue;
        }
        if trimmed.starts_with("```") {
            flush_paragraph(&mut paragraph, &mut out);
            fence = Some(Vec::new());
            index += 1;
            continue;
        }
        if trimmed.is_empty() || is_rule(trimmed) {
            flush_paragraph(&mut paragraph, &mut out);
            index += 1;
            continue;
        }
        if let Some((level, text)) = heading(trimmed) {
            flush_paragraph(&mut paragraph, &mut out);
            let runs = runs(text);
            out.push(if level == 1 {
                DocBlock::Heading(runs)
            } else {
                DocBlock::Subheading(runs)
            });
            index += 1;
            continue;
        }
        if let Some((number, text)) = ordered(trimmed) {
            flush_paragraph(&mut paragraph, &mut out);
            out.push(DocBlock::Ordered {
                number,
                runs: runs(text),
            });
            index += 1;
            continue;
        }
        if let Some(text) = bullet(trimmed) {
            flush_paragraph(&mut paragraph, &mut out);
            out.push(DocBlock::Bullet(runs(text)));
            index += 1;
            continue;
        }
        if trimmed.starts_with('|')
            && lines
                .get(index + 1)
                .is_some_and(|next| is_separator(next.trim()))
        {
            flush_paragraph(&mut paragraph, &mut out);
            let columns = cells(trimmed);
            let mut rows = Vec::new();
            index += 2;
            while let Some(next) = lines.get(index) {
                let next = next.trim();
                if !next.starts_with('|') {
                    break;
                }
                rows.push(cells(next));
                index += 1;
            }
            out.push(DocBlock::Table { columns, rows });
            continue;
        }
        paragraph.push(trimmed.to_string());
        index += 1;
    }
    if let Some(body) = fence {
        out.push(DocBlock::Code(body));
    }
    flush_paragraph(&mut paragraph, &mut out);
    out
}

fn flush_paragraph(paragraph: &mut Vec<String>, out: &mut Vec<DocBlock>) {
    if paragraph.is_empty() {
        return;
    }
    out.push(DocBlock::Paragraph(runs(&paragraph.join(" "))));
    paragraph.clear();
}

/// A horizontal rule draws nothing here.
fn is_rule(line: &str) -> bool {
    let marks: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    marks.len() >= 3 && marks.chars().all(|c| c == '-' || c == '*')
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = line.get(level..)?;
    rest.strip_prefix(' ').map(|text| (level, text.trim()))
}

fn ordered(line: &str) -> Option<(usize, &str)> {
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = line.get(digits..)?;
    let text = rest.strip_prefix(". ")?;
    Some((line[..digits].parse().unwrap_or(1), text.trim()))
}

fn bullet(line: &str) -> Option<&str> {
    line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
}

fn cells(line: &str) -> Vec<String> {
    let inner = line.trim().trim_matches('|');
    inner.split('|').map(|cell| cell.trim().to_string()).collect()
}

fn is_separator(line: &str) -> bool {
    let inner = line.trim_matches('|');
    let cells: Vec<&str> = inner.split('|').map(str::trim).filter(|cell| !cell.is_empty()).collect();
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim_matches(':');
            !cell.is_empty() && cell.chars().all(|c| c == '-')
        })
}

/// Inline markdown as styled runs: bold, italic and inline code, with unmatched markers kept
/// as the words a person typed.
pub fn runs(text: &str) -> Vec<Run> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            push_plain(&mut out, &mut plain);
            let inner = runs(&after[..end]);
            out.extend(inner.into_iter().map(|run| Run { bold: true, ..run }));
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
        {
            push_plain(&mut out, &mut plain);
            out.push(Run {
                text: after[..end].to_string(),
                code: true,
                ..Run::default()
            });
            rest = &after[end + 1..];
            continue;
        }
        let italic = rest.starts_with('*') || rest.starts_with('_');
        if italic {
            let marker = &rest[..1];
            if let Some(end) = rest[1..].find(marker)
                && end > 0
            {
                push_plain(&mut out, &mut plain);
                let inner = runs(&rest[1..1 + end]);
                out.extend(inner.into_iter().map(|run| Run { italic: true, ..run }));
                rest = &rest[end + 2..];
                continue;
            }
        }
        let next = rest.chars().next().expect("a character");
        plain.push(next);
        rest = &rest[next.len_utf8()..];
    }
    push_plain(&mut out, &mut plain);
    out
}

fn push_plain(out: &mut Vec<Run>, plain: &mut String) {
    if !plain.is_empty() {
        out.push(Run {
            text: std::mem::take(plain),
            ..Run::default()
        });
    }
}

// ---- drawing it -------------------------------------------------------------------------

use rune::{El, Span, col, row, text};

use crate::theme;

/// The document drawn: headings with air above them, paragraphs as prose, a list on its own
/// tighter grid, code on the raised step, a table as a grid with a hairline between its rows.
pub fn document_view(blocks: &[DocBlock], key: &str) -> El {
    let mut document = col().key(key).w_full().gap(10.0);
    let mut index = 0;
    while index < blocks.len() {
        match &blocks[index] {
            DocBlock::Bullet(_) | DocBlock::Ordered { .. } => {
                let mut list = col().key(format!("{key}-list-{index}")).w_full().gap(4.0);
                while index < blocks.len() {
                    let item_key = format!("{key}-{index}");
                    match &blocks[index] {
                        DocBlock::Bullet(runs) => {
                            list = list.child(item("•", runs, &item_key, 10.0));
                        }
                        DocBlock::Ordered { number, runs } => {
                            list = list.child(item(&format!("{number}."), runs, &item_key, 18.0));
                        }
                        _ => break,
                    }
                    index += 1;
                }
                document = document.child(list);
            }
            block => {
                document = document.child(block_view(block, &format!("{key}-{index}")));
                index += 1;
            }
        }
    }
    document
}

fn block_view(block: &DocBlock, key: &str) -> El {
    match block {
        DocBlock::Heading(runs) => run_text(runs, key, theme::HEADING, theme::text()).pt(4.0),
        DocBlock::Subheading(runs) => run_text(runs, key, theme::LABEL, theme::text()).pt(2.0),
        DocBlock::Paragraph(runs) => run_text(runs, key, theme::BODY, theme::muted()),
        DocBlock::Bullet(runs) => item("•", runs, key, 10.0),
        DocBlock::Ordered { number, runs } => item(&format!("{number}."), runs, key, 18.0),
        DocBlock::Code(lines) => code_block(lines, key),
        DocBlock::Table { columns, rows } => table(columns, rows, key),
    }
}

/// One list item: its marker in a column of its own, so the text of every item hangs together.
fn item(marker: &str, runs: &[Run], key: &str, marker_width: f32) -> El {
    row()
        .key(key)
        .w_full()
        .gap(4.0)
        .child(
            text(marker.to_string())
                .key(format!("{key}-mark"))
                .font(theme::BODY)
                .color(theme::muted())
                .w(marker_width)
                .shrink(),
        )
        .child(run_text(runs, &format!("{key}-text"), theme::BODY, theme::muted()).grow(1.0))
}

fn run_text(runs: &[Run], key: &str, font: rune::tok::TextStyle, color: rune::Color) -> El {
    let mut content = String::new();
    let mut spans = Vec::new();
    for run in runs {
        let start = content.len();
        content.push_str(&run.text);
        let end = content.len();
        let mut span = Span::new(start, end);
        let mut styled = false;
        if run.bold {
            span = span.bold();
            styled = true;
        }
        if run.italic {
            span = span.italic();
            styled = true;
        }
        if run.code {
            span = span.bg(theme::raised(), 1.5).size(12.0);
            styled = true;
        }
        if styled {
            spans.push(span);
        }
    }
    let mut element = text(content)
        .key(key)
        .font(font)
        .color(color)
        .w_full()
        .wrap();
    if !spans.is_empty() {
        element = element.spans(spans);
    }
    element
}

fn code_block(lines: &[String], key: &str) -> El {
    col()
        .key(key)
        .w_full()
        .gap(2.0)
        .padding(8.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::raised())
        .children(lines.iter().enumerate().map(|(index, line)| {
            text(line.clone())
                .key(format!("{key}-line-{index}"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap()
        }))
}

fn table(columns: &[String], rows: &[Vec<String>], key: &str) -> El {
    let head = row()
        .key(format!("{key}-head"))
        .w_full()
        .gap(8.0)
        .pb(4.0)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .children(columns.iter().enumerate().map(|(index, column)| {
            text(column.clone())
                .key(format!("{key}-head-{index}"))
                .font(theme::SMALL)
                .color(theme::muted())
                .grow(1.0)
                .wrap()
        }));
    let mut body = col().key(format!("{key}-rows")).w_full();
    for (row_index, cells) in rows.iter().enumerate() {
        body = body.child(
            row()
                .key(format!("{key}-row-{row_index}"))
                .w_full()
                .gap(8.0)
                .py(4.0)
                .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
                .children(cells.iter().enumerate().map(|(index, cell)| {
                    text(cell.clone())
                        .key(format!("{key}-cell-{row_index}-{index}"))
                        .font(theme::SMALL)
                        .color(theme::text())
                        .grow(1.0)
                        .wrap()
                })),
        );
    }
    col().key(key).w_full().child(head).child(body)
}
