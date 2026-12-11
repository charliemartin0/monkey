//! Drawing a transcript part: a table's columns, a graph's bars or lines, a report's prose.
//!
//! A part is data; this is the only place that decides what it looks like. Everything sits in
//! the transcript's column at the column's width — no card around a part, no nest of panels.
//! Prose is typeset here: headings a step above body with air before them, bullets that hang,
//! numbered lists drawn as numbers, code in the mono family, and a bold run a real bold run,
//! never asterisks on the page.

use rune::{Align, El, LineCap, Shape, Span, canvas_with, col, rich, row, text};
use rune::tok::motion;

use crate::markdown::{self, Block};
use crate::mermaid;
use crate::state::{PartView, SeriesView};
use crate::theme;

/// One part of an entry, drawn.
pub fn draw(part: &PartView, key: &str) -> El {
    match part {
        PartView::Text(prose) => prose_line(key, prose, theme::text()),
        PartView::Table { columns, rows } => table(key, columns, rows),
        PartView::Graph { title, series } => graph(key, title, series),
        PartView::Report { title, body } => report(key, title, body),
    }
}

/// One plain line of prose: wrapped, with the runs markdown gave it drawn as themselves.
fn prose_line(key: &str, line: &str, ink: rune::Color) -> El {
    let (content, spans) = styled_line(line);
    rich(content, spans)
        .key(key)
        .font(theme::BODY)
        .color(ink)
        .w_full()
        .wrap()
}

/// A line of markdown with the runs the window can read asterisks into: `**bold**` a bold
/// run, `` `code` `` a code run on the raised step, and `1.` a numbered item's mark. The
/// marks themselves are kept as the text's own prefix, so a hanging indent aligns the words.
fn styled_line(line: &str) -> (String, Vec<Span>) {
    let mut content = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let bytes: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index < bytes.len() {
        if bytes.get(index) == Some(&'*') && bytes.get(index + 1) == Some(&'*') {
            if let Some(end) = find_pairs(&bytes, index + 2, '*', 2) {
                let start = content.chars().count();
                content.extend(&bytes[index + 2..end]);
                let finish = content.chars().count();
                spans.push(Span::new(start, finish).bold());
                index = end + 2;
                continue;
            }
        }
        if bytes.get(index) == Some(&'`') {
            if let Some(end) = bytes[index + 1..].iter().position(|c| *c == '`').map(|p| index + 1 + p) {
                let start = content.chars().count();
                content.extend(&bytes[index + 1..end]);
                let finish = content.chars().count();
                spans.push(Span::new(start, finish).mono().bg(theme::raised(), 2.0));
                index = end + 1;
                continue;
            }
        }
        content.push(bytes[index]);
        index += 1;
    }
    // A numbered item's mark is the digits and the period: muted, and the words hang from it.
    let number_end = content
        .char_indices()
        .scan(0usize, |seen, (at, mark)| {
            let digit = mark.is_ascii_digit();
            let keep = *seen < 4 && (digit || (*seen > 0 && mark == '.'));
            if keep {
                *seen += digit as usize + (mark == '.') as usize;
            }
            keep.then_some(at + mark.len_utf8())
        })
        .last();
    if let Some(end) = number_end {
        if content[..end].ends_with('.') {
            spans.insert(0, Span::new(0, content[..end].chars().count()).color(theme::muted()));
        }
    }
    (content, spans)
}

/// Where a closing run of `count` equal glyphs sits, if it is on this line at all.
fn find_pairs(bytes: &[char], from: usize, glyph: char, count: usize) -> Option<usize> {
    let mut run = 0;
    for (offset, mark) in bytes.iter().enumerate().skip(from) {
        if *mark == glyph {
            run += 1;
            if run >= count {
                return Some(offset + 1 - count);
            }
        } else {
            run = 0;
        }
    }
    None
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
                            theme::text().alpha(0.85)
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
    chart.motion(motion::SNAPPY)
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
        shape = shape.line([0.0, y], [width, y], 1.0, LineCap::Butt, theme::muted().alpha(0.10));
    }
    shape = shape.rect([0.0, floor, width, 1.0], theme::muted().alpha(0.28));

    if series.len() == 1 {
        let points = &series[0].points;
        let count = points.len().max(1) as f32;
        let slot = width / count;
        let bar = (slot * 0.56).clamp(2.0, 24.0);
        for (index, (_, value)) in points.iter().enumerate() {
            let x = index as f32 * slot + (slot - bar) * 0.5;
            let y = y_of(*value);
            shape = shape.rect([x, y, bar, (floor - y).max(1.0)], theme::text().alpha(0.35));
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
        _ => theme::text().alpha(0.5),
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
                .font(theme::HEADING)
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

/// Markdown as the window reads it: headings with air before them, paragraphs led, lists
/// hanging, code mono on the quiet step. Every block's place in the rhythm says what it is.
pub fn prose(key: &str, body: &str) -> El {
    let mut prose = col().key(key).w_full().gap(0.0);
    for (index, block) in markdown::blocks(body).into_iter().enumerate() {
        let block_key = format!("{key}-{index}");
        prose = prose.child(match block {
            Block::Heading(line) => text(line)
                .key(block_key)
                .font(theme::HEADING)
                .color(theme::text())
                .pt(16.0)
                .w_full()
                .wrap(),
            Block::Subheading(line) => text(line)
                .key(block_key)
                .font(theme::LABEL)
                .color(theme::text())
                .pt(12.0)
                .w_full()
                .wrap(),
            Block::Bullet(line) => crate::view::bullet(block_key, &line)
                .pt(3.0)
                .color(theme::text()),
            Block::Body(line) => prose_line(&block_key, &line, theme::text()).pt(6.0),
            Block::Code(lines) => col()
                .key(block_key)
                .w_full()
                .gap(2.0)
                .pt(8.0)
                .py(10.0).px(14.0)
                .fill(theme::raised())
                .radius(8.0)
                .children(lines.into_iter().map(|line| {
                    text(line)
                        .font(theme::CODE)
                        .color(theme::muted())
                        .w_full()
                        .wrap()
                })),
            Block::Mermaid(source) => diagram(&block_key, &source),
        });
    }
    prose
}

/// A mermaid fence drawn, or the fence as code with the reason it could not be read.
fn diagram(key: &str, source: &str) -> El {
    let drawing = match mermaid::parse(source) {
        Ok(diagram) => mermaid::draw(&diagram),
        Err(reason) => return preformatted(key, source, &reason),
    };
    if drawing.boxes.is_empty() {
        return preformatted(key, source, "the flowchart has no boxes to draw");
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
    surface.pt(8.0).motion(motion::SNAPPY)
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
        shape = shape.line(*from, *to, 1.2, LineCap::Round, theme::muted().alpha(0.5));
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let length = (dx * dx + dy * dy).sqrt().max(0.01);
        let (ux, uy) = (dx / length, dy / length);
        let back = [to[0] - ux * 6.0, to[1] - uy * 6.0];
        let left = [back[0] - uy * 3.0, back[1] + ux * 3.0];
        let right = [back[0] + uy * 3.0, back[1] - ux * 3.0];
        shape = shape.fill(vec![*to, left, right], theme::muted().alpha(0.5));
    }
    shape
}

fn preformatted(key: &str, source: &str, reason: &str) -> El {
    col()
        .key(key)
        .w_full()
        .gap(3.0)
        .pt(8.0)
        .py(10.0).px(14.0)
        .fill(theme::raised())
        .radius(8.0)
        .children(source.lines().map(|line| {
            text(line.to_string())
                .font(theme::CODE)
                .color(theme::muted())
                .w_full()
                .wrap()
        }))
        .child(
            text(format!("Shown as code: {reason}."))
                .key(format!("{key}-reason"))
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
                .wrap(),
        )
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
    fn bold_runs_code_runs_and_numbered_items_are_drawn_not_printed() {
        let (content, spans) = styled_line("**the catch-up.**");
        assert_eq!(content, "the catch-up.");
        assert_eq!(spans.len(), 1, "one bold run: {spans:?}");
        let (content, _) = styled_line("1. first step");
        assert_eq!(content, "1. first step", "the number stays as the prefix");
    }
}
