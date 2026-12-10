//! The window: chrome in an inverted L — a rail and one header — and the content beneath it.
//!
//! The rail lists the project's views, the header names the view and offers its one action, and
//! the page is the content: a list of issues, one issue, or the captain's thread. Elevation is
//! lightness; the only corners in the window are the composer's and the palette's.

use rune::tok::motion;
use rune::{Cx, El, ScrollSpec, col, el, row, spacer, text, text_input};

use crate::state::{EntryView, IssueView, Page, PlanView, ProjectView, State, Status};
use crate::theme;

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let mut screen = row()
        .w_full()
        .h_full()
        .fill(theme::ground())
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            crate::shortcuts::handle(s, event)
        })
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
    if s.palette.is_some() {
        screen = screen.child(palette(s));
    }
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
        .on_press(move |s: &mut State| s.goto(page.clone()));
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
        Page::Issues | Page::Issue(_) => "Issues",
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
    if let Some(error) = &s.error {
        return text(error.clone())
            .key("header-error")
            .font(theme::SMALL)
            .color(theme::danger())
            .truncate_middle();
    }
    text("New issue")
        .key("new-issue")
        .font(theme::LABEL)
        .color(theme::muted())
        .px(8.0)
        .py(4.0)
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.start_issue())
}

/// The page: the content, on the panel.
fn page(s: &State) -> El {
    match &s.page {
        Page::Issues => issues(s),
        Page::Issue(id) => issue_page(s, id),
        Page::Thread => thread(s),
    }
}

/// The issue list: rows on shared columns, the whole row hot.
fn issues(s: &State) -> El {
    let mut body = col()
        .key("issues-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel());

    if s.composing.is_some() {
        body = body.child(compose_row(s));
    }

    if s.snapshot.issues.is_empty() {
        let mut empty = col()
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
            );
        if s.composing.is_none() {
            empty = empty
                .child(spacer().h(4.0).grow(0.0))
                .child(
                    text("New issue")
                        .key("new-issue-empty")
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .on_press_tx(|s: &mut State, tx: &mut rune::Tx| {
                            s.start_issue();
                            tx.focus_when_shown("issue-title", true);
                        }),
                );
        }
        body = body.child(empty);
    } else {
        let mut list = col().key("issues-list").w_full().pt(6.0).pb(8.0);
        for issue in &s.snapshot.issues {
            list = list.child(issue_row(issue));
        }
        body = body.child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .shrink()
                .min_h(0.0),
        );
    }

    body
}

/// The title field a new issue is typed into, above the list.
fn compose_row(s: &State) -> El {
    let Some(title) = &s.composing else {
        return col();
    };
    let field = text_input(title, theme::BODY)
        .key("issue-title")
        .label_static("New issue title")
        .single_line()
        .grow(1.0)
        .px(10.0)
        .py(8.0)
        .fill(theme::raised())
        .radius(theme::RADIUS_CONTROL)
        .on_edit_opt(|s: &mut State| s.composing.as_mut())
        .on_submit(|s: &mut State, _: &mut rune::Tx| s.create_issue());
    row()
        .key("issue-compose")
        .w_full()
        .px(theme::INSET)
        .py(10.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .child(field)
        .child(
            text("Enter to create, Escape to cancel")
                .key("issue-compose-hint")
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

/// One row: a muted id, the title, the status at the right edge. No radius, no border.
fn issue_row(issue: &IssueView) -> El {
    let id = issue.id.clone();
    let done = issue.status == Status::Done;
    row()
        .key(format!("issue-row-{}", issue.id))
        .w_full()
        .h(theme::ROW_H)
        .shrink()
        .px(theme::INSET)
        .gap(12.0)
        .center_y()
        .motion(motion::SNAPPY)
        .hover(theme::raised())
        .on_press(move |s: &mut State| s.open_issue(&id))
        .child(
            text(issue.short_id())
                .key(format!("issue-id-{}", issue.id))
                .font(theme::SMALL)
                .color(theme::muted())
                .w(72.0)
                .truncate_middle(),
        )
        .child(
            text(issue.title.clone())
                .key(format!("issue-title-{}", issue.id))
                .font(theme::BODY)
                .color(if done { theme::muted() } else { theme::text() })
                .grow(1.0)
                .truncate_middle(),
        )
        .child(
            text(issue.status.label())
                .key(format!("issue-status-{}", issue.id))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

/// One issue: a reading column, and its properties in the panel on the right.
fn issue_page(s: &State, id: &str) -> El {
    let Some(issue) = s.open() else {
        return col()
            .key("issue")
            .w_full()
            .grow(1.0)
            .fill(theme::panel())
            .px(theme::INSET)
            .pt(20.0)
            .child(
                text(format!("No issue {id} on this project."))
                    .key("issue-missing")
                    .font(theme::BODY)
                    .color(theme::muted()),
            );
    };

    let reading = col()
        .key("issue-body")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .px(theme::INSET)
        .py(20.0)
        .gap(14.0)
        .child(
            text(issue.title.clone())
                .key("issue-title")
                .font(theme::TITLE)
                .color(theme::text())
                .max_w(theme::MEASURE)
                .wrap(),
        )
        .child(match issue.body() {
            Some(body) => col()
                .key("issue-prose")
                .max_w(theme::MEASURE)
                .child(crate::parts::prose("issue-body-text", body)),
            None => text("No description yet.")
                .key("issue-body-empty")
                .font(theme::BODY)
                .color(theme::muted()),
        });

    let properties = col()
        .key("issue-properties")
        .w(theme::SIDE_W)
        .h_full()
        .shrink()
        .px(16.0)
        .py(20.0)
        .gap(18.0)
        .fill(theme::panel())
        .border_sides([0.0, 0.0, 0.0, 0.5], theme::line())
        .child(
            col()
                .key("property-status")
                .w_full()
                .gap(6.0)
                .child(
                    text("Status")
                        .key("property-status-name")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                )
                .children(Status::ALL.into_iter().map(|status| {
                    let id = issue.id.clone();
                    let chosen = status == issue.status;
                    row()
                        .key(format!("status-{}", status.as_str()))
                        .w_full()
                        .h(28.0)
                        .px(8.0)
                        .center_y()
                        .motion(motion::SNAPPY)
                        .hover(theme::raised())
                        .on_press(move |s: &mut State| s.set_status(&id, status))
                        .child(
                            text(status.label())
                                .font(theme::BODY)
                                .color(if chosen { theme::text() } else { theme::muted() }),
                        )
                })),
        )
        .child(
            col()
                .key("property-id")
                .w_full()
                .gap(6.0)
                .child(
                    text("Issue")
                        .key("property-id-name")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                )
                .child(
                    text(issue.id.clone())
                        .key("issue-full-id")
                        .font(theme::SMALL)
                        .color(theme::text()),
                ),
        );

    row()
        .key("issue")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .min_w(0.0)
                .child(
                    reading
                        .scroll(ScrollSpec { stick_bottom: false })
                        .shrink()
                        .min_h(0.0),
                ),
        )
        .child(properties)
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
            match part {
                crate::state::PartView::Text(line) => text(line.clone())
                    .key(key)
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .truncate_middle(),
                other => crate::parts::draw(other, &key),
            }
        } else {
            crate::parts::draw(part, &key)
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

/// The command palette: the only other rounded surface, floating over the window.
fn palette(s: &State) -> El {
    let Some(palette) = &s.palette else {
        return col();
    };
    let items = palette.items();
    let mut card = col()
        .key("palette")
        .w(520.0)
        .h_fit()
        .shrink()
        .padding(6.0)
        .gap(2.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::panel())
        .border(0.5, theme::line())
        .child(
            text_input(&palette.query, theme::BODY)
                .key("palette-query")
                .label_static("Command palette")
                .single_line()
                .autofocus()
                .w_full()
                .px(10.0)
                .py(8.0)
                .fill(theme::raised())
                .radius(theme::RADIUS_CONTROL)
                .on_edit_opt(|s: &mut State| s.palette.as_mut().map(|palette| &mut palette.query)),
        );

    if items.is_empty() {
        card = card.child(
            text("No command like that.")
                .key("palette-empty")
                .font(theme::SMALL)
                .color(theme::muted())
                .px(10.0)
                .py(8.0),
        );
    }
    for (index, action) in items.iter().enumerate() {
        let selected = index == palette.selected.min(items.len() - 1);
        card = card.child(
            row()
                .key(format!("palette-item-{index}"))
                .w_full()
                .h(32.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(if selected { theme::raised() } else { theme::panel() })
                .on_press(move |s: &mut State| {
                    if let Some(palette) = &mut s.palette {
                        palette.selected = index;
                    }
                    s.run_palette();
                })
                .child(
                    el()
                        .key("palette-item-mark")
                        .w(2.0)
                        .h(12.0)
                        .fill(if selected { theme::accent() } else { theme::panel() }),
                )
                .child(
                    text(action.label())
                        .key(format!("palette-item-{index}-label"))
                        .font(theme::BODY)
                        .color(theme::text())
                        .grow(1.0),
                )
                .child(
                    text(if selected { "Enter" } else { "" })
                        .key("palette-item-hint")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                ),
        );
    }

    row()
        .key("palette-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pt(84.0)
        .justify_center()
        .fill(theme::ground().alpha(0.6))
        .modal(true, |s: &mut State| s.close_palette())
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            crate::shortcuts::palette(s, event, tx)
        })
        .child(card)
}
