//! The window: a rail with the project, the issues and the thread, a dense page beside it.
//!
//! There is no account, no cloud and no upgrade here, and no half-screen left empty: every page
//! fills the surface it is given.

use rune::tok::motion;
use rune::{Cx, El, ScrollSpec, col, row, text, text_input};

use crate::state::{EntryView, Page, PartView, PlanView, ProjectView, State};
use crate::theme;

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let mut screen = row().w_full().h_full().fill(theme::bg()).child(rail(s));
    screen = screen.child(content(s));
    screen
}

fn rail(s: &State) -> El {
    let project = s.snapshot.project.as_ref();
    let name = project
        .map(|project| project.name.clone())
        .unwrap_or_else(|| "Monkey".to_string());
    let root = project.and_then(first_root).unwrap_or_default();

    let mut rail = col()
        .key("rail")
        .w(theme::RAIL_W)
        .h_full()
        .shrink()
        .pt(12.0)
        .px(8.0)
        .pb(10.0)
        .gap(1.0)
        .fill(theme::rail())
        .child(
            text(name)
                .key("project")
                .font(theme::STRONG)
                .color(theme::text())
                .px(8.0)
                .pb(1.0)
                .w_full()
                .truncate_middle(),
        )
        .child(
            text(root)
                .key("root")
                .font(theme::SMALL)
                .color(theme::muted())
                .px(8.0)
                .pb(14.0)
                .w_full()
                .truncate_middle(),
        );

    rail = rail.child(
        row()
            .key("rail-rule")
            .w_full()
            .h(0.5)
            .pb(6.0)
            .border_sides([0.5, 0.0, 0.0, 0.0], theme::line()),
    );
    rail = rail.child(nav(s, "issues", "Issues", Page::Issues));
    rail.child(nav(s, "thread", "Thread", Page::Thread))
}

fn nav(s: &State, key: &str, label: &str, page: Page) -> El {
    let active = s.page == page;
    let item = row()
        .key(format!("nav-{key}"))
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS)
        .fill(if active { theme::surface() } else { theme::rail() })
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut State| s.goto(page))
        .child(
            text(label)
                .key(format!("nav-{key}-label"))
                .font(if active { theme::STRONG } else { theme::LABEL })
                .color(if active { theme::text() } else { theme::muted() }),
        );
    item
}

fn first_root(project: &ProjectView) -> Option<String> {
    project.roots.first().cloned()
}

fn content(s: &State) -> El {
    let mut main = col()
        .key("main")
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .fill(theme::bg());
    if let Some(error) = &s.error {
        main = main.child(error_bar(error));
    }
    main = main.child(match s.page {
        Page::Issues => issues(s),
        Page::Thread => thread(s),
    });
    main
}

fn error_bar(error: &str) -> El {
    row()
        .key("error")
        .w_full()
        .px(16.0)
        .py(9.0)
        .gap(8.0)
        .center_y()
        .fill(theme::danger().alpha(0.12))
        .border_sides([0.0, 0.0, 0.0, 2.0], theme::danger().alpha(0.6))
        .child(
            text(error.to_string())
                .key("error-text")
                .font(theme::LABEL)
                .color(theme::danger())
                .grow(1.0)
                .wrap(),
        )
}

fn page_header(title: &str, hint: Option<String>) -> El {
    let mut header = row()
        .key("page-header")
        .w_full()
        .shrink()
        .h(44.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .child(
            text(title.to_string())
                .key("page-title")
                .font(theme::STRONG)
                .color(theme::text()),
        );
    if let Some(hint) = hint {
        header = header.child(
            text(hint)
                .key("page-hint")
                .font(theme::SMALL)
                .color(theme::muted()),
        );
    }
    header
}

fn issues(s: &State) -> El {
    let _ = s;
    col()
        .key("issues")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(page_header("Issues", None))
        .child(
            col()
                .key("issues-empty")
                .w_full()
                .grow(1.0)
                .padding(16.0)
                .gap(4.0)
                .child(
                    text("No issues yet.")
                        .key("issues-empty-title")
                        .font(theme::BODY)
                        .color(theme::text()),
                )
                .child(
                    text("An issue is this project's own: a title, a body and a status.")
                        .key("issues-empty-hint")
                        .font(theme::LABEL)
                        .color(theme::muted()),
                ),
        )
}

fn thread(s: &State) -> El {
    let mut page = col()
        .key("thread")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(page_header("Thread", Some(thread_hint(s))));
    page = page.child(
        row()
            .key("thread-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(transcript(s))
            .children(s.snapshot.plan.as_ref().map(|plan| plan_panel(plan))),
    );
    page.child(composer(s))
}

fn thread_hint(s: &State) -> String {
    match s.snapshot.entries.len() {
        0 => "nothing said yet".to_string(),
        1 => "1 entry".to_string(),
        n => format!("{n} entries"),
    }
}

fn transcript(s: &State) -> El {
    let mut entries = col().key("entries").w_full().gap(2.0);
    if s.snapshot.entries.is_empty() {
        entries = entries.child(
            text("The captain is here. Enter sends.")
                .key("empty")
                .font(theme::BODY)
                .color(theme::muted())
                .py(10.0),
        );
    }
    for entry in &s.snapshot.entries {
        entries = entries.child(entry_block(entry));
    }
    col()
        .key("transcript")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .child(
            entries
                .px(20.0)
                .py(14.0)
                .scroll(ScrollSpec::stick_bottom())
                .shrink()
                .min_h(0.0),
        )
}

fn entry_block(entry: &EntryView) -> El {
    let (speaker, ink) = match entry.role.as_str() {
        "person" => ("You", theme::text()),
        "captain" => ("Captain", theme::muted()),
        "routine" => ("Routine", theme::muted()),
        _ => ("monkeyd", theme::muted()),
    };
    let mut block = col()
        .key(format!("entry-{}", entry.id))
        .w_full()
        .gap(3.0)
        .py(10.0)
        .child(
            text(speaker)
                .key(format!("entry-{}-role", entry.id))
                .font(theme::SMALL)
                .color(ink),
        );

    for (index, part) in entry.parts.iter().enumerate() {
        let key = format!("part-{}-{index}", entry.id);
        match part {
            PartView::Text(prose) => {
                block = block.child(
                    text(prose.clone())
                        .key(key)
                        .font(theme::BODY)
                        .color(theme::text())
                        .w_full()
                        .wrap(),
                );
            }
            PartView::Report { .. } => {
                block = block.child(
                    text(part.label().unwrap_or_default())
                        .key(format!("{key}-label"))
                        .font(theme::SMALL.mono())
                        .color(theme::muted()),
                );
                block = block.child(
                    text(part.text().unwrap_or_default().to_string())
                        .key(key)
                        .font(theme::BODY)
                        .color(theme::text())
                        .w_full()
                        .wrap(),
                );
            }
            PartView::Table { .. } | PartView::Graph { .. } => {
                block = block.child(
                    text(part.label().unwrap_or_default())
                        .key(key)
                        .font(theme::SMALL.mono())
                        .color(theme::muted()),
                );
            }
        }
    }
    block
}

fn plan_panel(plan: &PlanView) -> El {
    let panel = col()
        .key("plan")
        .w(320.0)
        .shrink()
        .min_h(0.0)
        .px(16.0)
        .py(14.0)
        .gap(6.0)
        .border_sides([0.0, 0.0, 0.0, 0.5], theme::line())
        .child(
            text(format!("Plan · {}", plan.gate))
                .key("plan-gate")
                .font(theme::SMALL)
                .color(theme::muted()),
        )
        .child(
            text(plan.title.clone())
                .key("plan-title")
                .font(theme::STRONG)
                .color(theme::text())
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
            LineKind::Heading => text(line)
                .key(key)
                .font(theme::STRONG)
                .color(theme::text())
                .w_full()
                .wrap(),
            LineKind::Subheading => text(line)
                .key(key)
                .font(theme::LABEL)
                .color(theme::text())
                .w_full()
                .wrap(),
            LineKind::Bullet => text(format!("• {line}"))
                .key(key)
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap(),
            LineKind::Code => text(line)
                .key(key)
                .font(theme::SMALL.mono())
                .color(theme::muted())
                .w_full()
                .wrap(),
            LineKind::Body => text(line)
                .key(key)
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap(),
        });
    }
    panel.child(
        lines
            .scroll(ScrollSpec { stick_bottom: false })
            .shrink()
            .min_h(0.0),
    )
}

fn composer(s: &State) -> El {
    let field = text_input(&s.draft, theme::BODY)
        .key("draft")
        .label_static("Message the captain")
        .single_line()
        .w_full()
        .padding(9.0)
        .radius(theme::RADIUS)
        .fill(theme::surface())
        .border(1.0, theme::line())
        .on_edit(|s: &mut State| &mut s.draft)
        .on_submit(|s: &mut State, _: &mut rune::Tx| s.submit());

    let send = text("Send")
        .key("send")
        .font(theme::LABEL)
        .color(theme::accent())
        .px(10.0)
        .py(6.0)
        .radius(theme::RADIUS)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.submit());

    row()
        .key("composer")
        .w_full()
        .shrink()
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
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
