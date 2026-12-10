//! The window: chrome in an inverted L — a rail and one header — and the content beneath it.
//!
//! The rail lists the project's views, the header names the view and offers its one action, and
//! the page is the content: a list of issues, one issue, or the captain's thread. Elevation is
//! lightness; the only corners in the window are the composer's and the palette's.

use rune::tok::motion;
use rune::{Cx, El, ScrollSpec, col, el, row, spacer, text, text_input};

use crate::state::{EntryView, Page, PartView, PlanView, ProjectView, State};
use crate::theme;

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let mut screen = row()
        .w_full()
        .h_full()
        .fill(theme::ground())
        .child(rail(s));
    screen = screen
        .child(
            col()
                .key("main")
                .grow(1.0)
                .shrink()
                .h_full()
                .min_h(0.0)
                .min_w(0.0)
                .fill(theme::ground())
                .child(header(s))
                .child(page(s)),
        );
    screen
}

/// The rail: the project, then its two views. Dimmer than the page, no pills, no bars except
/// the one mark beside the view that is open.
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
        .pt(10.0)
        .px(8.0)
        .pb(10.0)
        .gap(1.0)
        .fill(theme::ground())
        .border_sides([0.0, 0.5, 0.0, 0.0], theme::line())
        .child(
            text(name)
                .key("project")
                .font(theme::LABEL)
                .color(theme::muted())
                .px(8.0)
                .py(6.0)
                .w_full()
                .truncate_middle(),
        )
        .child(
            text(root)
                .key("root")
                .font(theme::SMALL)
                .color(theme::muted().alpha(0.7))
                .px(8.0)
                .pb(12.0)
                .w_full()
                .truncate_middle(),
        );

    rail = rail.child(view_item(s, "issues", "Issues", Page::Issues));
    rail.child(view_item(s, "thread", "Thread", Page::Thread))
}

fn view_item(s: &State, key: &str, label: &str, page: Page) -> El {
    let active = match page {
        Page::Thread => s.page == Page::Thread,
        _ => s.page.is_issues(),
    };
    let mut item = row()
        .key(format!("nav-{key}"))
        .w_full()
        .h(28.0)
        .px(4.0)
        .gap(8.0)
        .center_y()
        .motion(motion::SNAPPY)
        .hover(theme::raised())
        .fill(if active { theme::raised() } else { theme::ground() })
        .on_press(move |s: &mut State| s.goto(page));
    item = item.child(
        el()
            .key(format!("nav-{key}-mark"))
            .w(2.0)
            .h(12.0)
            .fill(if active { theme::raised() } else { theme::ground() }),
    );
    item.child(
        text(label)
            .key(format!("nav-{key}-label"))
            .font(theme::LABEL)
            .color(if active { theme::text() } else { theme::muted() }),
    )
}

fn first_root(project: &ProjectView) -> Option<String> {
    project.roots.first().cloned()
}

/// One header, the same height on every view: the view's name on the left, its one action on
/// the right.
fn header(s: &State) -> El {
    let title = match &s.page {
        Page::Issues => "Issues",
        Page::Thread => "Thread",
    };
    row()
        .key("page-header")
        .w_full()
        .shrink()
        .h(theme::HEADER_H)
        .px(theme::INSET)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .child(
            text(title)
                .key("page-title")
                .font(theme::LABEL)
                .color(theme::text()),
        )
        .child(spacer())
        .child(header_action(s))
}

fn header_action(s: &State) -> El {
    match &s.error {
        Some(error) => text(error.clone())
            .key("header-error")
            .font(theme::SMALL)
            .color(theme::danger())
            .truncate_middle(),
        None => text("")
            .key("header-quiet")
            .font(theme::SMALL)
            .color(theme::muted()),
    }
}

/// The page: the content, on the panel.
fn page(s: &State) -> El {
    match &s.page {
        Page::Thread => thread(s),
        Page::Issues => issues(s),
    }
}

/// The issue list. Until the issue store lands it says, truthfully, that there are none yet.
fn issues(_: &State) -> El {
    col()
        .key("issues")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(
            col()
                .key("issues-empty")
                .w_full()
                .grow(1.0)
                .px(theme::INSET)
                .pt(20.0)
                .gap(6.0)
                .child(
                    text("No issues yet.")
                        .key("issues-empty-title")
                        .font(theme::BODY)
                        .color(theme::text()),
                )
                .child(
                    text("An issue is this project's own: a title, a body and a status.")
                        .key("issues-empty-hint")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                ),
        )
}

/// The captain's thread: the content, a plan beside it when one is stored, the composer under it.
fn thread(s: &State) -> El {
    let content = col()
        .key("thread-column")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .fill(theme::panel())
        .child(transcript(s))
        .child(composer(s));

    let mut page = row()
        .key("thread")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(content);
    if let Some(plan) = &s.snapshot.plan {
        page = page.child(plan_panel(plan));
    }
    page
}

fn transcript(s: &State) -> El {
    let mut entries = col().key("entries").w_full().gap(16.0);
    if s.snapshot.entries.is_empty() {
        entries = entries.child(
            text("The captain is here. Enter sends.")
                .key("empty")
                .font(theme::BODY)
                .color(theme::muted()),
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
                .px(theme::INSET)
                .pt(20.0)
                .pb(8.0)
                .scroll(ScrollSpec::stick_bottom())
                .shrink()
                .min_h(0.0),
        )
}

/// One entry: its text, and nothing around it. A routine is one muted line.
fn entry_block(entry: &EntryView) -> El {
    let routine = entry.role == "routine";
    let mut block = col().key(format!("entry-{}", entry.id)).w_full().gap(8.0);
    for (index, part) in entry.parts.iter().enumerate() {
        let key = format!("part-{}-{index}", entry.id);
        block = block.child(if routine {
            text(part.text().unwrap_or_default().to_string())
                .key(key)
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .truncate_middle()
        } else {
            match part {
                PartView::Text(prose) => text(prose.clone())
                    .key(key)
                    .font(theme::BODY)
                    .color(theme::text())
                    .w_full()
                    .wrap(),
                PartView::Report { .. } => col()
                    .key(format!("{key}-block"))
                    .w_full()
                    .gap(4.0)
                    .child(
                        text(part.label().unwrap_or_default())
                            .key(format!("{key}-label"))
                            .font(theme::SMALL)
                            .color(theme::muted()),
                    )
                    .child(
                        text(part.text().unwrap_or_default().to_string())
                            .key(key)
                            .font(theme::BODY)
                            .color(theme::text())
                            .w_full()
                            .wrap(),
                    ),
                other => text(other.label().unwrap_or_default())
                    .key(key)
                    .font(theme::SMALL)
                    .color(theme::muted()),
            }
        });
    }
    block
}

/// A stored plan: the same panel an issue's properties use, on the same edge.
fn plan_panel(plan: &PlanView) -> El {
    let mut plan_lines = crate::markdown::lines(&plan.markdown);
    if matches!(plan_lines.first(), Some((crate::markdown::LineKind::Heading, heading)) if heading == &plan.title) {
        plan_lines.remove(0);
    }
    let mut lines = col().key("plan-lines").w_full().gap(6.0);
    for (index, (kind, line)) in plan_lines.into_iter().enumerate() {
        let key = format!("plan-line-{index}");
        lines = lines.child(match kind {
            crate::markdown::LineKind::Heading => text(line)
                .key(key)
                .font(theme::HEADING)
                .color(theme::text())
                .w_full()
                .wrap(),
            crate::markdown::LineKind::Subheading => text(line)
                .key(key)
                .font(theme::LABEL)
                .color(theme::text())
                .w_full()
                .wrap(),
            crate::markdown::LineKind::Bullet => text(format!("• {line}"))
                .key(key)
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
            crate::markdown::LineKind::Code => text(line)
                .key(key)
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
            crate::markdown::LineKind::Body => text(line)
                .key(key)
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        });
    }

    col()
        .key("plan")
        .w(theme::SIDE_W)
        .h_full()
        .shrink()
        .px(16.0)
        .py(20.0)
        .gap(12.0)
        .fill(theme::panel())
        .border_sides([0.0, 0.0, 0.0, 0.5], theme::line())
        .child(
            col()
                .key("plan-title-block")
                .w_full()
                .gap(6.0)
                .child(
                    text("Plan")
                        .key("plan-gate")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                )
                .child(
                    text(plan.title.clone())
                        .key("plan-title")
                        .font(theme::HEADING)
                        .color(theme::text())
                        .w_full()
                        .wrap(),
                ),
        )
        .child(
            lines
                .scroll(ScrollSpec { stick_bottom: false })
                .shrink()
                .min_h(0.0),
        )
}

/// The composer: a field on the raised step, with the send control inside its right edge.
fn composer(s: &State) -> El {
    let field = text_input(&s.draft, theme::BODY)
        .key("draft")
        .label_static("Message the captain")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .on_edit(|s: &mut State| &mut s.draft)
        .on_submit(|s: &mut State, _: &mut rune::Tx| s.submit());

    let send = row()
        .key("send")
        .h(28.0)
        .shrink()
        .px(12.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::accent())
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.submit())
        .child(
            text("Send")
                .key("send-label")
                .font(theme::LABEL)
                .color(theme::text()),
        );

    row()
        .key("composer")
        .w_full()
        .shrink()
        .px(theme::INSET)
        .pb(theme::INSET)
        .pt(4.0)
        .child(
            row()
                .key("composer-field")
                .w_full()
                .gap(8.0)
                .center_y()
                .padding(12.0)
                .radius(theme::RADIUS_FIELD)
                .fill(theme::raised())
                .child(field)
                .child(send),
        )
}
