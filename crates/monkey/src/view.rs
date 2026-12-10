//! The window: chrome in an inverted L — a rail and one header — and the content beneath it.
//!
//! The rail lists the project's views, the header names the view and offers its one action, and
//! the page is the content: a list of issues, one issue, or the captain's thread. Elevation is
//! lightness; the only corners in the window are the composer's and the palette's.

use rune::tok::motion;
use rune::{Cx, El, ScrollSpec, Shape, canvas_with, col, el, row, spacer, text, text_input};

use crate::state::{CaptainView, EntryView, IssueView, Page, PlanView, State, Status, ThreadView};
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

/// The rail: the project, then its captains. A captain is a row; its threads are hidden
/// until it is expanded, and the thread on screen is the one marked.
fn rail(s: &State) -> El {
    let project = s.snapshot.project.as_ref();
    let name = project
        .map(|project| project.name.clone())
        .unwrap_or_else(|| "Monkey".to_string());
    let mut rail = col()
        .key("rail")
        .w(theme::RAIL_W)
        .h_full()
        .shrink()
        .pt(12.0)
        .px(8.0)
        .pb(10.0)
        .gap(1.0)
        .fill(theme::ground())
        .border_sides([0.0, 0.5, 0.0, 0.0], theme::line())
        .child(
            text(name)
                .key("project")
                .font(theme::LABEL)
                .color(theme::text())
                .px(8.0)
                .pt(4.0)
                .pb(10.0)
                .w_full()
                .truncate_middle(),
        );

    for captain in &s.snapshot.captains {
        rail = rail.child(captain_row(s, captain));
        if s.expanded.iter().any(|known| known == &captain.id) {
            for thread in &captain.threads {
                rail = rail.child(thread_row(s, thread));
            }
        }
    }
    rail.child(issues_row(s))
}

/// A captain: its name, and the caret that opens its threads.
fn captain_row(s: &State, captain: &CaptainView) -> El {
    let open = s.expanded.iter().any(|known| known == &captain.id);
    let id = captain.id.clone();
    row()
        .key(format!("captain-{}", captain.id))
        .w_full()
        .h(28.0)
        .shrink()
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .motion(motion::SNAPPY)
        .hover(theme::hover())
        .fill(theme::ground())
        .on_press(move |s: &mut State| s.toggle_captain(&id))
        .child(caret(open))
        .child(
            text(captain.name.clone())
                .key(format!("captain-{}-name", captain.id))
                .font(theme::LABEL)
                .color(if open { theme::text() } else { theme::muted() })
                .grow(1.0)
                .truncate_middle(),
        )
}

/// A thread under its captain: the first thing said on it, one line.
fn thread_row(s: &State, thread: &ThreadView) -> El {
    let active = s.page == Page::Thread && s.thread == thread.id;
    let id = thread.id.clone();
    let mut item = row()
        .key(format!("thread-{}", thread.id))
        .w_full()
        .h(26.0)
        .shrink()
        .pl(22.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .motion(motion::SNAPPY)
        .hover(theme::hover())
        .fill(if active { theme::selected() } else { theme::ground() })
        .on_press(move |s: &mut State| s.open_thread(&id));
    item = item.child(
        el()
            .key(format!("thread-{}-mark", thread.id))
            .w(2.0)
            .h(11.0)
            .fill(if active { theme::accent() } else { theme::clear() }),
    );
    item.child(
        text(thread.title.clone())
            .key(format!("thread-{}-label", thread.id))
            .font(theme::SMALL)
            .color(if active { theme::text() } else { theme::muted() })
            .grow(1.0)
            .truncate_middle(),
    )
}

/// The issues, which are the project's own and no captain's.
fn issues_row(s: &State) -> El {
    let active = s.page.is_issues();
    row()
        .key("nav-issues")
        .w_full()
        .h(28.0)
        .shrink()
        .mt(10.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .motion(motion::SNAPPY)
        .hover(theme::hover())
        .fill(if active { theme::selected() } else { theme::ground() })
        .on_press(|s: &mut State| s.goto_issues())
        .child(
            el()
                .key("nav-issues-mark")
                .w(2.0)
                .h(12.0)
                .fill(if active { theme::accent() } else { theme::clear() }),
        )
        .child(
            text("Issues")
                .key("nav-issues-label")
                .font(theme::LABEL)
                .color(if active { theme::text() } else { theme::muted() }),
        )
}

/// The caret beside a captain: closed points right, open points down.
fn caret(open: bool) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let points = if open {
            vec![[x - 3.0, y - 1.5], [x + 3.0, y - 1.5], [x, y + 2.0]]
        } else {
            vec![[x - 1.5, y - 3.0], [x + 2.0, y], [x - 1.5, y + 3.0]]
        };
        Shape::new().fill(points, theme::muted())
    })
    .key("caret")
    .w(10.0)
    .h(10.0)
    .shrink()
}

/// One header, the same height on every view: the view's name on the left, its one action on
/// the right.
fn header(s: &State) -> El {
    let title = match &s.page {
        Page::Issues | Page::Issue(_) => "Issues".to_string(),
        Page::Thread => s
            .shown_thread()
            .and_then(|thread| s.captain_of(&thread.id))
            .map(|captain| captain.name.clone())
            .unwrap_or_else(|| "Thread".to_string()),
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
        Page::Issues => issues(s),
        Page::Issue(id) => issue_page(s, id),
        Page::Thread => thread(s),
    }
}

/// The issue list: rows on shared columns, the whole row hot, under one header.
fn issues(s: &State) -> El {
    let mut body = col()
        .key("issues-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel());

    if s.snapshot.issues.is_empty() {
        body = body.child(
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
                    text("A captain files an issue when the work needs one, and it lands here.")
                        .key("issues-empty-hint")
                        .font(theme::SMALL)
                        .color(theme::muted()),
                ),
        );
    } else {
        let list = col()
            .key("issues-list")
            .w_full()
            .pb(8.0)
            .child(column_header())
            .children(s.snapshot.issues.iter().map(issue_row));
        body = body.child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .shrink()
                .min_h(0.0),
        );
    }

    body
}

/// The header over the list: the same three columns, on the cells' own x.
fn column_header() -> El {
    row()
        .key("issues-columns")
        .w_full()
        .h(28.0)
        .shrink()
        .px(theme::INSET)
        .gap(theme::ID_GAP)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .child(
            text("ID")
                .key("issues-column-id")
                .font(theme::SMALL)
                .color(theme::muted())
                .w(theme::ID_W),
        )
        .child(
            text("Title")
                .key("issues-column-title")
                .font(theme::SMALL)
                .color(theme::muted())
                .grow(1.0),
        )
        .child(
            text("Status")
                .key("issues-column-status")
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

/// One row: a short id, the title, the status at the right edge. No radius, no border.
fn issue_row(issue: &IssueView) -> El {
    let id = issue.id.clone();
    let done = issue.status == Status::Done;
    row()
        .key(format!("issue-row-{}", issue.id))
        .w_full()
        .h(theme::ROW_H)
        .shrink()
        .px(theme::INSET)
        .gap(theme::ID_GAP)
        .center_y()
        .motion(motion::SNAPPY)
        .hover(theme::raised())
        .on_press(move |s: &mut State| s.open_issue(&id))
        .child(
            text(issue.short_id())
                .key(format!("issue-id-{}", issue.id))
                .font(theme::SMALL)
                .color(theme::muted())
                .w(theme::ID_W),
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

    let mut status_property = col()
        .key("property-status")
        .w_full()
        .gap(6.0)
        .child(
            text("Status")
                .key("property-status-name")
                .font(theme::SMALL)
                .color(theme::muted()),
        )
        .child(
            row()
                .key("issue-status")
                .w_full()
                .h(28.0)
                .px(8.0)
                .radius(theme::RADIUS_CONTROL)
                .border(0.5, theme::line())
                .center_y()
                .motion(motion::SNAPPY)
                .hover(theme::hover())
                .on_press(|s: &mut State| s.toggle_status_menu())
                .child(
                    text(issue.status.label())
                        .key("issue-status-value")
                        .font(theme::BODY)
                        .color(theme::text()),
                ),
        );

    if s.status_menu {
        let id = issue.id.clone();
        status_property = status_property.child(
            col()
                .key("status-menu")
                .w_full()
                .gap(1.0)
                .children(
                    Status::ALL
                        .into_iter()
                        .filter(|status| *status != issue.status)
                        .map(move |status| {
                            let id = id.clone();
                            row()
                                .key(format!("status-{}", status.as_str()))
                                .w_full()
                                .h(28.0)
                                .radius(theme::RADIUS_CONTROL)
                                .center_y()
                                .motion(motion::SNAPPY)
                                .hover(theme::hover())
                                .on_press(move |s: &mut State| s.set_status(&id, status))
                                .child(
                                    text(status.label())
                                        .font(theme::BODY)
                                        .color(theme::muted()),
                                )
                        }),
                ),
        );
    }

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
        .child(status_property);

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
    let said = s
        .shown_thread()
        .map(|thread| thread.entries.as_slice())
        .unwrap_or_default();
    if said.is_empty() {
        entries = entries.child(
            text("Nothing said yet.")
                .key("empty")
                .font(theme::BODY)
                .color(theme::muted()),
        );
    }
    for entry in said {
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
        .h(24.0)
        .shrink()
        .px(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::accent())
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.submit())
        .child(
            text("Send")
                .key("send-label")
                .font(theme::SMALL)
                .color(theme::text()),
        );

    row()
        .key("composer")
        .w_full()
        .shrink()
        .px(theme::INSET)
        .pb(theme::INSET)
        .child(
            row()
                .key("composer-field")
                .w_full()
                .gap(8.0)
                .center_y()
                .pl(12.0)
                .pr(4.0)
                .py(4.0)
                .radius(theme::RADIUS_FIELD)
                .fill(theme::panel())
                .border(0.5, theme::line())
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
