//! The window: the project, its transcript, the stored plan, and a box that sends.

use rune::tok::{self, motion, radius, type_};
use rune::{Color, Cx, El, ScrollSpec, col, row, text, text_input};

use crate::state::{EntryView, PartView, ProjectView, State};

/// Markup the window shows in red: an error the daemon reported.
fn danger() -> Color {
    rune::oklch(0.62, 0.19, 25.0)
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let mut screen = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(14.0)
        .fill(t.bg);

    screen = screen.child(header(s, t));
    if let Some(error) = &s.error {
        screen = screen.child(
            row()
                .key("error")
                .w_full()
                .padding(10.0)
                .radius(radius::SM)
                .fill(danger().alpha(0.14))
                .child(text(error.clone()).font(type_::LABEL).color(danger()).w_full()),
        );
    }

    let mut body = row().w_full().grow(1.0).min_h(0.0).gap(16.0);
    body = body.child(transcript(s, t));
    if let Some(plan) = &s.snapshot.plan {
        body = body.child(plan_panel(plan, t));
    }
    screen = screen.child(body);
    screen.child(composer(s, t))
}

fn header(s: &State, t: tok::Theme) -> El {
    let name = s
        .snapshot
        .project
        .as_ref()
        .map(|project| project.name.clone())
        .unwrap_or_else(|| "Monkey".to_string());
    let root = s
        .snapshot
        .project
        .as_ref()
        .and_then(first_root)
        .unwrap_or_default();
    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(text(name).key("project").font(type_::TITLE).color(t.text))
        .child(
            text(root)
                .key("root")
                .font(type_::LABEL)
                .color(t.text_secondary)
                .truncate_middle(),
        )
}

fn first_root(project: &ProjectView) -> Option<String> {
    project.roots.first().cloned()
}

fn transcript(s: &State, t: tok::Theme) -> El {
    let mut entries = col().key("entries").w_full().gap(8.0);
    if s.snapshot.entries.is_empty() {
        entries = entries.child(
            text("No messages yet.")
                .key("empty")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    }
    for entry in &s.snapshot.entries {
        entries = entries.child(entry_card(entry, t));
    }
    col()
        .key("transcript")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(
            entries
                .scroll(ScrollSpec::stick_bottom())
                .shrink()
                .min_h(0.0),
        )
}

fn entry_card(entry: &EntryView, t: tok::Theme) -> El {
    let (speaker, ink) = match entry.role.as_str() {
        "person" => ("you", t.text),
        "captain" => ("captain", tok::accent(0, true)),
        "routine" => ("routine", t.text_secondary),
        _ => ("monkeyd", t.text_secondary),
    };
    let mut card = col()
        .key(format!("entry-{}", entry.id))
        .w_full()
        .gap(3.0)
        .padding(10.0)
        .radius(radius::SM)
        .fill(t.card)
        .child(text(speaker).font(type_::SECTION).color(ink));

    for (index, part) in entry.parts.iter().enumerate() {
        let key = format!("part-{}-{index}", entry.id);
        match part {
            PartView::Text(prose) => {
                card = card.child(
                    text(prose.clone())
                        .key(key)
                        .font(type_::BODY)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                );
            }
            PartView::Report { .. } => {
                card = card.child(
                    text(part.label().unwrap_or_default())
                        .key(format!("{key}-label"))
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                );
                card = card.child(
                    text(part.text().unwrap_or_default().to_string())
                        .key(key)
                        .font(type_::BODY)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                );
            }
            PartView::Table { .. } | PartView::Graph { .. } => {
                card = card.child(
                    text(part.label().unwrap_or_default())
                        .key(key)
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                );
            }
        }
    }
    card
}

fn plan_panel(plan: &crate::state::PlanView, t: tok::Theme) -> El {
    let panel = col()
        .key("plan")
        .w(320.0)
        .shrink()
        .min_h(0.0)
        .padding(12.0)
        .gap(6.0)
        .radius(radius::LG)
        .fill(t.card)
        .child(
            text(format!("Plan · {}", plan.gate))
                .key("plan-gate")
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
        .child(
            text(plan.title.clone())
                .key("plan-title")
                .font(type_::TITLE)
                .color(t.text)
                .w_full()
                .wrap(),
        );

    let mut lines = col().key("plan-lines").w_full().gap(4.0);
    let mut plan_lines = plan_lines(&plan.markdown);
    if matches!(plan_lines.first(), Some((LineKind::Heading, heading)) if heading == &plan.title) {
        plan_lines.remove(0);
    }
    for (index, (kind, line)) in plan_lines.into_iter().enumerate() {
        let key = format!("plan-line-{index}");
        lines = lines.child(match kind {
            LineKind::Heading => text(line).key(key).font(type_::TITLE).color(t.text).w_full().wrap(),
            LineKind::Subheading => text(line)
                .key(key)
                .font(type_::SECTION)
                .color(t.text)
                .w_full()
                .wrap(),
            LineKind::Bullet => text(format!("• {line}"))
                .key(key)
                .font(type_::BODY)
                .color(t.text)
                .w_full()
                .wrap(),
            LineKind::Code => text(line)
                .key(key)
                .font(type_::BODY.mono())
                .color(t.text_secondary)
                .w_full()
                .wrap(),
            LineKind::Body => text(line).key(key).font(type_::BODY).color(t.text).w_full().wrap(),
        });
    }
    panel.child(
        lines
            .scroll(ScrollSpec { stick_bottom: false })
            .shrink()
            .min_h(0.0),
    )
}

fn composer(s: &State, t: tok::Theme) -> El {
    let field = text_input(&s.draft, type_::BODY)
        .key("draft")
        .single_line()
        .w_full()
        .padding(10.0)
        .radius(radius::SM)
        .fill(t.card)
        .on_edit(|s: &mut State| &mut s.draft)
        .on_submit(|s: &mut State, _: &mut rune::Tx| s.submit());

    let send = text("Send")
        .key("send")
        .font(type_::LABEL)
        .color(tok::accent(0, true))
        .padding(10.0)
        .radius(radius::SM)
        .fill(t.card)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.submit());

    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(field.grow(1.0))
        .child(send)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Heading,
    Subheading,
    Bullet,
    Code,
    Body,
}

/// Just enough markdown for a plan: headings, bullets and fenced code.
pub fn plan_lines(markdown: &str) -> Vec<(LineKind, String)> {
    let mut out = Vec::new();
    let mut fenced = false;
    for raw in markdown.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            out.push((LineKind::Code, line.to_string()));
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(heading) = trimmed.strip_prefix("# ") {
            out.push((LineKind::Heading, heading.to_string()));
        } else if let Some(heading) = trimmed.strip_prefix("## ") {
            out.push((LineKind::Subheading, heading.to_string()));
        } else if let Some(bullet) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            out.push((LineKind::Bullet, bullet.to_string()));
        } else if trimmed.is_empty() {
            continue;
        } else {
            out.push((LineKind::Body, trimmed.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_headings_bullets_and_code_become_lines() {
        let lines = plan_lines("# Plan\n\nA sentence.\n- one\n```\ncode\n```\n## Later\n");
        assert_eq!(
            lines,
            vec![
                (LineKind::Heading, "Plan".to_string()),
                (LineKind::Body, "A sentence.".to_string()),
                (LineKind::Bullet, "one".to_string()),
                (LineKind::Code, "code".to_string()),
                (LineKind::Subheading, "Later".to_string()),
            ]
        );
    }
}
