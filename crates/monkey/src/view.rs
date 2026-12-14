//! The window as Capy's thread: chrome nearly invisible, one centred reading column,
//! text as the only ornament.
//!
//! No header bar and no borders on the chrome: the rail is a whisper on the ground, the page
//! is the window itself with one centred column of prose in it, and the composer belongs to
//! the column — the same width, the same centre. Who is speaking is a muted line of
//! attribution above the captain's words, never a badge or a card.

use rune::tok::motion;
use rune::{Cx, El, ScrollSpec, Shape, canvas_with, col, el, row, text, text_input};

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
    screen = screen.child(
        col()
            .key("main")
            .grow(1.0)
            .shrink()
            .h_full()
            .min_h(0.0)
            .min_w(0.0)
            .fill(theme::ground())
            .child(page(s)),
    );
    if s.palette.is_some() {
        screen = screen.child(palette(s));
    }
    screen
}

/// The rail: the project, then its captains — a whisper of names on the ground, no border,
/// no fill. The open item's mark is the only ornament the rail carries.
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
        .gap(2.0);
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
        .pt(16.0)
        .fill(theme::ground())
        .child(
            row()
                .key("rail-lockup")
                .w_full()
                .px(8.0)
                .gap(8.0)
                .center_y()
                .child(
                    crate::mark::compact(22.0, crate::mark::Surface::Ground)
                        .key("rail-mark"),
                )
                .child(
                    crate::mark::wordmark(13.0, theme::text()).key("rail-wordmark"),
                ),
        )
        .child(
            text(name)
                .key("project")
                .font(theme::SMALL)
                .color(theme::muted())
                .px(8.0)
                .pt(12.0)
                .pb(14.0)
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

/// A captain: its caret on one line with its name. Pressing the name opens the conversation.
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
        .on_press(move |s: &mut State| s.open_captain(&id));
    item = item.child(el_w(10.0));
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

/// One issue a captain filed: its state's glyph, then its title, one line.
fn issue_row(s: &State, issue: &IssueView) -> El {
    let active = s.page == Page::Issue(issue.id.clone());
    let id = issue.id.clone();
    let mut item = row()
        .key(format!("issue-{}", issue.id))
        .w_full()
        .h(26.0)
        .shrink_by(0.0)
        .pl(24.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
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

fn el_w(width: f32) -> El {
    rune::el().w(width).h(10.0).shrink()
}

/// The caret beside a captain: closed points right, open points down. Its drawn glyph is 10pt,
/// its box 20, and the extra ten points are the invisible part of the target.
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

/// A filing's state, at the left of its title: a ring for a todo, that ring half-filled while
/// it is in progress, a solid disc when it is done. Muted ink, nothing else.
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

/// A daemon error: said in full at the top of the page, with the next step under it and a
/// way to dismiss it. No header for it to hang off — this window has none.
fn error_strip(s: &State) -> Option<El> {
    let error = s.error.as_deref()?;
    let mut words = col()
        .key("error-words")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(error.to_string())
                .key("header-error")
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
        col()
            .key("error-strip")
            .w(theme::MEASURE)
            .shrink()
            .gap(4.0)
            .pb(10.0)
            .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
            .child(
                row()
                    .key("error-line")
                    .w_full()
                    .gap(12.0)
                    .child(words)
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
            ),
    )
}

/// The empty state: the mark large enough to be the subject, the wordmark beside it and the
/// tagline under them — the one page that speaks as the product rather than as a project.
fn empty_state(s: &State) -> El {
    use crate::mark::{self, Surface};
    let body = col()
        .key("empty-column")
        .w(theme::MEASURE)
        .pt(120.0)
        .gap(0.0)
        .child(
            row()
                .key("empty-lockup")
                .w_full()
                .gap(18.0)
                .center_y()
                .child(mark::compact(104.0, Surface::Ground).key("empty-mark"))
                .child(
                    col()
                        .key("empty-words")
                        .gap(8.0)
                        .shrink()
                        .child(mark::wordmark(34.0, theme::text()).key("empty-wordmark"))
                        .child(
                            text("Your project. Your captain. Your machine.")
                                .key("empty-tagline")
                                .font(theme::BODY)
                                .color(theme::muted()),
                        ),
                ),
        );
    col()
        .key("empty")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::ground())
        .child(
            col()
                .key("empty-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(column(vec![body])),
        )
        .child(composer(s))
}

/// The mark, drawn for proof: the empty state's lockup at the top of the column, then the
/// compact mark at every size the window uses, on both surfaces it is drawn on, then the
/// wordmark. This is the plate the brand's claims are measured on.
fn mark_page() -> El {
    use crate::mark::{self, Surface};
    let mut body = col()
        .key("mark-column")
        .w(theme::MEASURE)
        .pt(40.0)
        .pb(24.0)
        .gap(0.0)
        .child(
            row()
                .key("mark-lockup")
                .w_full()
                .gap(16.0)
                .center_y()
                .child(mark::compact(96.0, Surface::Ground).key("mark-lockup-mark"))
                .child(
                    col()
                        .key("mark-lockup-words")
                        .gap(6.0)
                        .shrink()
                        .child(mark::wordmark(30.0, theme::text()).key("mark-lockup-wordmark"))
                        .child(
                            text("Your project. Your captain. Your machine.")
                                .key("mark-tagline")
                                .font(theme::SMALL)
                                .color(theme::muted()),
                        ),
                ),
        );

    let mut sizes = row()
        .key("mark-sizes")
        .w_full()
        .pt(28.0)
        .gap(20.0)
        .center_y();
    for size in [64.0, 48.0, 32.0, 24.0, 16.0] {
        sizes = sizes.child(
            col()
                .key(format!("mark-size-{size}"))
                .gap(6.0)
                .shrink()
                .child(mark::compact(size, Surface::Ground).key(format!("mark-at-{size}")))
                .child(
                    text(format!("{size}"))
                        .key(format!("mark-size-{size}-label"))
                        .font(theme::SMALL)
                        .color(theme::muted()),
                ),
        );
    }
    body = body.child(sizes);

    let mut cream = row()
        .key("mark-cream")
        .w_full()
        .pt(24.0)
        .gap(20.0)
        .center_y()
        .fill(theme::text())
        .radius(10.0)
        .px(18.0)
        .py(16.0);
    for size in [96.0, 64.0, 32.0, 16.0] {
        cream = cream.child(mark::compact(size, Surface::Cream).key(format!("mark-cream-{size}")));
    }
    body = body.child(cream);

    let mut words = col().key("mark-wordmarks").w_full().pt(28.0).gap(10.0);
    for height in [40.0, 28.0, 18.0] {
        words = words.child(mark::wordmark(height, theme::text()).key(format!("wordmark-{height}")));
    }
    body = body.child(words);

    col()
        .key("mark")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::ground())
        .child(
            col()
                .key("mark-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(column(vec![body])),
        )
}

/// The page: what needs the person, a captain's conversation, or one of the issues that
/// captain filed.
fn page(s: &State) -> El {
    match &s.page {
        Page::Issue(id) => issue_page(s, id),
        Page::Mark => mark_page(),
        Page::Thread => thread(s),
        Page::Home => home(s),
    }
}

/// The reading column: the measure, centred in the page, so its margins are felt rather than
/// leftover.
fn column(children: Vec<El>) -> El {
    row()
        .key("column-outer")
        .w_full()
        .justify_center()
        .child(col().key("column").w(theme::MEASURE).shrink().children(children))
}

/// One issue as a page: its title, who filed it, its prose, the facts of its life, and its
/// properties — all in the reading column, like a letter about one thing.
fn issue_page(s: &State, id: &str) -> El {
    let Some(issue) = s.open() else {
        return col()
            .key("issue")
            .w_full()
            .grow(1.0)
            .fill(theme::ground())
            .px(theme::MARGIN)
            .pt(40.0)
            .child(
                text(format!("No issue {id} on this project."))
                    .key("issue-missing")
                    .font(theme::BODY)
                    .color(theme::muted()),
            );
    };
    let caption = "PROPERTIES".to_string();
    let activity = "ACTIVITY".to_string();
    let filed_by = s
        .snapshot
        .captains
        .iter()
        .find(|captain| captain.id == issue.captain)
        .map(|captain| captain.name.clone());

    let reading = col()
        .key("issue-body")
        .w(theme::MEASURE)
        .pt(44.0)
        .pb(28.0)
        .gap(0.0)
        .child(
            text(issue.title.clone())
                .key("issue-title")
                .font(theme::TITLE)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .key("issue-byline")
                .w_full()
                .pt(8.0)
                .gap(8.0)
                .child(
                    text(format!(
                        "Filed by {}",
                        filed_by.as_deref().unwrap_or("its captain")
                    ))
                    .key("issue-byline-filed")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .wrap(),
                ),
        );
    let reading = reading.child(
        col()
            .key("issue-prose")
            .pt(20.0)
            .child(match issue.body() {
                Some(body) => crate::parts::prose("issue-body-text", body),
                None => text("No description yet.")
                    .key("issue-body-empty")
                    .font(theme::BODY)
                    .color(theme::muted()),
            }),
    );

    let mut status_property = col()
        .key("property-status")
        .w_full()
        .gap(6.0)
        .pt(8.0)
        .child(
            text(caption)
                .key("issue-properties-caption")
                .font(theme::CAPTION)
                .color(theme::muted())
                ,
        )
        .child(
            row()
                .key("issue-status-row")
                .w_full()
                .pt(8.0)
                .gap(12.0)
                .border_sides([0.0, 0.5, 0.0, 0.0], theme::line())
                .on_press(|s: &mut State| s.toggle_status_menu())
                .child(
                    text("Status")
                        .key("property-status-name")
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w(90.0),
                )

                .child(
                    text(issue.status.label())
                        .key("issue-status")
                        .font(theme::BODY)
                        .color(theme::text()),
                ),
        );

    let filed_property = col()
        .key("property-filed")
        .w_full()
        .pt(8.0)
        .gap(0.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(
            row()
                .key("issue-filed-row")
                .w_full()
                .pt(10.0)
                .gap(12.0)
                .child(
                    text("Filed by")
                        .key("property-filed-name")
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w(90.0),
                )
                .child(
                    text(filed_by.clone().unwrap_or_else(|| "its captain".to_string()))
                        .key("property-filed-value")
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
                .pt(4.0)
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
                                .h(24.0)
                                .center_y()
                                .on_press(move |s: &mut State| s.set_status(&id, status))
                                .child(el_w(102.0))
                                .child(
                                    text(status.label())
                                        .font(theme::BODY)
                                        .color(theme::muted()),
                                )
                        }),
                ),
        );
    }

    let mut activity_rows = col().key("issue-activity").w_full().pt(8.0).gap(8.0);
    activity_rows = activity_rows.child(
        text(activity)
            .key("issue-activity-caption")
            .font(theme::CAPTION)
            .color(theme::muted()),
    );
    let facts = [
        format!("Filed by {}", filed_by.as_deref().unwrap_or("its captain")),
        format!("{} — where it stands now", issue.status.label()),
    ];
    for (index, fact) in facts.iter().enumerate() {
        activity_rows = activity_rows.child(
            col()
                .key(format!("issue-activity-{index}"))
                .w_full()
                .pt(if index == 0 { 8.0 } else { 2.0 })
                .border_sides(if index == 0 {
                    [0.0, 0.5, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 0.0, 0.0]
                }, theme::line())
                .child(
                    text(fact.clone())
                        .key(format!("issue-activity-{index}-fact-line"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        );
    }

    col()
        .key("issue")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::ground())
        .child(
            col()
                .key("issue-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(
                    col()
                        .key("issue-column")
                        .w(theme::MEASURE)
                        .shrink()
                        .children(error_strip(s).map(|strip| strip.pt(24.0)))
                        .child(reading)
                        .child(status_property)
                        .child(filed_property)
                        .child(activity_rows),
                ),
        )
}

/// The captain's thread: the reading column with the conversation in it, a plan kept beside
/// it when one is stored, and the composer pinned under the column.
fn thread(s: &State) -> El {
    let content = col()
        .key("thread-column")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .fill(theme::ground())
        .child(transcript(s))
        .child(composer(s));

    let mut page = row()
        .key("thread")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::ground())
        .child(content);
    if let Some(plan) = &s.snapshot.plan {
        page = page.child(plan_panel(plan));
    }
    page
}

fn transcript(s: &State) -> El {
    let mut entries = col().key("entries").w_full().gap(theme::ENTRY_GAP);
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
    let author = s.shown_captain().map(|captain| captain.name.clone());
    for entry in said {
        entries = entries.child(entry_block(entry, author.as_deref()));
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
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .pt(36.0)
                .pb(16.0)
                .scroll(ScrollSpec::stick_bottom())
                .scroll_edge_fade(20.0)
                .child(row().key("transcript-center").w_full().justify_center().child(col().key("transcript-column").w(theme::MEASURE).shrink().child(entries))),
        )
}

/// One entry: the person's words come as prose; the captain's words carry a muted line of
/// attribution above them, the way a letter is signed at the start; a routine is one muted
/// line.
fn entry_block(entry: &EntryView, author: Option<&str>) -> El {
    let routine = entry.role == "routine";
    let mut block = col()
        .key(format!("entry-{}", entry.id))
        .w_full()
        .gap(theme::PART_GAP);
    if entry.role == "captain" {
        block = block.child(
            text(author.unwrap_or("the captain").to_string())
                .key(format!("entry-{}-author", entry.id))
                .font(theme::SMALL)
                .color(theme::muted()),
        );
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
                    .wrap(),
                other => crate::parts::draw(other, &key),
            }
        } else if entry.role == "person" {
            crate::parts::draw_in(part, &key, theme::LEAD)
        } else {
            crate::parts::draw(part, &key)
        });
    }
    block
}

/// A stored plan: a side panel on the same edge, holding the plan as the document #14 reads
/// it — the parsed blocks, drawn by `document_view` in this window's type — under a caption
/// and a title of this pane's own.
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
        .px(20.0)
        .pt(36.0)
        .gap(10.0)
        .fill(theme::panel())
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(
            col()
                .key("plan-title-block")
                .w_full()
                .gap(8.0)
                .child(
                    text(format!("Plan — gate: {}", plan.gate))
                        .key("plan-gate")
                        .font(theme::CAPTION)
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
            col()
                .key("plan-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(crate::markdown::document_view(&document, "plan-lines")),
        )
}

/// A bullet that hangs: the mark muted, the words where they belong.
pub fn bullet(key: String, line: &str) -> El {
    rune::rich(format!("•  {line}"), vec![rune::Span::new(0, 1).color(theme::muted())])
        .key(key)
        .font(theme::BODY)
        .hanging_indent_chars(3)
        .w_full()
        .wrap()
}

/// The composer: a field on the raised step, the width of the reading column and centred on
/// it, with the send control inside its right edge. No border, no box — it belongs to the
/// column.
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
        .h(26.0)
        .shrink()
        .px(12.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if ready { theme::accent() } else { theme::clear() })
        .motion(motion::SNAPPY)
        .on_press(|s: &mut State| s.submit())
        .child(
            text("Send")
                .key("send-label")
                .font(theme::SMALL)
                .color(if ready { theme::ground() } else { theme::muted() }),
        );

    row()
        .key("composer")
        .w_full()
        .shrink()
        .pb(24.0)
        .justify_center()
        .child(
            col()
                .key("composer-column")
                .w(theme::MEASURE)
                .shrink()
                .gap(8.0)
                .children(error_strip(s))
                .child(
            row()
                .key("composer-field")
                .w(theme::MEASURE)
                .gap(10.0)
                .center_y()
                .pl(14.0)
                .pr(6.0)
                .py(7.0)
                .radius(theme::RADIUS_FIELD)
                .fill(theme::raised())
                .child(field)
                .child(send),
                ),
        )
}

/// Home: the page the window opens on. The captain's catch-up at the top of the column, then
/// everything it waits on the person for — each row answers in place: pressing it quotes the
/// row into the composer — then what is still running.
fn home(s: &State) -> El {
    // Nothing to show at all: the window says who it is rather than showing empty bands.
    // A daemon that failed to answer is not nothing — its error is the page.
    if s.snapshot.project.is_none() && s.error.is_none() {
        return empty_state(s);
    }
    let waiting: Vec<(&'static str, String)> = s.waiting();
    let held_back = waiting.len().saturating_sub(theme::HOME_WAITING);
    let mut waiting_rows = col().key("home-waiting").w_full().gap(4.0);
    for (index, (kind, title)) in waiting.into_iter().take(theme::HOME_WAITING).enumerate() {
        let quoted = title.clone();
        waiting_rows = waiting_rows.child(
            col()
                .key(format!("home-ask-{index}"))
                .w_full()
                .child(
                    text(title)
                        .key(format!("home-ask-{index}-title"))
                        .font(theme::BODY)
                        .color(theme::text())
                        .w_full()
                        .wrap()
                        .on_press(move |s: &mut State| s.answer(&quoted)),
                )
                .child(
                    text(if kind == "plan" {
                        "the plan sits at its gate — reply to rule on it"
                    } else {
                        "filed by your captain — reply to rule on it"
                    })
                    .key(format!("home-ask-{index}-meta"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .pt(1.0)
                    .w_full()
                    .wrap(),
                ),
        );
    }

    if held_back > 0 {
        waiting_rows = waiting_rows.child(
            text(format!("and {held_back} more filings waiting on you"))
                .key("home-ask-more")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(6.0)
                .w_full(),
        );
    }

    let running: Vec<(String, Status)> = s.running();
    let running_held = running.len().saturating_sub(theme::HOME_ROWS);
    let mut running_rows = col().key("home-running").w_full().gap(6.0);
    for (index, (title, _)) in running.into_iter().take(theme::HOME_ROWS).enumerate() {
        running_rows = running_rows.child(
            text(title)
                .key(format!("home-run-{index}"))
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    if running_held > 0 {
        running_rows = running_rows.child(
            text(format!("and {running_held} more still running"))
                .key("home-run-more")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(6.0)
                .w_full(),
        );
    }

    let body = col()
        .key("home-column")
        .w(theme::MEASURE)
        .pt(32.0)
        .pb(16.0)
        .gap(0.0)
        .child(
            text(s.catchup())
                .key("home-catchup")
                .font(theme::LEAD)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(
            text("WAITING ON YOU")
                .key("home-waiting-caption")
                .font(theme::CAPTION)
                .color(theme::muted())
                
                .pt(20.0),
        )
        .child(waiting_rows.pt(10.0))
        .child(
            text("STILL RUNNING")
                .key("home-running-caption")
                .font(theme::CAPTION)
                .color(theme::muted())
                
                .pt(20.0),
        )
        .child(running_rows.pt(10.0));

    col()
        .key("home")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::ground())
        .child(
            col()
                .key("home-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(column(vec![body])),
        )
        .child(composer(s))
}

/// The command palette: the one floating layer, centred over the column.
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
            .h(30.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(if selected { theme::selected() } else { theme::clear() })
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
                    .absolute(0.0, 9.0)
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
