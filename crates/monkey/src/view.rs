//! The window: chrome in an inverted L — a rail and one header — and the content beneath it.
//!
//! The rail lists the project's views, the header names the view and offers its one action, and
//! the page is the content: a list of issues, one issue, or the captain's thread. Elevation is
//! lightness; the only corners in the window are the composer's and the palette's.

use rune::tok::motion;
use rune::{Cx, El, ScrollSpec, Shape, canvas_with, col, el, row, spacer, text, text_input};

use crate::state::{CaptainView, EntryView, IssueView, Page, PlanView, State, Status};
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
                .child(col().key("error-slot").w_full().shrink().children(error_strip(s)))
                .child(page(s)),
        );
    if s.palette.is_some() {
        screen = screen.child(palette(s));
    }
    screen
}

/// The rail: the project, then its captains. A caret marks a captain that has work; opening it
/// shows the issues it filed, never a thread.
fn rail(s: &State) -> El {
    let project = s.snapshot.project.as_ref();
    let name = project
        .map(|project| project.name.clone())
        .unwrap_or_else(|| "Monkey".to_string());
    let mut rows = col()
        .key("rail-rows")
        .w_full()
        .px(8.0)
        .pb(10.0)
        .gap(1.0);
    for captain in &s.snapshot.captains {
        rows = rows.child(captain_row(s, captain));
        if s.expanded.iter().any(|known| known == &captain.id) {
            for issue in s.issues_of(&captain.id) {
                rows = rows.child(issue_row(s, issue));
            }
        }
    }

    col()
        .key("rail")
        .w(theme::RAIL_W)
        .h_full()
        .shrink()
        .pt(12.0)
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
        )
        .child(
            col()
                .key("rail-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
}

/// A captain: its name, and the caret that opens the issues it filed. Pressing the name opens
/// the conversation with it.
fn captain_row(s: &State, captain: &CaptainView) -> El {
    let active = s.page == Page::Thread && s.shown_captain().is_some_and(|shown| shown.id == captain.id);
    let open = s.expanded.iter().any(|known| known == &captain.id);
    let has_work = s.issues_of(&captain.id).next().is_some();
    let id = captain.id.clone();
    let caret_id = captain.id.clone();
    let mut item = row()
        .key(format!("captain-{}", captain.id))
        .w_full()
        .h(28.0)
        .shrink_by(0.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .motion(motion::SNAPPY)
        .hover(theme::hover())
        .fill(if active { theme::selected() } else { theme::ground() })
        .on_press(move |s: &mut State| s.open_captain(&id));
    item = item.child(el().w(10.0).h(10.0).shrink());
    if has_work {
        item = item.child(
            caret(open)
                .key(format!("captain-{}-caret", captain.id))
                .on_press(move |s: &mut State| s.toggle_captain(&caret_id)),
        );
    }
    item = item.child(
        text(captain.name.clone())
            .key(format!("captain-{}-name", captain.id))
            .font(theme::LABEL)
            .color(if active { theme::text() } else { theme::muted() })
            .grow(1.0)
            .truncate_middle(),
    );
    if active {
        item = item.child(
            el()
                .key(format!("captain-{}-mark", captain.id))
                .absolute(0.0, 8.0)
                .size(2.0, 12.0)
                .fill(theme::accent()),
        );
    }
    item
}

/// One issue a captain filed, under its captain: its title, one line.
fn issue_row(s: &State, issue: &IssueView) -> El {
    let active = s.page == Page::Issue(issue.id.clone());
    let id = issue.id.clone();
    let mut item = row()
        .key(format!("issue-{}", issue.id))
        .w_full()
        .h(26.0)
        .shrink_by(0.0)
        .pl(16.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .motion(motion::SNAPPY)
        .hover(theme::hover())
        .fill(if active { theme::selected() } else { theme::ground() })
        .on_press(move |s: &mut State| s.open_issue(&id))
        .child(status_glyph(issue))
        .child(
            text(issue.title.clone())
                .key(format!("issue-{}-title", issue.id))
                .font(theme::SMALL)
                .color(if active { theme::text() } else { theme::muted() })
                .grow(1.0)
                .truncate_middle(),
        );
    if active {
        item = item.child(
            el()
                .key(format!("issue-{}-mark", issue.id))
                .absolute(0.0, 7.0)
                .size(2.0, 12.0)
                .fill(theme::accent()),
        );
    }
    item
}

/// The caret beside a captain: closed points right, open points down. Its drawn glyph is 10pt,
/// its box 20, and the extra ten points are the invisible part of the target: a tap a few points
/// off the glyph opens the filings instead of leaving the captain.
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
    .w(20.0)
    .h(20.0)
    .absolute(3.0, 4.0)
}

/// A filing's state, at the left of its title: a ring for a todo, that ring half-filled while it
/// is in progress, a solid disc when it is done. Muted ink, nothing else.
fn status_glyph(issue: &IssueView) -> El {
    let status = issue.status;
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let radius = width.min(height) * 0.5 - 0.6;
        let ink = theme::muted();
        match status {
            Status::Todo => Shape::new().fill(ring(x, y, radius, 1.2), ink),
            Status::InProgress => {
                let mut half = vec![[x, y]];
                for step in 0..=12 {
                    let angle =
                        -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * step as f32 / 12.0;
                    half.push([x + radius * angle.cos(), y + radius * angle.sin()]);
                }
                Shape::new().fill(ring(x, y, radius, 1.2), ink).fill(half, ink)
            }
            Status::Done => Shape::new().fill(disc(x, y, radius), ink),
        }
    })
    .key(format!("issue-{}-status", issue.id))
    .w(10.0)
    .h(10.0)
    .shrink()
}

fn disc(x: f32, y: f32, radius: f32) -> Vec<[f32; 2]> {
    (0..24)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / 24.0;
            [x + radius * angle.cos(), y + radius * angle.sin()]
        })
        .collect()
}

/// A circle's outline as one filled band: the outer edge forward and the inner edge back.
fn ring(x: f32, y: f32, radius: f32, width: f32) -> Vec<[f32; 2]> {
    let mut points = disc(x, y, radius);
    points.extend(disc(x, y, radius - width).into_iter().rev());
    points
}

/// One header, the same height on every view: the view's name on the left, its one action on
/// the right.
fn header(s: &State) -> El {
    let title = match &s.page {
        Page::Home => s
            .snapshot
            .project
            .as_ref()
            .map(|project| project.name.clone()),
        Page::Issue(id) => s
            .snapshot
            .issues
            .iter()
            .find(|issue| &issue.id == id)
            .and_then(|issue| {
                s.snapshot
                    .captains
                    .iter()
                    .find(|captain| captain.id == issue.captain)
            })
            .map(|captain| captain.name.clone()),
        Page::Thread => s.shown_captain().map(|captain| captain.name.clone()),
    }
    .unwrap_or_else(|| "Monkey".to_string());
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
                .color(theme::text())
                .shrink()
                .truncate_middle(),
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
            .pl(theme::INSET)
            .max_w(360.0)
            .truncate_middle(),
        None => text("")
            .key("header-quiet")
            .font(theme::SMALL)
            .color(theme::muted()),
    }
}

/// A daemon error, in full, under the header: it wraps instead of running across the window, and
/// it can be dismissed. When the daemon's own words give no next step, the strip adds one.
fn error_strip(s: &State) -> Option<El> {
    let error = s.error.as_deref()?;
    let mut words = col()
        .key("error-words")
        .w_full()
        .max_w(theme::MEASURE)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(error.to_string())
                .key("error-text")
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        );
    if let Some(hint) = s.error_hint() {
        words = words.child(
            text(hint)
                .key("error-hint")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    Some(
        row()
            .key("error-strip")
            .w_full()
            .shrink()
            .gap(12.0)
            .px(theme::INSET)
            .py(8.0)
            .fill(theme::danger().alpha(0.08))
            .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
            .child(words)
            .child(spacer())
            .child(
                text("Dismiss")
                    .key("error-dismiss")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink()
                    .px(6.0)
                    .py(2.0)
                    .on_press(|s: &mut State| s.error = None),
            ),
    )
}

/// The page: the content, on the panel.
fn page(s: &State) -> El {
    match &s.page {
        Page::Issue(id) => issue_page(s, id),
        Page::Thread => thread(s),
        Page::Home => home(s),
    }
}

/// Home: the captain's catch-up, then what it waits on the person for, then what is running.
fn home(s: &State) -> El {
    let mut rows = col().key("home-rows").w_full().max_w(theme::MEASURE).gap(6.0);
    for (index, (kind, title)) in s.waiting().into_iter().enumerate() {
        rows = rows.child(
            text(if kind == "plan" {
                format!("{title} — the plan sits at its gate")
            } else {
                title
            })
                .key(format!("home-ask-{index}"))
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap(),
        );
    }
    col()
        .key("home")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .fill(theme::panel())
        .px(theme::INSET)
        .pt(24.0)
        .child(
            col()
                .key("home-column")
                .w_full()
                .max_w(theme::MEASURE)
                .gap(16.0)
                .child(
                    text(s.catchup())
                        .key("home-catchup")
                        .font(theme::BODY)
                        .color(theme::text())
                        .w_full()
                        .wrap(),
                )
                .child(rows),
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
                .modal(true, |s: &mut State| s.status_menu = false)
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
            col()
                .key("transcript-scroll")
                .w_full()
                .px(theme::INSET)
                .pt(20.0)
                .pb(8.0)
                .scroll(ScrollSpec::stick_bottom())
                .scroll_edge_fade(20.0)
                .shrink()
                .min_h(0.0)
                .child(entries.max_w(theme::MEASURE)),
        )
}

/// One entry: the person's own words sit on the 6% step, the captain's reply is plain text, and
/// a routine is one muted line. No card, no label, no badge.
fn entry_block(entry: &EntryView) -> El {
    let routine = entry.role == "routine";
    let mut block = col().key(format!("entry-{}", entry.id)).w_full().gap(8.0);
    if entry.role == "person" {
        block = block
            .padding(10.0)
            .radius(theme::RADIUS_MESSAGE)
            .fill(theme::selected());
    }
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

/// A stored plan: the same panel an issue's properties use, on the same edge, holding the plan
/// as the document it is.
fn plan_panel(plan: &PlanView) -> El {
    let mut document = crate::markdown::document(&plan.markdown);
    if document
        .first()
        .is_some_and(|block| block.plain() == plan.title)
    {
        document.remove(0);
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
            crate::markdown::document_view(&document, "plan-lines")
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

    let ready = !s.draft.text.trim().is_empty();
    let send = row()
        .key("send")
        .h(24.0)
        .shrink()
        .px(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if ready { theme::accent() } else { theme::clear() })
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.submit())
        .child(
            text("Send")
                .key("send-label")
                .font(theme::SMALL)
                .color(if ready { theme::text() } else { theme::muted() }),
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
                .max_w(theme::MEASURE)
                .gap(8.0)
                .center_y()
                .pl(12.0)
                .pr(4.0)
                .py(4.0)
                .radius(theme::RADIUS_FIELD)
                .fill(theme::raised())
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
    let items = palette.items(&s.snapshot.captains);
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
    for (index, command) in items.iter().enumerate() {
        let selected = index == palette.selected.min(items.len() - 1);
        let mut item = row()
            .key(format!("palette-item-{index}"))
            .w_full()
            .h(32.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(if selected { theme::selected() } else { theme::panel() })
            .on_press(move |s: &mut State| {
                if let Some(palette) = &mut s.palette {
                    palette.selected = index;
                }
                s.run_palette();
            });
        if selected {
            item = item.child(
                el()
                    .key(format!("palette-item-{index}-mark"))
                    .absolute(0.0, 10.0)
                    .size(2.0, 12.0)
                    .fill(theme::accent()),
            );
        }
        card = card.child(
            item.child(
                text(command.label.clone())
                    .key(format!("palette-item-{index}-label"))
                    .font(theme::BODY)
                    .color(theme::text())
                    .grow(1.0),
            )
            .child(
                text(if selected { "Enter" } else { "" })
                    .key(format!("palette-item-{index}-hint"))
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
