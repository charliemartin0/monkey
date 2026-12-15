//! The window as Capy's thread: chrome nearly invisible, one centred reading column,
//! text as the only ornament.
//!
//! No header bar and no borders on the chrome: the rail is a whisper on the ground, the page
//! is the window itself with one centred column of prose in it, and the composer belongs to
//! the column — the same width, the same centre. Who is speaking is an attribution line,
//! never a badge or a card: the person's is "You" in cream, with no sigil; the bot's leads
//! with its own sigil and a muted name. The body stays cream on the one column edge.

use rune::tok::motion;
use rune::{Cx, El, LoopSpec, ScrollSpec, Shape, canvas_with, col, el, row, text, text_input};

use crate::state::{
    AskView, CaptainView, EntryView, IssueView, Page, PartView, PlanView, State, Status, ThreadView,
    TurnState, UpdateNotice,
};
use crate::theme;

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    if let Some(flow) = &s.setup {
        let mut screen = crate::onboarding::view_for::<State>(flow);
        // Escape is Cancel, and only on a rerun. A field may hold focus, so this has to see the
        // key before the field does; a first run has no Cancel and answers nothing.
        if flow.rerun {
            screen = screen.chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Escape) {
                    s.cancel_setup_rerun();
                    true
                } else {
                    false
                }
            });
        }
        return screen;
    }
    if s.setup_loading || (s.setup_error.is_some() && s.page != Page::Settings) {
        let mut body = col().key("setup-loading").w_full().h_full().fill(theme::ground()).px(theme::MARGIN).pt(44.0);
        body = body.child(text(if s.setup_loading { "Checking setup…" } else { s.setup_error.as_deref().unwrap_or_default() })
            .key("setup-loading-message").font(theme::BODY).color(theme::muted()).wrap());
        if !s.setup_loading {
            body = body.child(row().key("setup-retry").role("button").label("Try again").focusable(true).tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .on_press(|s: &mut State| s.start_bootstrap())
                .on_key(|s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                        s.start_bootstrap(); true
                    } else { false }
                })
                .child(text("Try again").font(theme::LABEL).color(theme::text())));
        }
        return body;
    }
    let mut screen = row()
        .w_full()
        .h_full()
        .fill(theme::ground())
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if s.add_project_open { false } else { crate::shortcuts::handle(s, event) }
        });
    if s.rail_open {
        screen = screen.child(rail(s));
    }
    screen = screen.child(
        col()
            .key("main")
            .grow(1.0)
            .shrink()
            .h_full()
            .min_h(0.0)
            .min_w(0.0)
            // The conversation is the raised surface. The rail stays on the ground, one step
            // below it, so the two read as layers and not as one flat sheet.
            .fill(theme::panel())
            .children(update_strip(s))
            .child(page(s)),
    );
    if s.add_project_open {
        screen = screen.child(project_modal(s));
    } else if s.palette.is_some() {
        screen = screen.child(palette(s));
    }
    screen
}

/// The rail: the mark and the wordmark, then the conversations — a whisper of names on the
/// ground, one step below the conversation, with a hairline between them. The open item
/// carries a graphite step and the banana mark.
fn rail(s: &State) -> El {
    let mut rows = col()
        .key("rail-rows")
        .w_full()
        .px(8.0)
        .pb(10.0)
        .gap(2.0);
    if s.snapshot.bots.is_empty() {
        for captain in &s.snapshot.captains {
            rows = rows.child(captain_row(s, captain));
            if s.expanded.iter().any(|known| known == &captain.id) {
                for issue in s.issues_of(&captain.id) {
                    rows = rows.child(issue_row(s, issue));
                }
            }
        }
    } else {
        for (bot, turn) in s.rail() {
            rows = rows.child(bot_row(s, bot, turn));
            if s.expanded.iter().any(|known| known == &bot.id) {
                for issue in s.issues_of(&bot.id) {
                    rows = rows.child(issue_row(s, issue));
                }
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
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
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
        .child(row().key("home-link").px(16.0).py(10.0)
            .role("button").label_static("Home").focusable(true).tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| s.go_home())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(value) if value == " ") {
                    s.go_home();
                    true
                } else { false }
            })
            .child(text("Home").font(theme::SMALL).color(theme::muted())))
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
        .child(project_control(s))
        .child(row().key("activity-link").px(16.0).py(10.0)
            .role("button").label_static("Activity").focusable(true).tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| s.goto(Page::Activity))
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(value) if value == " ") {
                    s.goto(Page::Activity);
                    true
                } else { false }
            })
            .child(text("Activity").font(theme::SMALL).color(theme::muted())))
}

/// A captain: its caret on one line with its name, and the turn's state at the name's left,
/// in the filing glyph's own ink and grammar. Pressing the name opens the conversation.
fn captain_row(s: &State, captain: &CaptainView) -> El {
    let active = s.page == Page::Thread && s.shown_captain().is_some_and(|shown| shown.id == captain.id);
    let open = s.expanded.iter().any(|known| known == &captain.id);
    let has_work = s.issues_of(&captain.id).next().is_some();
    let id = captain.id.clone();
    let caret_id = captain.id.clone();
    let mut item = row()
        .key(format!("captain-{}", captain.id))
        .w_full()
        .min_h(28.0)
        .py(4.0)
        .shrink_by(0.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(if active { theme::panel() } else { theme::clear() })
        .hover_fill(theme::panel())
        .on_press(move |s: &mut State| s.open_captain(&id));
    item = item.child(turn_glyph(&format!("captain-{}-turn", captain.id), captain.turn));
    if has_work {
        item = item.child(
            caret(open)
                .key(format!("captain-{}-caret", captain.id))
                .absolute(3.0, 4.0)
                .on_press(move |s: &mut State| s.toggle_captain(&caret_id)),
        );
    }
    item = item.child(
        text(crate::state::short_title(&captain.name))
            .key(format!("captain-{}-name", captain.id))
            .font(theme::LABEL)
            .color(if active { theme::text() } else { theme::muted() })
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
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

/// A bot: its status glyph on one line with its caret and its name, in the filing glyph's own
/// ink and grammar. The name opens the conversation, the caret opens what the bot filed — the
/// same two verbs the captain rows had, over the bots `GET /bots` names. No kind badge: the
/// order (root, then a project's bot, then specialists) already says what a badge would.
fn bot_row(s: &State, bot: &crate::state::BotView, turn: TurnState) -> El {
    let active = match &s.page {
        Page::Bot(id) => id == &bot.id,
        _ => bot
            .thread
            .as_deref()
            .is_some_and(|thread| s.shown_thread_id() == thread),
    };
    let open = s.expanded.iter().any(|known| known == &bot.id);
    let has_work = s.issues_of(&bot.id).next().is_some();
    let id = bot.id.clone();
    let caret_id = bot.id.clone();
    let mut item = row()
        .key(format!("bot-{}", bot.id))
        .w_full()
        .min_h(28.0)
        .py(4.0)
        .shrink_by(0.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(if active { theme::panel() } else { theme::clear() })
        .hover_fill(theme::panel())
        .on_press(move |s: &mut State| s.open_bot(&id));
    let avatar = match s.avatars.get(&bot.id) {
        Some((_, image)) if image.size().is_some() => el()
            .size(20.0, 20.0)
            .radius(10.0)
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fill)
            .shrink(),
        _ => crate::sigil::sigil(&bot.id),
    };
    item = item.child(avatar.key(format!("bot-{}-avatar", bot.id)));
    item = item.child(turn_glyph(&format!("bot-{}-turn", bot.id), turn));
    if has_work {
        item = item.child(
            caret(open)
                .key(format!("bot-{}-caret", bot.id))
                .on_press(move |s: &mut State| s.toggle_captain(&caret_id)),
        );
    }
    item = item.child(
        text(crate::state::short_title(&bot.name))
            .key(format!("bot-{}-name", bot.id))
            .font(theme::LABEL)
            .color(if active { theme::text() } else { theme::muted() })
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
    );
    if active {
        item = item.child(
            el()
                .key(format!("bot-{}-mark", bot.id))
                .absolute(0.0, 8.0)
                .size(2.0, 12.0)
                .fill(theme::accent()),
        );
    }
    item
}

/// The state of a captain's turn, in the filing glyph's ink and at its size: a half-filled
/// ring while work streams (the same half a filing in progress carries), and a solid disc
/// once the turn has come to rest on the person — the fullest mark in the set, because
/// waiting is the one state the machine cannot finish by itself. An idle conversation draws
/// nothing: a resting row was a quiet row before the engine ever ran, and stays one.
fn turn_glyph(key: &str, state: TurnState) -> El {
    if state == TurnState::Idle {
        return el_w(10.0);
    }
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let radius = width.min(height) * 0.5 - 0.6;
        let ink = theme::muted();
        match state {
            TurnState::Working => {
                let mut half = vec![[x, y]];
                for step in 0..=12 {
                    let angle =
                        -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * step as f32 / 12.0;
                    half.push([x + radius * angle.cos(), y + radius * angle.sin()]);
                }
                Shape::new().fill(ring(x, y, radius, 1.2), ink).fill(half, ink)
            }
            _ => Shape::new().fill(disc(x, y, radius), ink),
        }
    })
    .key(key.to_string())
    .w(10.0)
    .h(10.0)
    .shrink()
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
    .shrink_by(0.0)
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

/// A published release, said in the ask's own voice and pinned above the column so a
/// long transcript cannot scroll it away. No card, no fill, no accent: the question is
/// the ask, and the path is the only thing accepting leaves behind.
fn update_strip(s: &State) -> Option<El> {
    let body = match &s.update {
        UpdateNotice::None => return None,
        UpdateNotice::Unreachable { message } => col()
            .key("update")
            .w_full()
            .gap(2.0)
            .child(
                text(message.clone())
                    .key("update-unreachable")
                    .font(theme::SMALL)
                    .color(theme::danger())
                    .w_full()
                    .wrap(),
            )
            .child(
                text("Dismiss")
                    .key("update-dismiss")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .py(2.0)
                    .on_press(|s: &mut State| s.dismiss_update()),
            ),
        UpdateNotice::Ask(offer) => {
            let mut block = col().key("update").w_full().gap(2.0).child(
                text(offer.question.clone())
                    .key("update-question")
                    .font(theme::BODY)
                    .color(theme::text())
                    .w_full()
                    .wrap(),
            );
            block = block.child(
                text(offer.detail.clone())
                    .key("update-detail")
                    .font(theme::CODE)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            );
            block.child(
                row()
                    .key("update-options")
                    .w_full()
                    .pt(2.0)
                    .gap(14.0)
                    .child(
                        text(offer.accept.clone())
                            .key("update-accept")
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .py(3.0)
                            .pr(6.0)
                            .on_press(|s: &mut State| s.accept_update()),
                    )
                    .child(
                        text(offer.decline.clone())
                            .key("update-decline")
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .py(3.0)
                            .pr(6.0)
                            .on_press(|s: &mut State| s.decline_update()),
                    ),
            )
        }
        UpdateNotice::Staging => col().key("update").w_full().child(
            text("Downloading the release and checking the checksum.")
                .key("update-staging")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        ),
        UpdateNotice::Ready { path } => col()
            .key("update")
            .w_full()
            .gap(2.0)
            .child(
                text("Ready to install. The running copy was not replaced.")
                    .key("update-ready")
                    .font(theme::BODY)
                    .color(theme::text())
                    .w_full()
                    .wrap(),
            )
            .child(
                text(path.clone())
                    .key("update-path")
                    .font(theme::CODE)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            )
            .child(
                text("Dismiss")
                    .key("update-dismiss")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .py(2.0)
                    .on_press(|s: &mut State| s.dismiss_update()),
            ),
        UpdateNotice::Refused { message } => col()
            .key("update")
            .w_full()
            .gap(2.0)
            .child(
                text(message.clone())
                    .key("update-refused")
                    .font(theme::SMALL)
                    .color(theme::danger())
                    .w_full()
                    .wrap(),
            )
            .child(
                text("Dismiss")
                    .key("update-dismiss")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .py(2.0)
                    .on_press(|s: &mut State| s.dismiss_update()),
            ),
    };
    Some(
        row()
            .key("update-strip")
            .w_full()
            .shrink()
            .pt(20.0)
            .pb(4.0)
            .justify_center()
            .child(col().key("update-column").w(theme::MEASURE).shrink().child(body)),
    )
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
                            .on_press(|s: &mut State| s.dismiss_error()),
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
        Page::Thread => thread(s),
        Page::Bot(id) => bot_page(s, id),
        Page::Mark => mark_page(),
        Page::Home => home(s),
        Page::Work => work(s),
        Page::Triage => triage(s),
        Page::Activity => activity(s),
        Page::Settings => settings(s),
    }
}

fn settings(s: &State) -> El {
    let mut content = col().key("settings-content").w(theme::MEASURE).shrink().pt(44.0).gap(16.0)
        .child(text("Settings").key("settings-title").font(theme::TITLE).color(theme::text()))
        .child(text("Review model setup and project settings.").key("settings-description").font(theme::BODY).color(theme::muted()).wrap());
    if let Some(error) = &s.setup_error {
        content = content.child(text(error.clone()).key("settings-error").font(theme::BODY).color(theme::danger()).wrap());
    }
    content = content.child(row().key("settings-setup").role("button").label("Run setup again").focusable(true).tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.restart_setup())
        .on_key(|s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                s.restart_setup(); true
            } else { false }
        })
        .child(text("Run setup again").font(theme::LABEL).color(theme::text())));
    row().key("settings").w_full().grow(1.0).justify_center().child(content)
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
    if s.plan_open && let Some(plan) = &s.snapshot.plan {
        page = page.child(plan_panel(plan));
    }
    page
}

fn transcript(s: &State) -> El {
    let mut entries = col().key("entries").w_full().gap(theme::TURN_GAP);
    // The page title belongs to the content: the root's conversation is the wordmark, and any
    // other conversation is named by its bot, so a page with the rail closed still says where
    // the person is. The name is the daemon's; nothing is derived from an id.
    if s.page == Page::Home {
        entries = entries.child(text("monkey").key("home-heading")
            .font(theme::HEADING).color(theme::text()));
    } else if let Some(name) = s.conversation_title() {
        entries = entries.child(text(name).key("conversation-heading")
            .font(theme::HEADING).color(theme::text()).w_full().wrap());
    }
    let shown = s.shown_thread();
    let said = shown.map(|thread| thread.entries.as_slice()).unwrap_or_default();
    // A dispatch filed outside a turn — `monkeyd dispatch new` — has no tool part to sit
    // under, so it keeps the end of the conversation as its own group. A dispatch the
    // daemon lists is never invisible.
    let alone: Vec<&crate::state::ConversationDispatch> = shown
        .map(|thread| {
            let attached: Vec<String> = said
                .iter()
                .flat_map(|entry| entry.parts.iter())
                .filter_map(dispatch_id)
                .collect();
            thread
                .live
                .dispatches
                .values()
                .filter(|dispatch| !attached.contains(&dispatch.id))
                .collect()
        })
        .unwrap_or_default();
    let proposals = s.proposal_asks();
    let live = s.live_row();
    // Nothing said yet is a claim about the whole conversation: a group or a live turn under
    // it makes the sentence a lie, so it is only said when the column holds nothing else.
    if said.is_empty() && alone.is_empty() && proposals.is_empty() && live.is_none() {
        entries = entries.child(
            text("Nothing said yet.")
                .key("empty")
                .font(theme::BODY)
                .color(theme::muted()),
        );
    }
    let captain = s.shown_captain();
    let author = captain.map(|captain| captain.name.clone());
    let bot_id = captain.map(|captain| captain.id.clone());
    for entry in said {
        entries = entries.child(entry_block(s, shown, entry, author.as_deref(), bot_id.as_deref()));
    }
    // The reply in flight follows the transcript. It is never drawn in place of a person's row:
    // that row stays in `said` until the store's own copy replaces it.
    for dispatch in alone {
        entries = entries.child(dispatch_block(
            s,
            &format!("dispatch-{}", dispatch.id),
            dispatch,
        ));
    }
    // A proposal is an ask, so it reads where it was put, in the ask's own language, with the
    // same air above it as a turn.
    for ask in &proposals {
        entries = entries.child(ask_row(s, ask));
    }
    if let Some(row) = &live {
        entries = entries.child(live_block(s, row));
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

/// One entry: the person's words are signed "You" in cream, with no sigil; the bot's words
/// are signed with its sigil and a muted name, the way a letter is signed at the start; a
/// routine is one muted line. The name sits in the body's own margin. A dispatch filed from
/// the turn takes the same air above it as a turn, so it never reads as another paragraph.
/// A captain's live entry carries the activity mark beside its attribution — the entry's id
/// is the join key the engine's stream addresses, so the block that settles is the block
/// that streamed: same keys, same width, the mark simply stops.
fn entry_block(
    s: &State,
    shown: Option<&ThreadView>,
    entry: &EntryView,
    author: Option<&str>,
    bot_id: Option<&str>,
) -> El {
    let routine = entry.role == "routine";
    let person = entry.role == "person";
    let captain = entry.role == "captain";
    let live = shown.is_some_and(|thread| thread.live.entry == entry.id);
    let running = live && shown.is_some_and(|thread| thread.live.state == TurnState::Working);
    let signed = person || captain;
    let mut block = col().key(format!("entry-{}", entry.id)).w_full();
    if captain {
        block = block.child(attribution(entry, author, bot_id, live, running));
    } else if person {
        block = block.child(you_line(&format!("entry-{}", entry.id)));
    }
    for (index, part) in entry.parts.iter().enumerate() {
        let key = format!("part-{}-{index}", entry.id);
        let dispatch = dispatch_id(part)
            .and_then(|id| shown.and_then(|thread| thread.live.dispatches.get(&id)));
        let filed = dispatch.is_some();
        let drawn = if routine {
            match part {
                crate::state::PartView::Text(line) => text(line.clone())
                    .key(key)
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
                other => crate::parts::draw(other, &key),
            }
        } else if person {
            crate::parts::draw_in(part, &key, theme::LEAD)
        } else if let Some(dispatch) = dispatch {
            dispatch_block(s, &key, dispatch)
        } else {
            match part {
                PartView::Tool { command, output, .. } => {
                    crate::parts::tool(&key, command, output, s.tool_expanded(&key), true)
                }
                other => crate::parts::draw(other, &key),
            }
        };
        let upper = if filed {
            theme::TURN_GAP
        } else if signed && index == 0 {
            theme::ATTR_GAP
        } else if index > 0 {
            theme::PART_GAP
        } else {
            0.0
        };
        block = block.child(if upper > 0.0 { drawn.mt(upper) } else { drawn });
    }
    block
}

/// The dispatch a tool part filed: `monkey.dispatch` answers with `{"id":"…","state":"…"}`,
/// and that id is the join key between the part and the daemon's dispatch record.
fn dispatch_id(part: &PartView) -> Option<String> {
    let PartView::Tool { name, output, .. } = part else {
        return None;
    };
    if name != "monkey.dispatch" {
        return None;
    }
    output.iter().find_map(|line| {
        serde_json::from_str::<serde_json::Value>(line)
            .ok()
            .and_then(|value| value["id"].as_str().map(str::to_string))
    })
}

fn dispatch_block(s: &State, key: &str, dispatch: &crate::state::ConversationDispatch) -> El {
    let bot = s.snapshot.bots.iter().find(|bot| bot.id == dispatch.bot)
        .map(|bot| bot.name.as_str()).unwrap_or(&dispatch.bot);
    let project = s.snapshot.project_names.iter().find(|(id, _)| id == &dispatch.project)
        .map(|(_, name)| name.as_str()).unwrap_or(&dispatch.project);
    // The status line and, once settled, the summary stay tight. Each later group — paths,
    // findings, the report, where the questions went — is separated by air, not a mark.
    let mut block = col().key(key.to_string()).w_full().gap(16.0);
    let state = match dispatch.state.as_str() {
        "queued" => "waiting",
        "running" => "working",
        other => other,
    };
    let danger = matches!(dispatch.state.as_str(), "failed" | "cancelled");
    let mut line = row().key(format!("{key}-dispatch-line")).w_full().min_w(0.0).center_y()
        .child(text(bot.to_string()).key(format!("{key}-bot")).font(theme::SMALL)
            .color(theme::muted()).shrink().min_w(0.0).max_w(235.0).truncate_middle());
    // A bot and the project it works in are often the same word. Said twice it reads as a
    // stutter, so the eyebrow says it once.
    if bot != project {
        line = line
            .child(text(" · ").font(theme::SMALL).color(theme::muted()))
            .child(text(project.to_string()).key(format!("{key}-project")).font(theme::SMALL)
                .color(theme::muted()).shrink().min_w(0.0).max_w(235.0).truncate_middle());
    }
    let line = line
        .child(text(" · ").font(theme::SMALL).color(theme::muted()))
        .child(text(state.to_string()).key(format!("{key}-state")).font(theme::SMALL)
            .color(if danger { theme::danger() } else { theme::muted() }));
    let mut lead = col().key(format!("{key}-lead")).w_full().gap(4.0).child(line);
    if danger {
        if let Some(reason) = &dispatch.reason {
            lead = lead.child(text(reason.clone()).key(format!("{key}-reason"))
                .font(theme::SMALL).color(theme::muted()).w_full().wrap());
        }
        return block.child(lead);
    }
    let Some(result) = &dispatch.result else { return block.child(lead) };
    lead = lead.child(text(result.summary.clone()).key(format!("{key}-summary"))
        .font(theme::BODY).color(theme::text()).w_full().wrap());
    block = block.child(lead);
    let paths_key = format!("{key}-paths");
    let paths_open = s.tool_expanded(&paths_key);
    if !result.changed.is_empty() {
        let mut paths = col().key(format!("{key}-changed")).w_full().gap(2.0);
        for (index, path) in result.changed.iter().take(if paths_open { usize::MAX } else { 3 }).enumerate() {
            let start = path.rfind('/').map_or(0, |index| index + 1);
            paths = paths.child(rune::rich(path.clone(), vec![rune::Span::new(start, path.len()).color(theme::text())])
                .key(format!("{key}-path-{index}")).font(theme::SMALL).color(theme::muted()).w_full().wrap());
        }
        if result.changed.len() > 3 {
            let label = if paths_open { "Show less".to_string() } else { format!("+{} more", result.changed.len() - 3) };
            paths = paths.child(quiet_action(&paths_key, &label));
        }
        block = block.child(paths);
    }
    if !result.findings.is_empty() {
        let mut findings = col().key(format!("{key}-findings")).w_full().gap(2.0);
        for (index, finding) in result.findings.iter().enumerate() {
            findings = findings.child(text(finding.clone()).key(format!("{key}-finding-{index}"))
                .font(theme::SMALL).color(theme::muted()).w_full().wrap());
        }
        block = block.child(findings);
    }
    if let Some(report) = &result.report {
        let report_key = format!("{key}-report");
        let report_open = s.tool_expanded(&report_key);
        let mut report_group = col().key(format!("{key}-report-group")).w_full().gap(4.0)
            .child(quiet_action(&report_key, if report_open { "Hide report" } else { "Show report" }));
        if report_open {
            report_group = report_group.child(text(report.clone()).key(format!("{key}-report-body"))
                .font(theme::BODY).color(theme::text()).w_full().min_w(0.0).wrap());
        }
        block = block.child(report_group);
    }
    if !result.questions.is_empty() {
        block = block.child(text(format!("Questions are in {bot}’s thread."))
            .key(format!("{key}-questions")).font(theme::SMALL).color(theme::muted()).w_full().wrap());
    }
    if let Some(landing) = s.landing(dispatch) {
        block = block.child(landing_group(key, &dispatch.id, &landing));
    }
    block
}

/// Apply and Open draft, under the settled groups. Two quiet text actions, the same
/// weight, neither a fill and neither banana. A landing that has happened is a muted
/// line in the action's place. A refusal sits under the actions; the action is the retry.
fn landing_group(key: &str, id: &str, landing: &crate::state::LandingPaint) -> El {
    let mut group = col().key(format!("{key}-landing")).w_full().gap(4.0);
    let mut actions = row().key(format!("{key}-actions")).shrink().gap(16.0);
    let mut any = false;
    if landing.apply {
        any = true;
        actions = actions.child(landing_action(&format!("{key}-apply"), "Apply", id, crate::state::LandingKind::Apply));
    }
    if landing.draft {
        any = true;
        actions = actions.child(landing_action(&format!("{key}-draft"), "Open draft", id, crate::state::LandingKind::Draft));
    }
    if any {
        group = group.child(actions);
    }
    if landing.applied {
        group = group.child(text("Applied").key(format!("{key}-applied")).font(theme::SMALL).color(theme::muted()));
    }
    if let Some(line) = &landing.draft_line {
        group = group.child(text(line.clone()).key(format!("{key}-draft-line"))
            .font(theme::SMALL).color(theme::muted()).w_full().wrap());
    }
    if let Some(overlap) = &landing.overlap {
        group = group.child(overlap_line(key, overlap));
    } else if let Some(error) = &landing.apply_error {
        group = group.child(refusal_line(&format!("{key}-apply-refused"), error));
    }
    if let Some(error) = &landing.pull_error {
        group = group.child(refusal_line(&format!("{key}-pull-refused"), error));
    }
    group
}

/// The daemon's sentence, muted, with danger on the path list only.
fn overlap_line(key: &str, overlap: &crate::state::OverlapSentence) -> El {
    rune::rich(overlap.text.clone(), vec![
        rune::Span::new(overlap.paths_at, overlap.text.len()).color(theme::danger()),
    ]).key(format!("{key}-overlap")).font(theme::SMALL).color(theme::muted()).w_full()
}

fn refusal_line(key: &str, error: &str) -> El {
    text(error.to_string()).key(key.to_string()).font(theme::SMALL).color(theme::muted()).w_full().wrap()
}

/// A landing verb: muted cream, no fill, the banana ring only while it has focus.
fn landing_action(key: &str, label: &str, id: &str, kind: crate::state::LandingKind) -> El {
    let press_id = id.to_string();
    let key_id = press_id.clone();
    row().key(key.to_string()).shrink().role("button").label(label.to_string())
        .focusable(true).tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| land(s, &press_id, kind))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(v) if v == " ") {
                land(s, &key_id, kind);
                true
            } else {
                false
            }
        })
        .child(text(label.to_string()).key(format!("{key}-label")).font(theme::SMALL).color(theme::muted()))
}

fn land(s: &mut State, id: &str, kind: crate::state::LandingKind) {
    match kind {
        crate::state::LandingKind::Apply => s.apply_dispatch(id),
        crate::state::LandingKind::Draft => s.open_draft(id),
    }
}

/// A quiet action: muted cream, no fill, no mark of its own. The banana ring appears only
/// while it has focus, the same way the window's other text actions do.
fn quiet_action(key: &str, label: &str) -> El {
    let press = key.to_string();
    let keyboard = press.clone();
    row().key(key.to_string()).shrink().role("button").label(label.to_string())
        .focusable(true).tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.toggle_tool(&press))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(v) if v == " ") {
                s.toggle_tool(&keyboard);
                true
            } else {
                false
            }
        })
        .child(text(label.to_string()).font(theme::SMALL).color(theme::muted()))
}

/// The person's attribution: the word "You", in cream, on the column's edge. No sigil —
/// the brighter ink is the mark, and a second mark would say the person is a bot.
fn you_line(key: &str) -> El {
    text("You")
        .key(format!("{key}-author"))
        .font(theme::YOU)
        .color(theme::text())
        .w_full()
        .wrap()
}

/// The bot's attribution line: its sigil, then who is speaking, and — when the entry is
/// the live one — the activity mark at the line's right end: a small dot that breathes
/// while the stream writes into this block and goes still the moment the turn settles.
/// The dot rides inside the line's own height, so mounting it moves nothing above or below
/// it, holding it still moves nothing either, and the line's left edge never travels.
fn attribution(
    entry: &EntryView,
    author: Option<&str>,
    bot_id: Option<&str>,
    live: bool,
    running: bool,
) -> El {
    activity_line(&format!("entry-{}", entry.id), author, bot_id, live, running)
}

/// An attribution line under a stable key: the bot's sigil, who is speaking, and — when
/// the block is a live one — the activity mark at the line's right end. Shared by the
/// scene path (a hand-built entry with an id) and the wired path (the daemon's stream,
/// which has no entry id yet). The body under this line starts at the same left edge as
/// the sigil, not under the name.
fn activity_line(key: &str, author: Option<&str>, bot_id: Option<&str>, live: bool, running: bool) -> El {
    let mut line = row()
        .key(format!("{key}-attribution"))
        .w_full()
        .gap(7.0)
        .center_y();
    if let Some(id) = bot_id {
        line = line.child(crate::sigil::sigil(id).key(format!("{key}-sigil")));
    }
    line = line.child(
        text(author.unwrap_or("the captain"))
            .key(format!("{key}-author"))
            .font(theme::SMALL)
            .color(theme::muted())
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
    );
    if live {
        let mut mark = canvas_with(move |size, _scale| {
            let [width, height] = size;
            let radius = width.min(height) * 0.5;
            Shape::new().fill(disc(width * 0.5, height * 0.5, radius), theme::muted())
        })
        .key(format!("{key}-mark"))
        .w(5.0)
        .h(5.0)
        .shrink();
        if running {
            // A breath, not a blink: the loop eases the mark's opacity between nearly-there
            // and full, the way a person's own composer caret never snaps.
            mark = mark.looping(LoopSpec::opacity(1.4, 0.0, 0.35, 1.0));
        }
        line = line.child(mark);
    }
    line
}

/// The block the engine is writing, from `/live`: the captain's attribution with the
/// breathing mark, the words so far, and the tool calls in flight as a tool block each.
///
/// The wire names the entry this turn is writing into, and the store writes the same words
/// under that id, so the block carries the entry's own keys: what streams and what settles
/// are one block — same key, same width, same place — and the mark is the only thing that
/// stops. A daemon that names no entry falls back to keys of the live row's own.
fn live_block(s: &State, row: &crate::state::LiveRow) -> El {
    let captain = s.shown_captain();
    let author = captain.map(|captain| captain.name.clone());
    let bot_id = captain.map(|captain| captain.id.clone());
    let base = if row.entry.is_empty() {
        "live-row".to_string()
    } else {
        format!("entry-{}", row.entry)
    };
    let mut block = col()
        .key(base.clone())
        .w_full()
        .child(activity_line(&base, author.as_deref(), bot_id.as_deref(), true, row.running));
    let mut followed = false;
    if !row.text.trim().is_empty() {
        // The words sit where the stored entry's first part sits, under the same key.
        let key = if row.entry.is_empty() {
            format!("{base}-text")
        } else {
            format!("part-{}-0", row.entry)
        };
        block = block.child(
            text(row.text.clone())
                .key(key)
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap()
                .mt(theme::ATTR_GAP),
        );
        followed = true;
    }
    for (index, tool) in row.tools.iter().enumerate() {
        let line = if tool.name.is_empty() {
            tool.summary.clone()
        } else {
            format!("{} · {}", tool.name, tool.summary)
        };
        let key = if tool.call.is_empty() {
            format!("live-tool-{index}")
        } else {
            format!("live-tool-{}", tool.call)
        };
        let opened = !tool.call.is_empty() && s.live_expanded(&tool.call);
        let gap = if followed { theme::PART_GAP } else { theme::ATTR_GAP };
        followed = true;
        block = block.child(match (opened, s.live_output(&tool.call)) {
            // Opened and answered: the whole output, grown in place beside the tail's top.
            (true, Some(output)) => crate::parts::live_tool(
                &key,
                &tool.call,
                &line,
                output,
                tool.lines.max(output.len()),
                true,
                true,
            ),
            // Opened and still asking: the tail stays, and the count says what is coming.
            _ => crate::parts::live_tool(
                &key,
                &tool.call,
                &line,
                &tool.tail,
                tool.lines,
                opened,
                !tool.call.is_empty(),
            ),
        }.mt(gap));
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

/// The composer's own quiet line, under the field and inside the column: how much of the
/// session's window has been used, and how many of the person's messages wait for the
/// captain's next turn. There is no header to hang these on, so they belong to the
/// composer — the one place a person already glances before they act. Muted and one line;
/// the number is the alarm, never a colour.
fn live_meta(s: &State) -> Option<El> {
    let shown = s.shown_thread()?;
    let mut words = Vec::new();
    if let Some(percent) = shown.live.context_percent {
        words.push(format!("Context {percent}%"));
    }
    if shown.live.queued > 0 {
        words.push(format!("{} queued", shown.live.queued));
    }
    if words.is_empty() {
        return None;
    }
    Some(
        text(words.join(" · "))
            .key("composer-meta")
            .font(theme::SMALL)
            .color(theme::muted())
            .w(theme::MEASURE)
            .pl(14.0)
            .wrap(),
    )
}

/// The composer: a field on the raised step, the width of the reading column and centred on
/// it, with the send control inside its right edge. No border, no box — it belongs to the
/// column, and under it runs the one meta line the engine's own state earns.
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

    let wide = matches!(s.page, Page::Home | Page::Triage);
    let field_row = row()
        .key("composer-field")
        .gap(10.0)
        .center_y()
        .pl(14.0)
        .pr(6.0)
        .py(7.0)
        .radius(theme::RADIUS_FIELD)
        .fill(theme::raised())
        .child(field)
        .child(send);
    let field_row = if wide { field_row.w_full() } else { field_row.w(theme::MEASURE) };
    let content = col()
        .key("composer-column")
        .shrink()
        .gap(8.0)
        .children(error_strip(s))
        .child(field_row)
        .children(live_meta(s));
    let content = if wide { content.w_full() } else { content.w(theme::MEASURE) };
    let outer = row()
        .key("composer")
        .w_full()
        .shrink()
        .pb(24.0)
        .child(content);
    if wide { outer.px(theme::MARGIN) } else { outer.justify_center() }
}

/// A bot's own page: its name, the kind it is, and its charter — the one paragraph that says
/// who the person is about to talk to. A bot with a thread never lands here (its name opens
/// the conversation); this is the page of a bot that has been created and not yet spoken to,
/// and the charter is the content: the page teaches, it does not apologise for being empty.
fn bot_page(s: &State, id: &str) -> El {
    let Some(bot) = s.bot(id) else {
        return col().key("bot-page").w_full();
    };
    let kind = match (&bot.project, bot.kind) {
        (Some(project), crate::state::BotKind::Project) => {
            format!("{} · owns {}", bot.kind.label(), s.project_name(project))
        }
        (Some(project), _) => format!("{} · {}", bot.kind.label(), s.project_name(project)),
        (None, kind) => kind.label().to_string(),
    };
    let mut body = col()
        .key("bot-column")
        .w(theme::MEASURE)
        .pt(32.0)
        .pb(16.0)
        .gap(0.0)
        .child(
            text(bot.name.clone())
                .key("bot-page-name")
                .font(theme::HEADING)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(
            text(kind)
                .key("bot-page-kind")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
                .wrap(),
        )
        .child(
            text(bot.charter.clone())
                .key("bot-page-charter")
                .font(theme::LEAD)
                .color(theme::text())
                .pt(18.0)
                .w_full()
                .wrap(),
        )
        .child(
            text("Say something and this becomes the conversation.")
                .key("bot-page-prompt")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(18.0)
                .w_full()
                .wrap(),
        );
    let bot_id = id.to_string();
    body = body.child(
        text("Draw avatar")
            .key("bot-page-avatar-generate")
            .font(theme::SMALL)
            .color(theme::muted())
            .pt(18.0)
            .on_press(move |state: &mut State| state.generate_avatar(&bot_id)),
    );
    if let Some(error) = s.avatar_errors.get(id) {
        body = body.child(
            text(error.clone())
                .key("bot-page-avatar-error")
                .font(theme::SMALL)
                .color(theme::danger())
                .pt(8.0)
                .w_full()
                .wrap(),
        );
    }
    col()
        .key("bot-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::ground())
        .child(
            col()
                .key("bot-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(column(vec![body])),
        )
        .child(composer(s))
}

fn home(s: &State) -> El {
    let mut body = col()
        .key("home-column")
        .w_full()
        .px(theme::MARGIN)
        .pt(32.0)
        .pb(16.0);
    body = body.child(col().key("home-dashboard").w_full()
        .child(work_contents(s)));
    col()
        .key("mission-home")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(col().key("mission-home-scroll").w_full().grow(1.0).shrink().min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false }).child(body))
        .child(composer(s))
}

fn project_control(s: &State) -> El {
    let mut control = col().key("rail-project-control").w_full().px(16.0).pb(8.0)
        .child(row().key("home-add-project").py(8.0).role("button")
            .label("Add a project").focusable(true).tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| { s.dismiss_error(); s.add_project_open = true; })
            .on_key(|s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                    s.dismiss_error(); s.add_project_open = true; true
                } else { false }
            }).child(text("Add a project").font(theme::SMALL).color(theme::muted())));
    if let Some(folder) = &s.project_created_folder {
        control = control.child(text(format!("Project added at {folder}")).key("project-created")
            .font(theme::SMALL).color(theme::muted()).pt(8.0).w_full().wrap());
    }
    control
}

fn project_modal(s: &State) -> El {
    let mut card = col().key("project-modal").w(520.0).shrink().padding(24.0).gap(0.0)
        .radius(theme::RADIUS_CONTROL).fill(theme::raised()).border(0.5, theme::line())
        .child(text("Add a project").key("project-modal-title").font(theme::TITLE).color(theme::text()))
        .child(text("GitHub repository").font(theme::SMALL).color(theme::muted()).pt(20.0))
            .child(text_input(&s.project_repo, theme::BODY).key("project-repo").label_static("GitHub repository")
                .single_line().autofocus().w_full().h(36.0).color(theme::text()).placeholder("owner/repo", theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::line()).focus_border(theme::accent())
                .on_edit(|s: &mut State| &mut s.project_repo))
            .child(text("Or local folder").font(theme::SMALL).color(theme::muted()).pt(16.0))
            .child(text_input(&s.project_folder, theme::BODY).key("project-folder").label_static("Local folder")
                .single_line().w_full().h(36.0).color(theme::text()).placeholder("/absolute/path", theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::line()).focus_border(theme::accent())
                .on_edit(|s: &mut State| &mut s.project_folder));
    if let Some(error) = &s.error {
        card = card.child(text(error.clone()).key("project-add-error").font(theme::SMALL)
            .color(theme::danger()).pt(12.0).w_full().wrap());
    }
    card = card.child(row().key("project-modal-actions").pt(20.0).gap(16.0).center_y()
            .child(row().key("project-add-submit").px(12.0).py(8.0).fill(theme::panel())
                .radius(theme::RADIUS_CONTROL).role("button").label("Add project")
                .focusable(true).tab_always(true).focus_fill(theme::ground()).no_focus_ring()
                .on_press(|s: &mut State| s.add_project())
                .on_key(|s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                        s.add_project(); true
                    } else { false }
                }).child(text(if s.project_adding { "Adding…" } else { "Add project" }).font(theme::LABEL).color(theme::text())))
            .child(row().key("project-add-cancel").px(8.0).py(8.0).role("button").label("Cancel")
                .focusable(true).tab_always(true).focus_fill(theme::panel()).no_focus_ring()
                .on_press(|s: &mut State| s.add_project_open = false)
                .on_key(|s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                        s.add_project_open = false; true
                    } else { false }
                }).child(text("Cancel").font(theme::LABEL).color(theme::muted()))));
    row().key("project-modal-layer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .justify_center().center_y().fill(theme::ground().alpha(0.6))
        .modal(true, |s: &mut State| s.add_project_open = false)
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Escape) {
                s.add_project_open = false;
                true
            } else { false }
        })
        .child(card)
}

fn work_contents(s: &State) -> El {
    let mut body = col().key("work-column").w_full().pb(24.0);
    if s.snapshot.home.projects.is_empty() {
        body = body.child(text("Work and sessions").font(theme::TITLE).color(theme::text()))
            .child(text("No projects yet.").font(theme::BODY).color(theme::muted()).pt(16.0));
    }
    for (project_index, project) in s.snapshot.home.projects.iter().enumerate() {
        body = body.child(text(project.name.clone()).key(format!("work-project-{}", project.id))
            .font(theme::TITLE).color(theme::text()).pt(if project_index == 0 { 0.0 } else { 32.0 }).w_full().wrap());
        if project.issues.is_empty() {
            body = body.child(text("No open issues.").font(theme::SMALL).color(theme::muted()).pt(16.0));
        }
        for issue in &project.issues {
            body = body.child(row().key(format!("work-issue-{}", issue.id)).w_full().pt(16.0).gap(12.0).center_y()
                .child(text(issue.title.clone()).font(theme::BODY).color(theme::text()).grow(1.0).min_w(0.0).wrap())
                .child(text(match issue.status.as_str() {
                    "todo" => "Todo",
                    "in_progress" => "In progress",
                    "in_review" => "In review",
                    "done" => "Done",
                    "canceled" => "Canceled",
                    other => other,
                }.to_string()).font(theme::SMALL).color(theme::muted()).w(100.0))
                .child(text(issue.assignee.as_deref().map(|id| {
                    s.bot(id).map(|bot| bot.name.as_str()).unwrap_or(id)
                }).unwrap_or("Unassigned").to_string()).font(theme::SMALL).color(theme::muted()).w(140.0).truncate_middle())
                .child(text(if issue.dispatch_running { "Working" } else { "Not running" })
                    .font(theme::SMALL).color(theme::muted()).w(85.0)));
            if let Some(pull) = &issue.pull_request {
                body = body.child(text(pull.clone()).font(theme::SMALL).color(theme::muted()).pt(4.0).w_full().wrap());
            }
            for suggestion in s.snapshot.home.suggestions.iter()
                .filter(|suggestion| suggestion.project == project.id && suggestion.issue == issue.id) {
                let Some(ask) = s.snapshot.asks.iter().find(|ask| ask.id == suggestion.ask) else { continue };
                let mut line = col().key(format!("work-suggestion-{}", ask.id)).w_full().pt(8.0)
                    .child(text(ask.question.clone()).font(theme::SMALL).color(theme::muted()).w_full().wrap());
                if suggestion.kind == "failing_check" {
                    line = line.child(text("From the last recorded poll.").font(theme::SMALL).color(theme::muted()).w_full().wrap());
                }
                if let Some(resolution) = ask.resolution_line() {
                    line = line.child(text(resolution).font(theme::SMALL).color(theme::muted()).pt(4.0));
                } else {
                    let mut options = row().gap(14.0).pt(4.0);
                    for (index, option) in ask.options.iter().enumerate() {
                        let id = ask.id.clone();
                        let value = option.clone();
                        let key_id = id.clone();
                        let key_value = value.clone();
                        options = options.child(row().key(format!("work-answer-{}-{index}", ask.id))
                            .role("button").label(option.clone()).focusable(true).tab_always(true)
                            .focus_ring(1.0, 2.0, theme::accent())
                            .on_press(move |s: &mut State| s.answer_suggestion(&id, &value))
                            .on_key(move |s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                                if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                                    s.answer_suggestion(&key_id, &key_value); true
                                } else { false }
                            })
                            .child(text(option.clone()).font(theme::SMALL).color(theme::muted())));
                    }
                    line = line.child(options);
                }
                body = body.child(line);
            }
        }
    }
    body = body.child(text("Sessions").font(theme::HEADING).color(theme::text()).pt(32.0));
    if s.snapshot.home.threads.is_empty() {
        body = body.child(text("No sessions yet.").font(theme::SMALL).color(theme::muted()).pt(16.0));
    } else {
        for brief in &s.snapshot.home.threads {
            let id = brief.id.clone();
            let keyboard_id = id.clone();
            let name = s.bot(&brief.bot).map(|bot| bot.name.clone()).unwrap_or_else(|| brief.bot.clone());
            let avatar = match s.avatars.get(&brief.bot) {
                Some((_, image)) if image.size().is_some() => el().size(20.0, 20.0)
                    .radius(10.0).pixels_fit(image.pixels(), rune::SurfaceFit::Fill).shrink(),
                _ => crate::sigil::sigil(&brief.bot),
            };
            body = body.child(row().key(format!("work-thread-{}", brief.id)).w_full().px(12.0).py(8.0).gap(10.0).center_y()
                .role("button").label(name.clone()).focusable(true).tab_always(true)
                .hover_fill(theme::raised()).focus_fill(theme::raised())
                .focus_ring(1.0, 2.0, theme::accent()).radius(theme::RADIUS_CONTROL)
                .on_press(move |s: &mut State| { s.thread = id.clone(); s.goto(Page::Thread); })
                .on_key(move |s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                        s.thread = keyboard_id.clone(); s.goto(Page::Thread); true
                    } else { false }
                })
                .child(avatar).child(text(name).font(theme::BODY).color(theme::text())));
        }
    }
    body
}

fn work(s: &State) -> El {
    let body = col().w_full().px(theme::MARGIN).pt(32.0)
        .children(error_strip(s))
        .child(work_contents(s));
    col().key("work").w_full().grow(1.0).min_h(0.0).fill(theme::panel())
        .child(col().w_full().grow(1.0).shrink().min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false }).child(body))
}

fn triage(s: &State) -> El {
    let body = col().key("triage-column").w_full().px(theme::MARGIN).pt(32.0)
        .child(text("Triage a new issue").font(theme::HEADING).color(theme::text()))
        .child(text("Describe the issue to monkey.").font(theme::BODY).color(theme::muted()).pt(16.0));
    col().key("triage").w_full().grow(1.0).min_h(0.0).fill(theme::panel())
        .child(col().w_full().grow(1.0).child(body))
        .child(composer(s))
}

fn activity(s: &State) -> El {
    // Nothing to show at all: the window says who it is rather than showing empty bands.
    // A daemon that failed to answer is not nothing — its error is the page.
    if s.snapshot.project.is_none() && s.snapshot.bots.is_empty() && s.error.is_none() {
        return empty_state(s);
    }
    let bands = &s.snapshot.home;
    let asks = s.asks_in_order();
    let changed = s.changed();
    let threads = s.threads_in_order();
    let wired = !(asks.is_empty()
        && changed.is_empty()
        && threads.is_empty()
        && bands.root_catch_up.is_empty());

    let mut body = col()
        .key("home-column")
        .w(theme::MEASURE)
        .pt(32.0)
        .pb(16.0)
        .gap(0.0);

    if wired {
        body = body.child(
            text(bands.root_catch_up.clone())
                .key("home-catchup")
                .font(theme::LEAD)
                .color(theme::text())
                .w_full()
                .wrap(),
        );

        // --- what needs you -------------------------------------------------
        let waiting = asks.len();
        let held_back = waiting.saturating_sub(theme::HOME_WAITING);
        body = body.child(
            text(if waiting == 0 {
                "NEEDS YOU — NOTHING".to_string()
            } else {
                "NEEDS YOU".to_string()
            })
            .key("home-waiting-caption")
            .font(theme::CAPTION)
            .color(theme::muted())
            .pt(20.0),
        );
        if waiting > 0 {
            // The one thing every row in this band has in common, said once.
            body = body.child(
                text("Answering keeps the record where the question was.")
                    .key("home-waiting-note")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .pt(6.0)
                    .w_full()
                    .wrap(),
            );
        }
        let mut needs_rows = col().key("home-waiting").w_full().gap(10.0);
        for ask in asks.iter().take(theme::HOME_WAITING) {
            needs_rows = needs_rows.child(ask_row(s, ask));
        }
        if held_back > 0 {
            needs_rows = needs_rows.child(
                text(format!("and {held_back} more waiting on you"))
                    .key("home-ask-more")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full(),
            );
        }
        body = body.child(needs_rows.pt(10.0));

        // --- what changed ---------------------------------------------------
        body = body.child(
            text("WHAT CHANGED")
                .key("home-changed-caption")
                .font(theme::CAPTION)
                .color(theme::muted())
                .pt(20.0),
        );
        let mut changed_rows = col().key("home-changed").w_full().gap(8.0);
        for row in changed.iter().take(theme::HOME_ROWS) {
            changed_rows = changed_rows.child(changed_row(row));
        }
        if changed.len() > theme::HOME_ROWS {
            changed_rows = changed_rows.child(
                text(format!(
                    "and {} more since you were here",
                    changed.len() - theme::HOME_ROWS
                ))
                .key("home-changed-more")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full(),
            );
        }
        body = body.child(changed_rows.pt(10.0));

        // --- the conversations ----------------------------------------------
        body = body.child(
            text("THREADS")
                .key("home-threads-caption")
                .font(theme::CAPTION)
                .color(theme::muted())
                .pt(20.0),
        );
        let mut thread_rows = col().key("home-threads").w_full().gap(8.0);
        for brief in threads {
            thread_rows = thread_rows.child(thread_row(s, brief));
        }
        body = body.child(thread_rows.pt(10.0));
    } else {
        // A daemon with no `/home`: the rows the window can still read, in the order it has
        // always drawn them — the engine's asks, a plan at its gate, what a captain filed.
        let waiting: Vec<(&'static str, String)> = s.waiting();
        let held_back = waiting.len().saturating_sub(theme::HOME_WAITING);
        let mut waiting_rows = col().key("home-waiting").w_full().gap(4.0);
        for (index, (kind, row_id)) in waiting.into_iter().take(theme::HOME_WAITING).enumerate() {
            if let Some(ask) = s
                .snapshot
                .asks
                .iter()
                .find(|ask| ask.id == row_id || ask.question == row_id)
            {
                waiting_rows = waiting_rows.child(ask_row(s, ask));
            } else {
                let quoted = row_id.clone();
                waiting_rows = waiting_rows.child(
                    col()
                        .key(format!("home-ask-{index}"))
                        .w_full()
                        .child(
                            text(row_id)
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
        let running: Vec<String> = s.running();
        let mut running_rows = col().key("home-running").w_full().gap(6.0);
        for (index, title) in running.iter().take(theme::HOME_ROWS).enumerate() {
            running_rows = running_rows.child(
                text(title.clone())
                    .key(format!("home-run-{index}"))
                    .font(theme::BODY)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            );
        }
        body = body
            .child(
                text(s.catchup())
                    .key("home-catchup")
                    .font(theme::LEAD)
                    .color(theme::text())
                    .w_full()
                    .wrap(),
            )
            .child(
                text("NEEDS YOU")
                    .key("home-waiting-caption")
                    .font(theme::CAPTION)
                    .color(theme::muted())
                    .pt(20.0),
            )
            .child(waiting_rows.pt(10.0));
        if !running.is_empty() {
            body = body
                .child(
                    text("STILL RUNNING")
                        .key("home-running-caption")
                        .font(theme::CAPTION)
                        .color(theme::muted())
                        .pt(20.0),
                )
                .child(running_rows.pt(10.0));
        }
    }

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

/// A proposal, in the ask's own grammar: the name the bot would carry as the headline, in
/// cream; the charter it would hold as body prose under it; and the citations that make it
/// worth believing, muted, the first three in the open and the rest behind one quiet count.
/// The verbs sit where an ask's answers sit — Accept on the raised step with cream ink,
/// Decline as quiet text. Banana is nowhere here: it belongs to send, the open item's mark
/// and focus.
///
/// The decision does not move the block: the ask keeps its place and says in one muted line
/// what became of the bot. A decline is a decision like any other, never the error ink.
fn proposal_ask(s: &State, ask: &AskView, proposal: &crate::state::ProposalView) -> El {
    let open = ask.resolution == crate::state::AskResolution::Open;
    let at = |suffix: &str| format!("proposal-{}-{suffix}", proposal.id);
    let mut block = col()
        .key(format!("proposal-{}", proposal.id))
        .w_full()
        .gap(2.0)
        .child(
            text(proposal.name.clone())
                .key(at("name"))
                .font(theme::HEADING)
                .color(if open { theme::text() } else { theme::muted() })
                .w_full()
                .wrap(),
        );
    if !proposal.charter.trim().is_empty() {
        block = block.child(
            text(proposal.charter.clone())
                .key(at("charter"))
                .font(theme::BODY)
                .color(theme::muted())
                .pt(2.0)
                .w_full()
                .wrap(),
        );
    }
    let more_key = at("more");
    let expanded = s.tool_expanded(&more_key);
    let folded = if expanded {
        proposal.evidence.len()
    } else {
        proposal.evidence.len().min(theme::EVIDENCE_FOLD)
    };
    if folded > 0 {
        let mut rows = col().key(at("evidence")).w_full().gap(3.0).pt(6.0);
        for (index, citation) in proposal.evidence.iter().take(folded).enumerate() {
            rows = rows.child(citation_row(s, proposal, index, citation));
        }
        if proposal.evidence.len() > theme::EVIDENCE_FOLD {
            let label = if expanded {
                "Show less".to_string()
            } else {
                format!("+{} more", proposal.evidence.len() - theme::EVIDENCE_FOLD)
            };
            rows = rows.child(quiet_action(&more_key, &label));
        }
        block = block.child(rows);
    }
    match ask.resolution_line() {
        None => block.child(
            row()
                .key(at("verbs"))
                .w_full()
                .pt(8.0)
                .gap(14.0)
                .center_y()
                .child(ask_verb(&at("accept"), "Accept", "Accept", &ask.id, true))
                .child(ask_verb(&at("decline"), "Decline", "Decline", &ask.id, false)),
        ),
        Some(line) => block.child(
            text(line)
                .key(at("record"))
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
                .wrap(),
        ),
    }
}

/// One citation: the words as they were written there, muted, with where they were said
/// reduced to a clock — the conversation's own line, and the clock, when it is another one.
/// A person never reads an id.
fn citation_row(
    s: &State,
    proposal: &crate::state::ProposalView,
    index: usize,
    citation: &crate::state::CitationView,
) -> El {
    let key = format!("proposal-{}-evidence-{index}", proposal.id);
    let mut line = row()
        .key(key.clone())
        .w_full()
        .gap(12.0)
        .items_start()
        .child(
            text(citation.line.clone())
                .key(format!("{key}-line"))
                .font(theme::SMALL)
                .color(theme::muted())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    let source = s.citation_source(citation);
    if !source.is_empty() {
        line = line.child(
            text(source)
                .key(format!("{key}-source"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink()
                .min_w(0.0)
                .max_w(180.0)
                .truncate_middle(),
        );
    }
    line
}

/// A verb in an ask's row: Accept on the raised step with cream ink, Decline as quiet text.
/// Both are focusable controls carrying the one accent as a focus ring — the same ring the
/// window's other text actions have, and the only banana either of them wears.
fn ask_verb(key: &str, label: &str, verb: &str, ask: &str, raised: bool) -> El {
    let action = (ask.to_string(), verb.to_string());
    let typed = action.clone();
    let mut control = row()
        .key(key.to_string())
        .shrink()
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.answer_ask(&action.0, &action.1))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(v) if v == " ")
            {
                s.answer_ask(&typed.0, &typed.1);
                true
            } else {
                false
            }
        });
    control = if raised {
        control
            .h(26.0)
            .px(12.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(theme::raised())
    } else {
        control.py(3.0).pr(6.0)
    };
    control.child(
        text(label.to_string())
            .key(format!("{key}-label"))
            .font(theme::LABEL)
            .color(if raised { theme::text() } else { theme::muted() }),
    )
}

/// One row of the changed band: a bot's catch-up, a dispatch in flight, or a plan at its
/// gate — the news first, then the who and the when in one quiet line.
fn changed_row(row: &crate::state::ChangedRow) -> El {
    use crate::state::ChangedRow;
    let (key, line, who) = match row {
        ChangedRow::Bot(catch) => (
            format!("changed-bot-{}", catch.bot),
            catch.catch_up.clone(),
            match catch.updated_at.as_str() {
                "" => catch.name.clone(),
                at => format!("{} · {at}", catch.name),
            },
        ),
        ChangedRow::Dispatch(dispatch) => (
            format!("changed-dispatch-{}", dispatch.id),
            dispatch.assignment.clone(),
            match dispatch.cost.as_str() {
                "" => format!("{} · {}", dispatch.state, dispatch.at),
                cost => format!("{} · {} · {cost}", dispatch.state, dispatch.at),
            },
        ),
        ChangedRow::Plan(plan) => (
            format!("changed-plan-{}", plan.plan),
            format!("{} — at its gate", plan.title),
            format!("gate {}", plan.gate),
        ),
    };
    col()
        .key(key)
        .w_full()
        .gap(1.0)
        .child(
            text(line)
                .key(format!("{}-line", row_key(row)))
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(
            text(who)
                .key(format!("{}-meta", row_key(row)))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
}

fn row_key(row: &crate::state::ChangedRow) -> String {
    use crate::state::ChangedRow;
    match row {
        ChangedRow::Bot(catch) => format!("changed-bot-{}", catch.bot),
        ChangedRow::Dispatch(dispatch) => format!("changed-dispatch-{}", dispatch.id),
        ChangedRow::Plan(plan) => format!("changed-plan-{}", plan.plan),
    }
}

/// One conversation: the bot's name and the last thing said in it, openable. The status
/// glyph is the same one the rail draws, so a conversation reads the same in both places.
fn thread_row(s: &State, brief: &crate::state::ThreadBrief) -> El {
    let name = s
        .bot(&brief.bot)
        .map(|bot| bot.name.clone())
        .unwrap_or_else(|| brief.bot.clone());
    let id = brief.id.clone();
    row()
        .key(format!("home-thread-{}", brief.id))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(turn_glyph(&format!("home-thread-{}-turn", brief.id), brief.status))
        .child(
            col()
                .key(format!("home-thread-{}-text", brief.id))
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(name)
                        .key(format!("home-thread-{}-name", brief.id))
                        .font(theme::BODY)
                        .color(if s.page == Page::Thread && s.shown_thread_id() == brief.id {
                            theme::text()
                        } else {
                            theme::muted().mix(theme::text(), 0.7)
                        })
                        .w_full()
                        .truncate_middle(),
                )
                .child(
                    text(match brief.last_at.as_str() {
                        "" => brief.last_text.clone(),
                        at => format!("{at} · {}", brief.last_text),
                    })
                    .key(format!("home-thread-{}-last", brief.id))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .truncate_middle(),
                ),
        )
        .on_press(move |s: &mut State| {
            s.thread = id.clone();
            s.goto(Page::Thread);
        })
}

/// One ask the engine has put to the person, as one row: the question at body size, its
/// detail one line of code, and its options inline as quiet text actions — never a card, a
/// modal, or a banner, and no colour for the asking: accent belongs to the send control, the
/// open item's mark and focus, so the ask earns its attention by being the first thing in the
/// list, not by shouting.
///
/// Answering happens two ways: an option's own words, tapped; or the person's own words,
/// typed — pressing the question quotes it into the composer on the conversation the ask
/// belongs to. Once answered the row keeps its exact place and its record — "Approved ·
/// bash · 10:14", "Denied · 10:14", or the person's own words in quotes — because what the
/// person allowed is their memory of this conversation, and a row that vanished would erase
/// it.
///
/// One ask is a bot Monkey proposes. It reads in the same place and the same rhythm, with its
/// own content: the name it would carry, the charter, and the citations behind it.
fn ask_row(s: &State, ask: &AskView) -> El {
    if let Some(proposal) = &ask.proposal {
        return proposal_ask(s, ask, proposal);
    }
    let mut block = col()
        .key(format!("ask-{}", ask.id))
        .w_full()
        .gap(2.0);
    let question = ask.question.clone();
    let thread = ask.thread.clone();
    block = block.child(
        text(ask.question.clone())
            .key(format!("ask-{}-question", ask.id))
            .font(theme::BODY)
            .color(if ask.resolution == crate::state::AskResolution::Open {
                theme::text()
            } else {
                theme::muted()
            })
            .w_full()
            .wrap()
            .on_press(move |s: &mut State| s.answer_in_thread(&question, &thread)),
    );
    if let Some(detail) = &ask.detail {
        block = block.child(
            text(detail.clone())
                .key(format!("ask-{}-detail", ask.id))
                .font(theme::CODE)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    if let Some(line) = ask.resolution_line() {
        block = block.child(
            text(line)
                .key(format!("ask-{}-resolution", ask.id))
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(2.0)
                .w_full()
                .wrap(),
        );
    } else {
        let mut options = row()
            .key(format!("ask-{}-options", ask.id))
            .w_full()
            .pt(2.0)
            .gap(14.0)
            .center_y();
        for (index, option) in ask.options.iter().enumerate() {
            let id = ask.id.clone();
            let answer = option.clone();
            options = options.child(
                text(option.clone())
                    .key(format!("ask-{}-opt-{index}", ask.id))
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .py(3.0)
                    .pr(6.0)
                    .wrap()
                    .on_press(move |s: &mut State| s.answer_ask(&id, &answer)),
            );
        }
        if ask.options.is_empty() {
            options = options.child(
                text("reply to rule on it")
                    .key(format!("ask-{}-meta", ask.id))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .py(3.0)
                    .w_full()
                    .wrap(),
            );
        }
        block = block.child(options);
    }
    block
}

/// The command palette: the one floating layer, centred over the column.
fn palette(s: &State) -> El {
    let Some(palette) = &s.palette else {
        return col();
    };
    let items = palette.items(&s.snapshot.captains, s.places());
    // The first captain, when the places are also showing: a breath before it, so the
    // destinations read as their own group and Settings is the first thing the eye finds.
    let first_talk = items.iter().position(|command| command.is_talk());
    let grouped = first_talk.is_some_and(|at| at > 0);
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
            .fill(if selected { theme::raised() } else { theme::clear() })
            .hover_fill(theme::raised())
            .on_press(move |s: &mut State| {
                if let Some(palette) = &mut s.palette {
                    palette.selected = index;
                }
                s.run_palette();
            });
        if grouped && first_talk == Some(index) {
            item = item.mt(10.0);
        }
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
