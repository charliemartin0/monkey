//! Drawing a transcript part: a table's columns, a graph's bars or lines, a report's prose.
//!
//! A part is data; this is the only place that decides what it looks like. Everything sits in
//! the transcript's column at the column's width — no card around a part, no nest of panels.
//! Prose is typeset here: headings a step above body with air before them, bullets that hang,
//! numbered lists drawn as numbers, code in the mono family, and a bold run a real bold run,
//! never asterisks on the page.

use rune::{Align, El, LineCap, PillStyle, Shape, Span, canvas_with, col, row, text};

use crate::markdown::{self, DocBlock, Run};
use crate::mermaid;
use crate::state::{PartView, SeriesView, State};
use crate::theme;

/// One part of an entry, drawn.
pub fn draw(part: &PartView, key: &str) -> El {
    draw_in(part, key, theme::BODY)
}

/// One part of an entry, drawn in the style its speaker's words earn: the person's ask leads
/// at `LEAD`, the captain's reply reads at `BODY`, and a report or a table is prose either way.
pub fn draw_in(part: &PartView, key: &str, font: rune::tok::TextStyle) -> El {
    match part {
        PartView::Text(prose) => prose_in(key, prose, font, theme::text()),
        PartView::RootAnswer(_) => col().key(key).w_full(),
        PartView::Table { columns, rows } => table(key, columns, rows),
        PartView::Graph { title, series } => graph(key, title, series),
        PartView::Report { title, body } => report(key, title, body),
        PartView::Tool {
            command,
            output,
            exit_code,
            duration_ms,
            status,
            ..
        } => tool(
            key,
            command,
            output,
            false,
            false,
            *exit_code,
            *duration_ms,
            status.as_deref(),
        ),
        PartView::Crew { name, line } => crew_line(key, name, line),
        PartView::File { name, size, path } => file_chip(key, name, *size, path),
        PartView::WorkJournal { .. } => col().key(key).w_full(),
    }
}

/// A file attached to the person's message: a quiet raised pill with its display name and
/// human-readable size, the stored path in the tooltip and accessible name. No download
/// route exists in this slice, so the chip is not a button.
fn file_chip(key: &str, name: &str, size: u64, path: &str) -> El {
    let size_label = human_size(size);
    row()
        .key(key.to_string())
        .w_fit()
        .shrink()
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::raised())
        .border(1.0, theme::line())
        .label(format!("File {name}, {size_label}, stored at {path}"))
        .help(format!("{name} · {size_label}\n{path}"))
        .child(
            text(name.to_string())
                .key(format!("{key}-name"))
                .font(theme::LABEL)
                .color(theme::text())
                .max_w(360.0)
                .truncate(),
        )
        .child(
            text(size_label)
                .key(format!("{key}-size"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        )
}

/// Bytes in a human-readable size: `512 B`, `1.5 KB`, `2.4 MB`.
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{:.1} MB", bytes as f64 / MB)
    }
}

/// One named crew member on the roster: its life in one quiet mono line, the same grammar
/// as a tool call.
fn crew_line(key: &str, name: &str, line: &str) -> El {
    text(format!("{name} · {line}"))
        .key(key)
        .font(theme::CODE)
        .color(theme::muted())
        .w_full()
        .wrap()
}

/// A tool call rendered as the catalog's terminal block: raised fill, a hairline border, the
/// mono slot, a `$ <command>` first line, stdout under it, and a footer with the exit code and
/// duration when the wire carries them. The shape stays the same in flight as settled: the
/// command line never moves and stdout settles in beneath it. Past the tail the window keeps,
/// the newest lines stay and the rest is one count with a way to see it all.
#[allow(clippy::too_many_arguments)]
pub fn tool(
    key: &str,
    command: &str,
    output: &[String],
    expanded: bool,
    interactive: bool,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    status: Option<&str>,
) -> El {
    tool_block(
        key,
        command,
        output,
        output.len(),
        expanded,
        interactive.then(|| Press::Part(key.to_string())),
        ToolFooter { exit_code, duration_ms, failed: status == Some("failed") },
    )
}

/// One tool call as the wire streams it: the block a stored call draws, over the tail a poll
/// carries. `total` is the daemon's count of every line the call printed, so the clamp says
/// what it is not showing; opening it asks the daemon for the rest.
#[allow(clippy::too_many_arguments)]
pub fn live_tool(
    key: &str,
    call: Option<&str>,
    command: &str,
    output: &[String],
    total: usize,
    expanded: bool,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    status: Option<&str>,
) -> El {
    tool_block(
        key,
        command,
        output,
        total.max(output.len()),
        expanded,
        call.map(|call| Press::Live(call.to_string())),
        ToolFooter { exit_code, duration_ms, failed: status == Some("failed") },
    )
}

/// What the clamp line's press does: open a stored part, or open a live call's tail.
#[derive(Debug, Clone)]
enum Press {
    Part(String),
    Live(String),
}

/// The optional footer facts a tool block draws only when the payload carries them.
struct ToolFooter {
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    /// The engine marked the call failed; a zero exit code still wears the danger tone.
    failed: bool,
}

/// The block itself, over however much of the output is in hand and the count of all of it.
fn tool_block(
    key: &str,
    command: &str,
    output: &[String],
    total: usize,
    expanded: bool,
    press: Option<Press>,
    footer: ToolFooter,
) -> El {
    let ToolFooter { exit_code, duration_ms, failed } = footer;
    let (hidden, shown) = tail_of(output, total, expanded);
    let has_footer = exit_code.is_some() || duration_ms.is_some();
    if command.is_empty() && output.is_empty() && !has_footer && hidden == 0 {
        return col().key(key).w_full();
    }
    let mut terminal = col()
        .key(format!("{key}-terminal"))
        .w_full()
        .fill(theme::raised())
        .border(1.0, theme::line())
        .radius(theme::RADIUS_CONTROL)
        .py(10.0)
        .px(12.0)
        .gap(2.0);
    if !command.is_empty() {
        let command_line = text(command.to_string())
            .key(format!("{key}-command"))
            .font(theme::CODE)
            .color(theme::text())
            .grow(1.0)
            .min_w(0.0)
            .wrap();
        terminal = terminal.child(
            row()
                .key(format!("{key}-command-line"))
                .w_full()
                .gap(6.0)
                .child(text("$").key(format!("{key}-prompt")).font(theme::CODE).color(theme::muted_2()).shrink())
                .child(command_line),
        );
    }
    // Three readings of the same clamp: what is above the tail and a way to see it, what is
    // above a tail already being fetched, and the way back from the whole output.
    let clamp_words = if hidden > 0 && !expanded {
        format!("… {hidden} lines above · Show all {total}")
    } else if hidden > 0 {
        format!("… {hidden} lines above")
    } else if expanded {
        "Show less".to_string()
    } else {
        String::new()
    };
    if !clamp_words.is_empty() {
        let mut clamp = text(clamp_words)
            .key(format!("{key}-clamp"))
            .font(theme::SMALL)
            .color(theme::muted())
            .pb(4.0)
            .w_full()
            .wrap();
        if let Some(press) = &press {
            let press = press.clone();
            clamp = clamp
                .on_press(move |s: &mut State| match &press {
                    Press::Part(key) => s.toggle_tool(key),
                    Press::Live(call) => s.expand_live(call),
                })
                .py(2.0)
                .pr(6.0);
        }
        terminal = terminal.child(clamp);
    }
    let first = total - shown.len();
    for (index, line) in shown.into_iter().enumerate() {
        terminal = terminal.child(
            text(line.clone())
                .key(format!("{key}-out-{}", first + index))
                .font(theme::CODE)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    if has_footer {
        let mut footer = row()
            .key(format!("{key}-footer"))
            .w_full()
            .pt(6.0)
            .center_y()
            .border_sides([0.5, 0.0, 0.0, 0.0], theme::line());
        if let Some(code) = exit_code {
            footer = footer.child(
                text(format!("exit {code}"))
                    .key(format!("{key}-exit"))
                    .font(theme::CODE)
                    .color(if code == 0 && !failed { theme::success() } else { theme::danger() })
                    .shrink(),
            );
        }
        if exit_code.is_some() && duration_ms.is_some() {
            footer = footer.child(text(" · ").font(theme::CODE).color(theme::muted_3()).shrink());
        }
        if let Some(ms) = duration_ms {
            footer = footer.child(
                text(crate::state::duration_label(ms))
                    .key(format!("{key}-duration"))
                    .font(theme::CODE)
                    .color(theme::muted())
                    .shrink(),
            );
        }
        terminal = terminal.child(footer);
    }
    col().key(key).w_full().child(terminal)
}

/// The lines a tool's output shows: the whole of what is in hand when it fits or the person
/// asked for all of it, else the tail the window keeps. `hidden` counts every line the call
/// printed that is not on screen, whether the window never received it or it is clamped.
fn tail_of(output: &[String], total: usize, expanded: bool) -> (usize, Vec<&String>) {
    let shown: Vec<&String> = if expanded || output.len() <= theme::TOOL_TAIL {
        output.iter().collect()
    } else {
        output
            .iter()
            .skip(output.len() - theme::TOOL_TAIL)
            .collect()
    };
    (total.saturating_sub(shown.len()), shown)
}

/// Inline code's chip: a quiet raised pill with a hairline, its label in mono, kept whole
/// across a line break; selection and copy still take its words as text.
fn inline_code_pill(ink: rune::Color) -> PillStyle {
    PillStyle::new()
        .bg(theme::raised())
        .fg(ink)
        .ring(theme::border(), 1.0)
        .radius(theme::RADIUS_SM)
        .pad_x(4.0)
        .margin_x(2.0)
}

/// The selection highlight: a light accent wash, so text ink stays readable on it.
fn selection_fill() -> rune::Color {
    theme::selection()
}

/// Runs as one wrapped text element: inline code gets a mono span and a pill chip, bold and
/// italic are real spans, and the text can be selected and copied. No width is set, so a row
/// cell or list body can grow inside its row.
fn styled_runs(key: &str, runs: &[Run], font: rune::tok::TextStyle, ink: rune::Color) -> El {
    let mut content = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut pills: Vec<(std::ops::Range<usize>, PillStyle)> = Vec::new();
    for run in runs {
        let start = content.len();
        content.push_str(&run.text);
        let end = content.len();
        if start == end {
            continue;
        }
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
            span = span.mono().size(theme::CODE.size);
            pills.push((start..end, inline_code_pill(ink)));
            styled = true;
        }
        if styled {
            spans.push(span);
        }
    }
    let mut element = text(content)
        .key(key)
        .font(font)
        .color(ink)
        .wrap()
        .selectable(true)
        .selection_color(selection_fill());
    if !spans.is_empty() {
        element = element.spans(spans);
    }
    if !pills.is_empty() {
        element = element.pills(pills);
    }
    element
}

/// Columns and rows, with the rules of a page: one hairline under the header that names the
/// columns, none between the rows — the rows carry themselves. Numbers stay numbers, at the
/// size a person reads, and the first column starts on the column's own left edge.
fn table(key: &str, columns: &[String], rows: &[Vec<String>]) -> El {
    let tracks: Vec<rune::GridTrack> = columns
        .iter()
        .map(|column| {
            let glyphs = column.chars().count() as f32;
            rune::GridTrack::new((glyphs * 7.0 + 28.0).max(96.0), 1.0)
        })
        .collect();

    let header = row()
        .key(format!("{key}-head"))
        .w_full()
        .h(28.0)
        .grid_columns(&tracks)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .children(columns.iter().enumerate().map(|(index, column)| {
            text(column.clone())
                .key(format!("{key}-head-{index}"))
                .font(theme::SMALL)
                .color(theme::muted())
                .px(if index == 0 { 0.0 } else { 12.0 })
                .wrap()
        }));

    let mut body = col().key(format!("{key}-body")).w_full();
    for (row_index, values) in rows.iter().enumerate() {
        body = body.child(
            row()
                .key(format!("{key}-row-{row_index}"))
                .w_full()
                .h(36.0)
                .grid_columns(&tracks)
                .children(values.iter().enumerate().map(|(index, value)| {
                    text(value.clone())
                        .key(format!("{key}-cell-{row_index}-{index}"))
                        .font(theme::BODY)
                        .color(if index == 0 {
                            theme::text()
                        } else {
                            theme::muted()
                        })
                        .px(if index == 0 { 0.0 } else { 12.0 })
                        .truncate_middle()
                })),
        );
    }

    col().key(key).w_full().child(header).child(body)
}

/// A graph: its caption, tick labels down the left, and bars for one series or lines for
/// several. Its gridlines are the faintest guides that still guide.
fn graph(key: &str, title: &str, series: &[SeriesView]) -> El {
    let values: Vec<f64> = series
        .iter()
        .flat_map(|series| series.points.iter().map(|(_, y)| *y))
        .filter(|value| value.is_finite())
        .collect();
    let (low, high) = domain(&values);
    let ticks = [high, (high + low) * 0.5, low];

    let labels = col()
        .key(format!("{key}-ticks"))
        .w(40.0)
        .h(132.0)
        .shrink()
        .justify_between()
        .children(ticks.iter().map(|tick| {
            text(tick_label(*tick))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .align(Align::End)
        }));

    let drawn = series.to_vec();
    let plot = canvas_with(move |size, _scale| plot_shape(size, &drawn, low, high))
        .key(format!("{key}-plot"))
        .grow(1.0)
        .h(132.0)
        .min_w(0.0);

    let xs: Vec<f64> = series
        .iter()
        .flat_map(|series| series.points.iter().map(|(x, _)| *x))
        .filter(|value| value.is_finite())
        .collect();
    let (first, last) = (
        xs.iter().copied().fold(f64::INFINITY, f64::min),
        xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    );
    let mut spine = row()
        .key(format!("{key}-axis"))
        .w_full()
        .pl(40.0)
        .justify_between()
        .child(
            text(x_label(first))
                .font(theme::SMALL)
                .color(theme::muted()),
        );
    if first != last {
        spine = spine.child(
            text(x_label((first + last) * 0.5))
                .font(theme::SMALL)
                .color(theme::muted()),
        );
        spine = spine.child(
            text(x_label(last))
                .font(theme::SMALL)
                .color(theme::muted()),
        );
    }

    let mut legend = row().key(format!("{key}-legend")).gap(16.0).center_y();
    for (index, series) in series.iter().enumerate() {
        legend = legend.child(
            row()
                .key(format!("{key}-legend-{index}"))
                .gap(6.0)
                .center_y()
                .child(
                    rune::el()
                        .key(format!("{key}-legend-{index}-swatch"))
                        .w(10.0)
                        .h(2.0)
                        .fill(series_colour(index)),
                )
                .child(
                    text(series.label.clone())
                        .key(format!("{key}-legend-{index}-label"))
                        .font(theme::SMALL)
                        .color(theme::muted()),
                ),
        );
    }

    let mut chart = col()
        .key(key)
        .w_full()
        .pt(10.0)
        .pb(2.0)
        .gap(6.0)
        .child(
            text(title.to_string())
                .key(format!("{key}-title"))
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(row().key(format!("{key}-plot-row")).w_full().child(labels).child(plot))
        .child(spine);
    if series.len() > 1 {
        chart = chart.child(legend);
    }
    chart.motion(theme::SPRING_FAST)
}

/// The range a graph draws in: zero or the smallest value under it, and a round top above the
/// tallest one, so the ticks read as numbers a person would write.
fn domain(values: &[f64]) -> (f64, f64) {
    let finite: Vec<f64> = values.iter().copied().filter(|value| value.is_finite()).collect();
    if finite.is_empty() {
        return (0.0, 1.0);
    }
    let top = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let bottom = finite.iter().copied().fold(0.0_f64, f64::min).min(0.0);
    if (top - bottom).abs() < 1e-9 {
        return (bottom, bottom + 1.0);
    }
    let step = nice_step((top - bottom) / 3.0);
    let mut high = (top / step).ceil() * step;
    let low = (bottom / step).floor() * step;
    if high - low < step {
        high = low + step;
    }
    (low, high)
}

/// The nearest of 1, 2, 5 and 10 times a power of ten at or above `raw`.
fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let exponent = raw.log10().floor();
    let base = 10_f64.powf(exponent);
    let scaled = raw / base;
    let step = if scaled <= 1.0 {
        1.0
    } else if scaled <= 2.0 {
        2.0
    } else if scaled <= 5.0 {
        5.0
    } else {
        10.0
    };
    step * base
}

fn plot_shape(size: [f32; 2], series: &[SeriesView], low: f64, high: f64) -> Shape {
    let [width, height] = size;
    if width < 2.0 || height < 2.0 {
        return Shape::new();
    }
    let floor = height - 1.0;
    let span = (high - low).max(f64::EPSILON);
    let y_of = |value: f64| {
        let clamped = value.clamp(low, high);
        (floor as f64 - (clamped - low) / span * (floor as f64 - 2.0)) as f32
    };

    let mut shape = Shape::new();
    for step in 0..3 {
        let y = 2.0 + (floor - 2.0) * step as f32 / 2.0;
        shape = shape.line([0.0, y], [width, y], 1.0, LineCap::Butt, theme::line());
    }
    shape = shape.rect([0.0, floor, width, 1.0], theme::border());

    if series.len() == 1 {
        let points = &series[0].points;
        let count = points.len().max(1) as f32;
        let slot = width / count;
        let bar = (slot * 0.56).clamp(2.0, 24.0);
        for (index, (_, value)) in points.iter().enumerate() {
            let x = index as f32 * slot + (slot - bar) * 0.5;
            let y = y_of(*value);
            shape = shape.rect([x, y, bar, (floor - y).max(1.0)], theme::muted_2());
        }
        return shape;
    }

    for (index, series) in series.iter().enumerate() {
        let points = &series.points;
        if points.len() < 2 {
            continue;
        }
        let first = points.first().map(|(x, _)| *x).unwrap_or(0.0);
        let last = points.last().map(|(x, _)| *x).unwrap_or(1.0);
        let across = (last - first).abs().max(f64::EPSILON);
        let path: Vec<[f32; 2]> = points
            .iter()
            .map(|(x, y)| [(((x - first) / across) as f32) * width, y_of(*y)])
            .collect();
        shape = shape.stroke(path, 2.0, series_colour(index));
    }
    shape
}

fn series_colour(index: usize) -> rune::Color {
    match index {
        0 => theme::text(),
        1 => theme::muted(),
        _ => theme::muted_2(),
    }
}

fn tick_label(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

fn x_label(value: f64) -> String {
    if !value.is_finite() {
        String::new()
    } else {
        tick_label(value)
    }
}

/// A report: its title a heading, then its prose — no panel, no box, air doing the separating.
fn report(key: &str, title: &str, body: &str) -> El {
    let empty = body.trim().is_empty();
    col()
        .key(key)
        .w_full()
        .pt(6.0)
        .child(
            text(title.to_string())
                .key(format!("{key}-title"))
                .font(theme::TITLE)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(if empty {
            text("No description yet.")
                .key(format!("{key}-empty"))
                .font(theme::BODY)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
        } else {
            prose_pt(&format!("{key}-prose"), body, 6.0)
        })
}

/// Where a report's prose begins: `pt` below its title, so the title keeps its own air.
fn prose_pt(key: &str, body: &str, pt: f32) -> El {
    prose(key, body).pt(pt)
}

/// Markdown as the window reads it: headings on the type ramp, paragraphs led, lists hanging,
/// inline code in chips, fenced code on the raised step with its language named, tables ruled
/// under the header. Every block's place in the rhythm says what it is.
pub fn prose(key: &str, body: &str) -> El {
    prose_in(key, body, theme::BODY, theme::text())
}

/// The same markdown in a speaker's style: the person's ask leads at `LEAD`, a reply reads at
/// `BODY`, and inline runs keep their chips and weights either way.
pub fn prose_in(key: &str, body: &str, font: rune::tok::TextStyle, ink: rune::Color) -> El {
    let blocks = markdown::document(body);
    prose_blocks_with(&blocks, key, font, ink, None)
}

/// The markdown a reply is still writing: the same parsed blocks, with new words fading in on
/// the text elements so a streamed block grows without snapping.
pub(crate) fn prose_paced(
    key: &str,
    body: &str,
    font: rune::tok::TextStyle,
    ink: rune::Color,
    reveal: f32,
) -> El {
    let blocks = markdown::document(body);
    prose_blocks_with(&blocks, key, font, ink, Some(reveal))
}

/// Parsed blocks drawn with the window's ordinary prose type. Kept for the markdown module's
/// renderer test.
pub fn prose_blocks(blocks: &[DocBlock], key: &str) -> El {
    prose_blocks_with(blocks, key, theme::BODY, theme::text(), None)
}

fn prose_blocks_with(
    blocks: &[DocBlock],
    key: &str,
    font: rune::tok::TextStyle,
    ink: rune::Color,
    reveal: Option<f32>,
) -> El {
    if blocks.is_empty() {
        return fading(styled_runs(key, &[], font, ink).w_full(), reveal);
    }
    if let [block] = blocks {
        return block_view(block, key, font, ink, 0.0, reveal);
    }
    let mut document = col().key(key).w_full().gap(0.0).selection_group(true);
    let mut index = 0;
    while index < blocks.len() {
        match &blocks[index] {
            DocBlock::Bullet(_) | DocBlock::Ordered { .. } => {
                let mut list = col()
                    .key(format!("{key}-list-{index}"))
                    .w_full()
                    .gap(4.0)
                    .selection_group(true);
                if index > 0 {
                    list = list.mt(4.0);
                }
                while index < blocks.len() {
                    let item_key = format!("{key}-{index}");
                    let item = match &blocks[index] {
                        DocBlock::Bullet(runs) => {
                            Some(item_view("•", "- ", runs, &item_key, font, ink, reveal))
                        }
                        DocBlock::Ordered { number, runs } => {
                            let marker = format!("{number}.");
                            Some(item_view(
                                &marker,
                                &format!("{marker} "),
                                runs,
                                &item_key,
                                font,
                                ink,
                                reveal,
                            ))
                        }
                        _ => None,
                    };
                    let Some(item) = item else { break };
                    list = list.child(item);
                    index += 1;
                }
                document = document.child(list);
            }
            block => {
                let top = if index == 0 { 0.0 } else { block_top(block) };
                document = document.child(block_view(
                    block,
                    &format!("{key}-{index}"),
                    font,
                    ink,
                    top,
                    reveal,
                ));
                index += 1;
            }
        }
    }
    document
}

fn fading(element: El, reveal: Option<f32>) -> El {
    match reveal {
        Some(seconds) if seconds > 0.0 => element.reveal(seconds),
        _ => element,
    }
}

fn spaced(element: El, top: f32) -> El {
    if top > 0.0 { element.mt(top) } else { element }
}

fn block_top(block: &DocBlock) -> f32 {
    match block {
        DocBlock::Heading { level, .. } => match level {
            1 => 16.0,
            2 => 14.0,
            _ => 12.0,
        },
        DocBlock::Code { .. } | DocBlock::Table { .. } => 8.0,
        _ => 6.0,
    }
}

fn block_view(
    block: &DocBlock,
    key: &str,
    font: rune::tok::TextStyle,
    ink: rune::Color,
    top: f32,
    reveal: Option<f32>,
) -> El {
    match block {
        DocBlock::Heading { level, runs } => {
            let style = match level {
                1 => theme::TITLE,
                2 => theme::HEADING,
                _ => theme::LABEL,
            };
            spaced(fading(styled_runs(key, runs, style, ink), reveal).w_full(), top)
        }
        DocBlock::Paragraph(runs) => {
            spaced(fading(styled_runs(key, runs, font, ink), reveal).w_full(), top)
        }
        DocBlock::Bullet(runs) => {
            spaced(item_view("•", "- ", runs, key, font, ink, reveal), top)
        }
        DocBlock::Ordered { number, runs } => {
            let marker = format!("{number}.");
            spaced(
                item_view(&marker, &format!("{marker} "), runs, key, font, ink, reveal),
                top,
            )
        }
        DocBlock::Code { language, lines } => {
            if language.eq_ignore_ascii_case("mermaid") {
                diagram(key, &lines.join("\n"), top)
            } else {
                spaced(code_block(key, language, lines, reveal), top)
            }
        }
        DocBlock::Table { columns, rows } => {
            spaced(table_markdown(key, columns, rows, reveal), top)
        }
    }
}

/// One list item: its marker in a column of its own, so the text of every item hangs together.
fn item_view(
    marker: &str,
    prefix: &str,
    runs: &[Run],
    key: &str,
    font: rune::tok::TextStyle,
    ink: rune::Color,
    reveal: Option<f32>,
) -> El {
    let marker_width = if marker == "•" { 10.0 } else { 18.0 };
    row()
        .key(key)
        .w_full()
        .gap(4.0)
        .child(
            text(marker.to_string())
                .key(format!("{key}-mark"))
                .font(font)
                .color(theme::muted())
                .w(marker_width)
                .shrink(),
        )
        .child(
            fading(styled_runs(&format!("{key}-text"), runs, font, ink), reveal)
                .grow(1.0)
                .min_w(0.0)
                .copy_prefix(prefix.to_string()),
        )
}

/// Fenced code on the raised step, its language named above the lines in muted caps, the code
/// itself in mono text ink. The lines share one selection so a drag copies them as written.
fn code_block(key: &str, language: &str, lines: &[String], reveal: Option<f32>) -> El {
    let labeled = !language.is_empty();
    let mut block = col()
        .key(key)
        .w_full()
        .gap(if labeled { 6.0 } else { 2.0 })
        .py(10.0)
        .px(14.0)
        .fill(theme::raised())
        .radius(theme::RADIUS_CONTROL)
        .selection_group(true);
    if labeled {
        block = block.child(fading(
            text(language.to_string())
                .key(format!("{key}-lang"))
                .font(theme::CAPTION)
                .color(theme::muted())
                .w_full()
                .wrap()
                .selectable(true)
                .selection_color(selection_fill()),
            reveal,
        ));
    }
    let mut code = col().key(format!("{key}-lines")).w_full().gap(2.0);
    for (index, line) in lines.iter().enumerate() {
        let line_el = text(line.clone())
            .key(format!("{key}-line-{index}"))
            .font(theme::CODE)
            .color(theme::text())
            .w_full()
            .wrap()
            .min_h(theme::CODE.line_height)
            .selectable(true)
            .selection_color(selection_fill());
        code = code.child(fading(line_el, reveal));
    }
    block.child(code)
}

/// A markdown table: header hairline, proportional columns that wrap instead of clipping, and
/// inline runs in every cell.
fn table_markdown(
    key: &str,
    columns: &[String],
    rows: &[Vec<String>],
    reveal: Option<f32>,
) -> El {
    let mut widths: Vec<usize> = columns.iter().map(|column| column.chars().count()).collect();
    for row in rows {
        for (index, cell) in row.iter().take(columns.len()).enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let weights: Vec<f32> = widths
        .iter()
        .map(|width| (*width).clamp(4, 32) as f32)
        .collect();
    let head = row()
        .key(format!("{key}-head"))
        .w_full()
        .gap(12.0)
        .pb(6.0)
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .children(columns.iter().enumerate().map(|(index, column)| {
            let weight = weights.get(index).copied().unwrap_or(1.0);
            fading(
                styled_runs(
                    &format!("{key}-head-{index}"),
                    &markdown::runs(column),
                    theme::SMALL,
                    theme::muted(),
                ),
                reveal,
            )
            .grow(weight)
            .min_w(0.0)
        }));
    let mut body = col()
        .key(format!("{key}-rows"))
        .w_full()
        .selection_group(true);
    for (row_index, cells) in rows.iter().enumerate() {
        body = body.child(
            row()
                .key(format!("{key}-row-{row_index}"))
                .w_full()
                .gap(12.0)
                .py(6.0)
                .children((0..columns.len()).map(|index| {
                    let value = cells.get(index).map(String::as_str).unwrap_or_default();
                    let weight = weights.get(index).copied().unwrap_or(1.0);
                    fading(
                        styled_runs(
                            &format!("{key}-cell-{row_index}-{index}"),
                            &markdown::runs(value),
                            theme::BODY,
                            theme::text(),
                        ),
                        reveal,
                    )
                    .grow(weight)
                    .min_w(0.0)
                })),
        );
    }
    col()
        .key(key)
        .w_full()
        .selection_group(true)
        .child(head)
        .child(body)
}

/// A plain excerpt of proof text on the window's code surface — the same raised block,
/// mono text ink lines and shared selection a fenced code block uses, with no language label.
pub(crate) fn code_excerpt(key: &str, content: &str) -> El {
    let lines: Vec<String> = content.lines().map(str::to_string).collect();
    let lines = if lines.is_empty() { vec![String::new()] } else { lines };
    code_block(key, "", &lines, None)
}

/// A mermaid fence drawn, or the fence as code with the reason it could not be read.
pub(crate) fn diagram(key: &str, source: &str, top: f32) -> El {
    let drawing = match mermaid::parse(source) {
        Ok(diagram) => mermaid::draw(&diagram),
        Err(reason) => return preformatted(key, source, &reason, top),
    };
    if drawing.boxes.is_empty() {
        return preformatted(key, source, "the flowchart has no boxes to draw", top);
    }
    let lines = drawing.lines.clone();
    let boxes = drawing.boxes.clone();
    let mut surface = col()
        .key(key)
        .w_full()
        .h(drawing.height)
        .min_h(drawing.height)
        .clip_soft(0.0)
        .child(
            canvas_with(move |_size, _scale| arrows(&lines, &boxes))
                .key(format!("{key}-shape"))
                .w_full()
                .h(drawing.height),
        );
    for (index, placed) in drawing.boxes.iter().enumerate() {
        surface = surface.child(
            text(placed.label.clone())
                .key(format!("{key}-node-{index}"))
                .font(theme::BODY)
                .color(theme::text())
                .absolute(placed.x, placed.y)
                .size(placed.w, placed.h)
                .align(Align::Center)
                .align_y(Align::Center)
                .truncate_middle(),
        );
    }
    spaced(surface.motion(theme::SPRING_FAST), top)
}

fn arrows(lines: &[([f32; 2], [f32; 2])], boxes: &[mermaid::Placed]) -> Shape {
    let mut shape = Shape::new();
    for placed in boxes {
        shape = shape.rect([placed.x, placed.y, placed.w, placed.h], theme::ground());
        let [x, y, w, h] = [placed.x, placed.y, placed.w, placed.h];
        shape = shape.line([x, y], [x + w, y], 1.0, LineCap::Butt, theme::line());
        shape = shape.line([x, y + h], [x + w, y + h], 1.0, LineCap::Butt, theme::line());
        shape = shape.line([x, y], [x, y + h], 1.0, LineCap::Butt, theme::line());
        shape = shape.line([x + w, y], [x + w, y + h], 1.0, LineCap::Butt, theme::line());
    }
    for (from, to) in lines {
        shape = shape.line(*from, *to, 1.2, LineCap::Round, theme::muted_2());
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let length = (dx * dx + dy * dy).sqrt().max(0.01);
        let (ux, uy) = (dx / length, dy / length);
        let back = [to[0] - ux * 6.0, to[1] - uy * 6.0];
        let left = [back[0] - uy * 3.0, back[1] + ux * 3.0];
        let right = [back[0] + uy * 3.0, back[1] - ux * 3.0];
        shape = shape.fill(vec![*to, left, right], theme::muted_2());
    }
    shape
}

fn preformatted(key: &str, source: &str, reason: &str, top: f32) -> El {
    let block = col()
        .key(key)
        .w_full()
        .gap(3.0)
        .py(10.0)
        .px(14.0)
        .fill(theme::raised())
        .radius(theme::RADIUS_CONTROL)
        .selection_group(true)
        .children(source.lines().enumerate().map(|(index, line)| {
            text(line.to_string())
                .key(format!("{key}-line-{index}"))
                .font(theme::CODE)
                .color(theme::text())
                .w_full()
                .wrap()
                .selectable(true)
                .selection_color(selection_fill())
        }))
        .child(
            text(format!("Shown as code: {reason}."))
                .key(format!("{key}-reason"))
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
                .wrap()
                .selectable(true)
                .selection_color(selection_fill()),
        );
    spaced(block, top)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(points: &[(f64, f64)]) -> Vec<SeriesView> {
        vec![SeriesView {
            label: "requests".to_string(),
            points: points.to_vec(),
        }]
    }

    #[test]
    fn a_domain_holds_zero_leaves_headroom_and_never_collapses() {
        assert_eq!(domain(&[3.0, 9.0]), (0.0, 10.0));
        assert_eq!(domain(&[0.0]), (0.0, 1.0));
        assert_eq!(domain(&[6.0]), (0.0, 6.0));
        assert_eq!(domain(&[-4.0, 2.0]), (-4.0, 2.0));
        assert_eq!(domain(&[]), (0.0, 1.0));
    }

    #[test]
    fn a_single_series_draws_bars_and_several_draw_lines() {
        let bars = plot_shape([200.0, 100.0], &series(&[(1.0, 1.0), (2.0, 4.0)]), 0.0, 4.0);
        assert!(bars.ops.len() > 4, "gridlines, a floor and two bars: {}", bars.ops.len());

        let lines = plot_shape(
            [200.0, 100.0],
            &[
                SeriesView { label: "a".into(), points: vec![(1.0, 1.0), (2.0, 4.0)] },
                SeriesView { label: "b".into(), points: vec![(1.0, 2.0), (2.0, 3.0)] },
            ],
            0.0,
            4.0,
        );
        assert!(lines.ops.len() >= 6, "gridlines, a floor and two lines: {}", lines.ops.len());
    }

    fn bar_rects(shape: &Shape) -> Vec<[f32; 4]> {
        shape
            .ops
            .iter()
            .filter_map(|op| match op {
                rune::shape::Op::Rect { rect, .. }
                    if rect[2] < 100.0 && rect[3] > 4.0 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_bar_is_capped_and_keeps_a_gap_between_neighbours() {
        let one = plot_shape([560.0, 132.0], &series(&[(1.0, 3.5)]), 0.0, 4.0);
        let bars = bar_rects(&one);
        assert_eq!(bars.len(), 1, "one point, one bar: {bars:?}");
        assert!(bars[0][2] <= 24.0 + 0.01, "not a slab: {bars:?}");
        assert!(bars[0][2] >= 20.0, "a bar, not a hairline: {bars:?}");
        assert!(
            (bars[0][0] + bars[0][2] * 0.5 - 280.0).abs() < 0.5,
            "centred in its slot: {bars:?}"
        );

        let points: Vec<(f64, f64)> = (1..=12).map(|x| (x as f64, x as f64)).collect();
        let many = plot_shape([560.0, 132.0], &series(&points), 0.0, 12.0);
        let bars = bar_rects(&many);
        assert_eq!(bars.len(), 12, "twelve points, twelve bars");
        for pair in bars.windows(2) {
            let gap = pair[1][0] - (pair[0][0] + pair[0][2]);
            assert!(gap > 8.0, "a gap between bars: {gap} in {bars:?}");
        }
    }

    #[test]
    fn tick_labels_drop_a_pointless_decimal() {
        assert_eq!(tick_label(4.0), "4");
        assert_eq!(tick_label(2.5), "2.5");
    }


    #[test]
    fn a_tool_output_keeps_its_tail_and_says_what_is_hidden() {
        let short: Vec<String> = ["one", "two"].iter().map(|s| s.to_string()).collect();
        let (hidden, shown) = tail_of(&short, short.len(), false);
        assert_eq!((hidden, shown), (0, vec![&short[0], &short[1]]));

        let forty: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
        let (hidden, shown) = tail_of(&forty, forty.len(), false);
        assert_eq!(hidden, 37, "37 lines above the 3 the window keeps");
        assert_eq!(shown.len(), theme::TOOL_TAIL);
        assert_eq!(shown.last().map(|line| line.as_str()), Some("line 40"));

        let (hidden, shown) = tail_of(&forty, forty.len(), true);
        assert_eq!(hidden, 0);
        assert_eq!(shown.len(), 40, "the person asked for all of it");
    }

    /// The live half: a poll carries only a tail, and the daemon's count is the whole truth
    /// about what sits above it — never the tail's own length.
    #[test]
    fn a_live_tail_hides_what_it_never_received() {
        let tail: Vec<String> = (981..=1000).map(|n| format!("line {n}")).collect();
        let (hidden, shown) = tail_of(&tail, 1000, false);
        assert_eq!(hidden, 997, "1000 lines printed, 3 on screen");
        assert_eq!(shown.last().map(|line| line.as_str()), Some("line 1000"));

        let (hidden, shown) = tail_of(&tail, 1000, true);
        assert_eq!(hidden, 980, "opened, but the rest is still being fetched");
        assert_eq!(shown.len(), tail.len());
    }
}
