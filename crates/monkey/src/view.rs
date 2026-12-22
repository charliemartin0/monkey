//! The window as Capy's thread: chrome nearly invisible, one centred reading column,
//! text as the only ornament.
//!
//! No header bar and no borders on the chrome: the rail is a whisper on the ground, the page
//! is the window itself with one centred column of prose in it, and the composer belongs to
//! the column — the same width, the same centre. Who is speaking is an attribution line,
//! never a badge or a card: the person's is "You" in text ink, with no sigil; the bot's leads
//! with its own sigil and a muted name. The body stays text ink on the one column edge.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{
    Align, AutoComplete, Cx, El, GrowthSpec, HasPopup, LineCap, LoopSpec, ScrollSpec, Shape, Side, Transition,
    canvas_with, col, el, row, text, text_input,
};

use crate::state::short_issue_id;
use crate::state::{
    AskView, CaptainView, ComposerSuggestion, ComposePicker, CompletedIssue, EntryView,
    HomePullStatus, IssueDispatchChip, IssuePriority, IssuePullChip, IssueThreadChip,
    IssueView, Page, PartView, PrIssueRef, PropertyKind,
    PropertyTarget, PullCheckView, PullCommentKind, PullCommentView, PullGroup, PullListView,
    PullListRow, PullOverviewView, PullPane, PullRepoRow, PullState, PullVerdict, State,
    StateGlyph, Status, ThreadView, ToastKind, TurnState, UpdateNotice,
};
use crate::theme;

/// A disclosure's fold: Rune's snap spring (0.25 s, no bounce) — ease-out and interruptible,
/// with a soft feather while its edge moves.
const FOLD_FEATHER: f32 = 12.0;
/// The word fade Rune's streaming edge uses: new thought words ease in over a tenth of a second.
const WORD_FADE: f32 = rune::edge::FEATHER.word_fade;
/// A transcript row's height before it has ever been mounted and measured: the donor timeline's
/// 60-point fallback, close to a signed line of prose.
const TRANSCRIPT_ROW_ESTIMATE: f32 = 60.0;
/// How much of the timeline stays mounted beyond the viewport, in viewports: one viewport of
/// overscan on each side keeps a fling from showing blank space without laying out the thread.
const TRANSCRIPT_OVERSCAN: f32 = 1.0;
/// How close the viewport may come to the mounted window's edge before the window moves. Half
/// a viewport leaves headroom without making every small wheel step commit.
const TRANSCRIPT_OVERSCAN_EDGE: f32 = 0.5;
/// How far above the transcript's bottom the jump-to-latest control sits: clear of the
/// viewport's 20-point edge fade under it and the composer below it.
const JUMP_BOTTOM: f32 = 28.0;
/// The Copy control's fixed width: wide enough for "Copied", so the label swap moves neither
/// the attribution's name nor the row's height.
const COPY_WIDTH: f32 = 50.0;
const REPLY_WIDTH: f32 = 44.0;
/// The unread badge's reserved slot: wide enough for "99+", so a badge appearing or clearing
/// moves neither the row's height nor the name beside it, and a count never wraps.
const UNREAD_SLOT_W: f32 = 28.0;
const UNREAD_SLOT_H: f32 = 18.0;
/// The composer suggestion rows: their height and gap, and how many rows show before the
/// list scrolls the keyboard-highlighted row into view.
const SUGGESTION_ROW_H: f32 = 28.0;
const SUGGESTION_GAP: f32 = 2.0;
const SUGGESTION_VISIBLE_ROWS: usize = 6;
/// The palette's rows: height and gap, each section's muted label row, the breath between
/// sections, the list's bottom air, and the tallest list before it scrolls the selected row
/// into view.
const PALETTE_ROW_H: f32 = 30.0;
const PALETTE_GAP: f32 = 2.0;
const PALETTE_SECTION_H: f32 = 26.0;
const PALETTE_GROUP_GAP: f32 = 10.0;
const PALETTE_PAD_BOTTOM: f32 = 8.0;
const PALETTE_MAX_H: f32 = 320.0;
const PALETTE_W: f32 = 720.0;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.set_view_reduced_motion(cx.is_reduced_motion());
    cx.help_look(theme::help_look());
    if let Some(flow) = &s.setup {
        let health = if !flow.rerun && flow.step == crate::onboarding::Step::Engine {
            Some(crate::doctor::onboarding_section(s))
        } else {
            None
        };
        let mut screen = crate::onboarding::view_for::<State>(flow, health);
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
            .child(title_bar(s))
            .children(update_strip(s))
            .children(daemon_banner(s))
            .child(page_with_sidebar(s, cx)),
    );
    if let Some(chip) = live_chip_layer(s) {
        screen = screen.child(chip);
    }
    if let Some(toast) = toast_layer(s) {
        screen = screen.child(toast);
    }
    if s.add_project_open {
        screen = screen.child(project_modal(s));
    } else if s.palette.is_some() {
        screen = screen.child(palette(s));
    } else if s.issue_compose.is_some() {
        screen = screen.child(issue_modal(s));
    } else if let Some(popover) = property_popover_layer(s) {
        screen = screen.child(popover);
    }
    screen
}

/// The one quiet toast: bottom-right of the active pane above the composer, or at the
/// bottom-right of the main pane on a page with no composer, on the popover surface with the
/// card radius, .14 outline and overlay shadow. The glyph names the kind (a success check, a
/// neutral mark or an error mark); the × control and Escape dismiss it, hover or focus pauses
/// its timer, and a newer confirmation replaces it. Under reduced motion the fade and slide
/// land at once.
fn toast_layer(s: &State) -> Option<El> {
    let toast = s.toast()?;
    let [ring, drop] = theme::overlay_shadow();
    let (enter, exit): (rune::Anim, rune::Anim) = if s.view_reduced_motion() {
        (rune::Anim::INSTANT, rune::Anim::INSTANT)
    } else {
        (theme::MOTION_BASE.into(), theme::MOTION_FAST.into())
    };
    let full_issues = matches!(s.page, Page::Home | Page::Thread)
        && s.issues_full
        && s.has_issue_surface();
    let on_composer = !full_issues
        && matches!(s.page, Page::Home | Page::Thread | Page::Triage | Page::Bot(_) | Page::BotInbox(_));
    let dismiss = row()
        .key("toast-dismiss")
        .size(22.0, 22.0)
        .shrink()
        .justify_center()
        .center_y()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label("Dismiss")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| {
            s.dismiss_toast();
        })
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.dismiss_toast();
                true
            } else {
                false
            }
        })
        .child(
            text("×")
                .key("toast-dismiss-label")
                .font(theme::LABEL)
                .color(theme::muted())
                .shrink(),
        );
    let toast_el = row()
            .key("toast")
            .min_h(40.0)
            .shrink()
            .pl(12.0)
            .pr(8.0)
            .py(8.0)
            .gap(9.0)
            .center_y()
            .radius(theme::RADIUS_CARD)
            .fill(theme::popover())
            .border(1.0, theme::border())
            .box_shadow(ring)
            .box_shadow(drop)
            .role("status")
            .live_region(rune::LiveRegion::Polite)
            .label(format!("{}: {}", toast.kind.label(), toast.message))
            .transition(Transition::offset(0.0, 8.0).combined(Transition::opacity()))
            .transition_motion(enter, exit)
            .on_hover_change(|s: &mut State, inside, tx| {
                if s.toast_hover(inside)
                    && let Some(remaining) = s.toast_remaining()
                {
                    tx.wake_after(remaining);
                }
            })
            .on_focus_within_change(|s: &mut State, within, tx| {
                if s.toast_focus(within)
                    && let Some(remaining) = s.toast_remaining()
                {
                    tx.wake_after(remaining);
                }
            })
            .child(toast_glyph(toast.kind))
            .child(
                text(toast.message.clone())
                    .key("toast-message")
                    .font(theme::LABEL)
                    .color(theme::text())
                    .shrink()
                    .max_w(340.0)
                    .wrap(),
            )
            .child(dismiss);
    Some(if on_composer {
        toast_el.anchored("composer-column", Side::Top, Align::End, 10.0)
    } else {
        toast_el.pin(None, None, Some(16.0), Some(16.0))
    })
}

/// The small kind mark beside a toast's words: success check, neutral dot, or error mark.
fn toast_glyph(kind: ToastKind) -> El {
    let (glyph, ink) = match kind {
        ToastKind::Success => ("✓", theme::success()),
        ToastKind::Neutral => ("•", theme::muted()),
        ToastKind::Danger => ("!", theme::danger()),
    };
    row()
        .key("toast-glyph-box")
        .w(14.0)
        .shrink()
        .justify_center()
        .center_y()
        .child(
            text(glyph)
                .key("toast-glyph")
                .label(kind.label().to_string())
                .font(theme::LABEL)
                .color(ink)
                .shrink(),
        )
}

/// The running/queued chip above the open conversation's composer: anchored out of flow so
/// it shifts neither the transcript nor the composer box. Its expanded detail sits above the
/// chip and names only the live state's real work rows and queued count. Under reduced motion
/// the grid mark is still.
fn live_chip_layer(s: &State) -> Option<El> {
    let chip = s.live_chip()?;
    let open = s.live_chip_open;
    let mut stack = col()
        .key("live-chip-stack")
        .shrink()
        .items_start()
        .gap(8.0);
    if open {
        let [ring, drop] = theme::overlay_shadow();
        let mut detail = col()
            .key("live-chip-detail")
            .w(380.0)
            .shrink()
            .padding(10.0)
            .gap(8.0)
            .radius(theme::RADIUS_CARD)
            .fill(theme::popover())
            .border(1.0, theme::border())
            .box_shadow(ring)
            .box_shadow(drop);
        for (index, item) in chip.details.iter().enumerate() {
            let mut line = col()
                .key(format!("live-chip-detail-{index}"))
                .w_full()
                .gap(2.0)
                .child(
                    text(item.label.clone())
                        .key(format!("live-chip-detail-{index}-label"))
                        .font(theme::SMALL)
                        .color(if item.meta.is_empty() { theme::muted() } else { theme::text() })
                        .w_full()
                        .wrap(),
                );
            if !item.meta.is_empty() {
                line = line.child(
                    text(item.meta.clone())
                        .key(format!("live-chip-detail-{index}-meta"))
                        .font(theme::SMALL)
                        .color(theme::muted_2())
                        .w_full()
                        .wrap(),
                );
            }
            detail = detail.child(line);
        }
        stack = stack.child(detail);
    }
    let active = chip.working || chip.running > 0;
    let label = if open {
        format!("Hide work detail — {}", chip.label)
    } else {
        format!("Show work detail — {}", chip.label)
    };
    stack = stack.child(
        row()
            .key("live-chip")
            .h(28.0)
            .shrink()
            .px(10.0)
            .gap(7.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .fill(theme::raised())
            .border(1.0, theme::line())
            .role("button")
            .label(label)
            .expanded(open)
            .focusable(true)
            .tab_always(true)
            .hover_fill(theme::popover())
            .hover_border(theme::border())
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| s.toggle_live_chip())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.toggle_live_chip();
                    true
                } else {
                    false
                }
            })
            .child(live_grid_spinner(s, active))
            .child(
                text(chip.label.clone())
                    .key("live-chip-label")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink(),
            )
            .child(live_chip_chevron(open)),
    );
    Some(stack.anchored("composer-column", Side::Top, Align::Start, 10.0))
}

/// The chip's small 3×3 grid mark: its active cell cycles through the nine cells when work is
/// running and motion is allowed; reduced motion holds one still brighter cell; a queued-only
/// state keeps the whole grid quiet.
fn live_grid_spinner(s: &State, active: bool) -> El {
    let reduced = s.view_reduced_motion();
    let mut grid = col()
        .key("live-chip-grid")
        .w(10.5)
        .h(10.5)
        .shrink()
        .gap(1.5);
    for row_index in 0..3usize {
        let mut line = row()
            .key(format!("live-chip-grid-row-{row_index}"))
            .w(10.5)
            .h(2.5)
            .shrink()
            .gap(1.5);
        for column_index in 0..3usize {
            let index = row_index * 3 + column_index;
            let cell = el()
                .key(format!("live-chip-grid-cell-{index}"))
                .size(2.5, 2.5)
                .shrink()
                .radius(0.6);
            let cell = if active && !reduced {
                cell.fill(theme::text())
                    .looping(LoopSpec::opacity(1.2, index as f64 * 0.12, 0.25, 1.0))
            } else if active && reduced {
                cell.fill(if index == 0 { theme::text() } else { theme::muted_3() })
            } else {
                cell.fill(theme::muted_3())
            };
            line = line.child(cell);
        }
        grid = grid.child(line);
    }
    grid
}

fn live_chip_chevron(open: bool) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let points = if open {
            vec![[x - 3.0, y + 1.8], [x, y - 2.2], [x + 3.0, y + 1.8]]
        } else {
            vec![[x - 3.0, y - 2.2], [x, y + 1.8], [x + 3.0, y - 2.2]]
        };
        Shape::new().stroke(points, 1.4, theme::muted())
    })
    .key("live-chip-chevron")
    .w(12.0)
    .h(12.0)
    .shrink()
}

/// The rail: the mark and the wordmark, then the conversations — a whisper of names on the
/// ground, one step below the conversation, with a hairline between them. The open item
/// carries the raised step and the accent mark.
fn rail(s: &State) -> El {
    let mut rows = col()
        .key("rail-rows")
        .w_full()
        .px(8.0)
        .pb(10.0)
        .gap(2.0);
    if s.snapshot.bots.is_empty() {
        for captain in &s.snapshot.captains {
            if s.is_root(&captain.id) {
                continue;
            }
            rows = rows.child(captain_row(s, captain));
            if s.expanded.iter().any(|known| known == &captain.id) {
                for issue in s.issues_of(&captain.id) {
                    rows = rows.child(issue_row(s, issue));
                }
            }
        }
    } else {
        for (bot, turn) in s.rail() {
            if s.is_root(&bot.id) {
                continue;
            }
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
        .child(row().w_full().py(8.0).justify_center().child(home_control(s)))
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
}

fn home_control(s: &State) -> El {
    let active = s.page == Page::Home;
    let root_turn = s
        .root_bot_id()
        .map(|id| s.turn_of(&id))
        .unwrap_or(TurnState::Idle);
    let root_unread = s
        .root_bot_id()
        .map(|id| s.bot_unread(&id))
        .unwrap_or_default();
    let mut control = row().key("home-link").size(36.0, 36.0).center_y().justify_center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { theme::raised() } else { theme::clear() })
        .hover_fill(theme::hover()).focus_ring(1.0, 2.0, theme::accent())
        .role("button").label(crate::attention::with_unread("Home", root_unread)).help("Home")
        .focusable(true).tab_always(true)
        .on_press(|s: &mut State| s.go_home())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.go_home();
                true
            } else { false }
        })
        .child(house_icon(active).key("home-icon"));
    if root_turn != TurnState::Idle {
        control = control.child(turn_glyph("home-link-turn", root_turn));
    }
    if root_unread.is_unread() {
        control = control.child(
            el()
                .key("home-link-unread-layer")
                .absolute(38.0, 9.0)
                .child(unread_badge("home-link-unread", root_unread)),
        );
    }
    control
}

/// One unread badge: a quiet text-ink count on the raised step, or a small text-ink dot when
/// the wire says unread without a count. Accent is not used: it stays on send, the open item's
/// mark and focus. An unread row reserves a fixed-size slot so changing count never moves or
/// wraps its name; a read row has no slot and keeps the row's full width.
fn unread_slot(key: &str, unread: crate::attention::Unread) -> Option<El> {
    if !unread.is_unread() {
        return None;
    }
    Some(
        row()
            .key(format!("{key}-slot"))
            .w(UNREAD_SLOT_W)
            .h(UNREAD_SLOT_H)
            .shrink()
            .justify_end()
            .center_y()
            .child(unread_badge(key, unread)),
    )
}

fn unread_badge(key: &str, unread: crate::attention::Unread) -> El {
    let accessible = unread.accessible();
    let Some(words) = unread.badge_text() else {
        return row().key(key.to_string());
    };
    if words.is_empty() {
        return el()
            .key(key.to_string())
            .w(6.0)
            .h(6.0)
            .radius(3.0)
            .fill(theme::text())
            .shrink()
            .role("status")
            .label(accessible.clone())
            .help(accessible);
    }
    row()
        .key(key.to_string())
        .shrink()
        .h(UNREAD_SLOT_H)
        .min_w(16.0)
        .px(3.0)
        .center_y()
        .justify_center()
        .radius(theme::RADIUS_PILL)
        .fill(theme::raised())
        .role("status")
        .label(accessible.clone())
        .help(accessible)
        .child(
            text(words)
                .key(format!("{key}-count"))
                .font(theme::BADGE)
                .color(theme::text())
                .shrink(),
        )
}

fn house_icon(active: bool) -> El {
    canvas_with(move |size, _| {
        let scale = size[0] / 20.0;
        let points = |p: &[[f32; 2]]| p.iter().map(|[x, y]| [x * scale, y * scale]).collect::<Vec<_>>();
        let color = if active { theme::text() } else { theme::muted() };
        Shape::new()
            .stroke(points(&[[2.0, 9.0], [10.0, 3.0], [18.0, 9.0]]), 1.5, color)
            .stroke(points(&[[4.5, 8.0], [4.5, 17.0], [15.5, 17.0], [15.5, 8.0]]), 1.5, color)
            .stroke(points(&[[8.0, 17.0], [8.0, 12.0], [12.0, 12.0], [12.0, 17.0]]), 1.5, color)
    }).size(20.0, 20.0).shrink()
}

/// A captain: its caret on one line with its name, and the turn's state at the name's left,
/// in the filing glyph's own ink and grammar. Pressing the name opens the conversation.
fn captain_row(s: &State, captain: &CaptainView) -> El {
    let active = s.page == Page::Thread && s.shown_captain().is_some_and(|shown| shown.id == captain.id);
    let open = s.expanded.iter().any(|known| known == &captain.id);
    let has_work = s.issues_of(&captain.id).next().is_some();
    let id = captain.id.clone();
    let key_id = id.clone();
    let caret_id = captain.id.clone();
    let name = crate::state::short_title(&captain.name);
    let mut item = row()
        .key(format!("captain-{}", captain.id))
        .w_full()
        .min_h(28.0)
        .py(4.0)
        .shrink_by(0.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { theme::panel() } else { theme::clear() })
        .hover_fill(theme::hover())
        .hover_group()
        .role("button")
        .label(format!("Open conversation with {name}"))
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.open_captain(&id))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_captain(&key_id);
                true
            } else {
                false
            }
        });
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
        col()
            .key(format!("captain-{}-label", captain.id))
            .grow(1.0)
            .min_w(0.0)
            .gap(0.0)
            .child(
                text(name)
                    .key(format!("captain-{}-name", captain.id))
                    .font(theme::LABEL)
                    .color(if active { theme::text() } else { theme::muted() })
                    .group_color(theme::text())
                    .w_full()
                    .truncate(),
            )
            .child(
                el()
                    .key(format!("captain-{}-underline", captain.id))
                    .w_full()
                    .h(1.0)
                    .fill(theme::muted())
                    .group_opacity(0.0, 1.0),
            ),
    );
    if let Some(slot) = unread_slot(
        &format!("captain-{}-unread", captain.id),
        s.bot_unread(&captain.id),
    ) {
        item = item.child(slot);
    }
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
        Page::Bot(id) | Page::BotInbox(id) => id == &bot.id,
        _ => bot
            .thread
            .as_deref()
            .is_some_and(|thread| s.shown_thread_id() == thread),
    };
    let open = s.expanded.iter().any(|known| known == &bot.id);
    let has_work = s.issues_of(&bot.id).next().is_some();
    let id = bot.id.clone();
    let key_id = id.clone();
    let caret_id = bot.id.clone();
    let name = crate::state::short_title(&bot.name);
    let mut item = row()
        .key(format!("bot-{}", bot.id))
        .w_full()
        .min_h(28.0)
        .py(4.0)
        .shrink_by(0.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { theme::panel() } else { theme::clear() })
        .hover_fill(theme::hover())
        .hover_group()
        .role("button")
        .label(format!("Open conversation with {name}"))
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.open_bot(&id))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_bot(&key_id);
                true
            } else {
                false
            }
        });
    let avatar = bot_avatar(s, &bot.id, 28.0);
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
        col()
            .key(format!("bot-{}-label", bot.id))
            .grow(1.0)
            .min_w(0.0)
            .gap(0.0)
            .child(
                text(name)
                    .key(format!("bot-{}-name", bot.id))
                    .font(theme::LABEL)
                    .color(if active { theme::text() } else { theme::muted() })
                    .group_color(theme::text())
                    .w_full()
                    .truncate(),
            )
            .child(
                el()
                    .key(format!("bot-{}-underline", bot.id))
                    .w_full()
                    .h(1.0)
                    .fill(theme::muted())
                    .group_opacity(0.0, 1.0),
            ),
    );
    if let Some(slot) = unread_slot(
        &format!("bot-{}-unread", bot.id),
        s.bot_unread(&bot.id),
    ) {
        item = item.child(slot);
    }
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

fn bot_avatar(s: &State, id: &str, size: f32) -> El {
    let image = s.avatar_image_for(id, s.view_reduced_motion());
    el().size(size, size).radius(size * 0.18)
        .pixels_fit(image.pixels(), rune::SurfaceFit::Fill).shrink()
}

/// The state of a captain's turn, in the filing glyph's ink and at its size: a half-filled
/// ring while work streams (the same half a filing in progress carries), and a solid disc
/// once the turn has come to rest on the person — the fullest mark in the set, because
/// waiting is the one state the machine cannot finish by itself. An idle conversation draws
/// nothing: a resting row was a quiet row before the engine ever ran, and stays one.
fn turn_glyph(key: &str, state: TurnState) -> El {
    if state == TurnState::Idle {
        return el().w(12.0).h(12.0).shrink();
    }
    let word = if state == TurnState::Waiting { "Waiting" } else { "Working" };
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
                Shape::new().fill(ring(x, y, radius, 1.4), ink).fill(half, ink)
            }
            _ => Shape::new().fill(disc(x, y, radius), ink),
        }
    })
    .key(key.to_string())
    .label(word)
    .w(12.0)
    .h(12.0)
    .shrink()
}

/// The name of the bot that filed an issue: the rail's own reading first, then a captain alias
/// for a daemon that still names one. Neither surface invents a name or shows an id.
fn filed_by(s: &State, issue: &IssueView) -> String {
    s.bot(&issue.captain)
        .map(|bot| bot.name.clone())
        .or_else(|| {
            s.snapshot.captains.iter()
                .find(|captain| captain.id == issue.captain)
                .map(|captain| captain.name.clone())
        })
        .unwrap_or_else(|| "its captain".to_string())
}

/// One issue a captain filed: its state's glyph, then its title, one line.
fn issue_row(s: &State, issue: &IssueView) -> El {
    let active = s.issues_open
        && s.selected_issue
            .as_deref()
            .is_some_and(|key| issue.matches_key(key));
    let id = issue.qualified();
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
        .child(status_glyph(issue, format!("issue-{}-status", issue.id)))
        .child(
            text(issue.title.clone())
                .key(format!("issue-{}-title", issue.id))
                .font(theme::SMALL)
                .color(if active { theme::text() } else { theme::muted() })
                .grow(1.0)
                .truncate(),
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

/// A filing's state, at the left of its title, in the state vocabulary's own glyph and ink:
/// grey ring for a todo, amber half-ring while in progress, green ring in review, purple check
/// when done, grey cross when canceled.
fn status_glyph(issue: &IssueView, key: String) -> El {
    state_glyph(issue.status, key)
}

fn state_glyph(status: Status, key: String) -> El {
    let style = status.style();
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let radius = width.min(height) * 0.5 - 0.6;
        let ink = style.color;
        match style.glyph {
            StateGlyph::Ring => Shape::new().fill(ring(x, y, radius, 1.4), ink),
            StateGlyph::HalfRing => {
                let mut half = vec![[x, y]];
                for step in 0..=12 {
                    let angle =
                        -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * step as f32 / 12.0;
                    half.push([x + radius * angle.cos(), y + radius * angle.sin()]);
                }
                Shape::new().fill(ring(x, y, radius, 1.4), ink).fill(half, ink)
            }
            StateGlyph::ThickRing => Shape::new().fill(ring(x, y, radius, 2.0), ink),
            StateGlyph::Check => Shape::new().stroke(
                vec![
                    [x - radius * 0.72, y + radius * 0.02],
                    [x - radius * 0.18, y + radius * 0.56],
                    [x + radius * 0.78, y - radius * 0.52],
                ],
                1.6,
                ink,
            ),
            StateGlyph::Cross => Shape::new()
                .stroke(vec![[x - radius, y - radius], [x + radius, y + radius]], 1.2, ink)
                .stroke(vec![[x + radius, y - radius], [x - radius, y + radius]], 1.2, ink),
        }
    })
    .key(key)
    .label(status.label().to_string())
    .w(12.0)
    .h(12.0)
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

/// The window-level state while monkeyd cannot be read: one slim hairline row that rides
/// above every page, survives failed refreshes, and goes away on the first read that works.
/// Muted, not danger: danger does not clear AA on the raised page surface. One banner, never
/// one per failure, and no motion — it is a condition, not an event.
fn daemon_banner(s: &State) -> Option<El> {
    if !s.daemon_offline {
        return None;
    }
    Some(
        row()
            .key("daemon-banner")
            .w_full()
            .shrink()
            .px(theme::MARGIN)
            .py(5.0)
            .gap(8.0)
            .center_y()
            .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
            .child(
                text("Daemon disconnected")
                    .key("daemon-banner-state")
                    .font(theme::CAPTION)
                    .color(theme::muted())
                    .shrink(),
            )
            .child(
                text("Live updates paused — showing the last reading.")
                    .key("daemon-banner-detail")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            ),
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

    let mut light = row()
        .key("mark-light")
        .w_full()
        .pt(24.0)
        .gap(20.0)
        .center_y()
        .fill(theme::text())
        .radius(theme::RADIUS_CARD)
        .px(18.0)
        .py(16.0);
    for size in [96.0, 64.0, 32.0, 16.0] {
        light = light.child(mark::compact(size, Surface::Light).key(format!("mark-light-{size}")));
    }
    body = body.child(light);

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
fn page(s: &State, cx: &mut Cx<State>) -> El {
    if s.diff_fixture.is_some() {
        return crate::diff::view_for(s);
    }
    match &s.page {
        Page::Issue(id) => issue_page(s, id),
        Page::Thread => thread(s),
        Page::Bot(id) => bot_page(s, id),
        Page::BotInbox(id) => bot_inbox_page(s, id),
        Page::Mark => mark_page(),
        Page::Home => home(s, cx),
        Page::Work => work(s),
        Page::Triage => triage(s),
        Page::Settings => settings(s),
        Page::Pulls => pulls_page(s),
    }
}

/// The slim bar above the page: one control for each sidebar, each saying what pressing it
/// does in the same words the palette uses. There is no wordmark and no page title here — the
/// rail keeps the lockup and the page keeps its own name — so the bar is chrome and only chrome.
///
/// Both sidebars were reachable only through Ctrl+K, so both get a control: the bots sidebar
/// on every page, the plan beside it on a conversation that has a stored plan to show.
fn title_bar(s: &State) -> El {
    let places = s.places();
    let mut bar = row()
        .key("titlebar")
        .w_full()
        .h(theme::BAR_H)
        .shrink()
        .px(10.0)
        .gap(2.0)
        .center_y()
        .fill(theme::ground())
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line());
    bar = bar.child(sidebar_control(
        "titlebar-bots",
        &places.rail_label(),
        s.rail_open,
        "rail",
        |s: &mut State| s.rail_open = !s.rail_open,
    ));
    let mut tabs = row().key("conversation-tabs").h_full().gap(4.0).center_y()
        .role("tablist").label("Conversations");
    tabs = tabs.child(issue_tab(
        "home-tab",
        "Home",
        "Home".to_string(),
        s.page == Page::Home,
        false,
        |s: &mut State| s.go_home(),
    ));
    let mut inbox_tabs = s.bot_inbox_tabs.clone();
    let current = match &s.page {
        Page::Home => s.root_bot_id(),
        Page::Thread | Page::Bot(_) | Page::BotInbox(_) => s.shown_bot().map(|bot| bot.id.clone()),
        _ => None,
    };
    if let Some(id) = current
        && !inbox_tabs.contains(&id)
    {
        inbox_tabs.push(id);
    }
    for id in inbox_tabs {
        let name = s.bot(&id).map(|bot| bot.name.as_str()).unwrap_or("Bot");
        let selected = matches!(&s.page, Page::BotInbox(shown) if shown == &id);
        let open_id = id.clone();
        tabs = tabs.child(issue_tab(
            &format!("bot-inbox-tab-{id}"),
            &format!("Inbox · {name}"),
            format!("{name} inbox"),
            selected,
            false,
            move |s: &mut State| s.open_bot_inbox(&open_id),
        ));
    }
    for id in &s.conversation_tabs {
        let name = s.captain_of(id)
            .and_then(|captain| captain.threads.iter().find(|thread| thread.id == *id)
                .map(|thread| thread.title.clone()))
            .filter(|name| !name.trim().is_empty())
            .or_else(|| s.captain_of(id).map(|captain| captain.name.clone()))
            .unwrap_or_else(|| "Conversation".to_string());
        let selected = s.page == Page::Thread && s.thread == *id;
        let unread = s.thread_unread(id);
        let label = crate::attention::with_unread(&format!("Conversation: {name}"), unread);
        let open = id.clone();
        let close = id.clone();
        let close_key = close.clone();
        let mut tab = issue_tab(&format!("conversation-tab-{id}"), &name,
            label, selected, unread.is_unread(),
            move |s: &mut State| s.open_thread(&open));
        if let Some(slot) = unread_slot(&format!("conversation-tab-{id}-unread"), unread) {
            tab = tab.child(slot);
        }
        tabs = tabs.child(row().key(format!("conversation-tab-group-{id}"))
            .shrink().center_y().radius(theme::RADIUS_CONTROL)
            .fill(if selected { theme::raised() } else { theme::clear() })
            .child(tab)
            .child(row().key(format!("conversation-tab-close-{id}"))
                .px(6.0).py(6.0).role("button")
                .label(format!("Close {name} tab"))
                .help(format!("Close {name} tab"))
                .focusable(true).tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent()).hover_fill(theme::hover())
                .on_press(move |s: &mut State| s.close_thread_tab(&close))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.close_thread_tab(&close_key);
                        true
                    } else { false }
                })
                .child(text("×").font(theme::LABEL).color(theme::muted()))));
    }
    bar = bar.child(row().grow(1.0).min_w(0.0).h_full().scroll_x().child(tabs));
    bar = bar.child(palette_trigger());
    if matches!(s.page, Page::Home | Page::Thread) && s.has_issue_surface() {
        bar = bar.child(sidebar_control(
            "titlebar-issues",
            if s.issues_open { "Close issues sidebar" } else { "Open issues sidebar" },
            s.issues_open,
            "issues-pane",
            |s: &mut State| {
                s.issues_open = !s.issues_open;
                if !s.issues_open {
                    s.issues_full = false;
                }
            },
        ));
    }
    bar
}

/// The title bar's command-palette trigger: a quiet magnifier that opens the palette and
/// carries the real Ctrl K chord in its tooltip, drawn in the shared keycap style.
fn palette_trigger() -> El {
    row()
        .key("titlebar-palette")
        .shrink()
        .px(8.0)
        .py(4.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label("Command palette")
        .help("Command palette")
        .help_keys(["Ctrl", "K"])
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .focus_fill(theme::hover())
        .on_press(|s: &mut State| s.open_palette())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_palette();
                true
            } else {
                false
            }
        })
        .child(search_glyph("titlebar-palette-glyph"))
}

/// A small magnifier in muted ink, the command palette's mark in the title bar.
fn search_glyph(key: &str) -> El {
    canvas_with(|size, _scale| {
        let [width, height] = size;
        let (cx, cy) = (width * 0.44, height * 0.44);
        let radius = width.min(height) * 0.28;
        let ring: Vec<[f32; 2]> = (0..=20)
            .map(|step| {
                let angle = step as f32 / 20.0 * std::f32::consts::TAU;
                [cx + radius * angle.cos(), cy + radius * angle.sin()]
            })
            .collect();
        Shape::new()
            .stroke(ring, 1.3, theme::muted())
            .stroke(
                vec![
                    [cx + radius * 0.70, cy + radius * 0.70],
                    [width * 0.82, height * 0.82],
                ],
                1.3,
                theme::muted(),
            )
    })
    .key(key.to_string())
    .w(14.0)
    .h(14.0)
    .shrink()
}

fn page_with_sidebar(s: &State, cx: &mut Cx<State>) -> El {
    if s.issues_full && s.has_issue_surface() && matches!(s.page, Page::Home | Page::Thread) {
        return row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0)
            .child(issues_surface(s, true));
    }
    let mut main = row().w_full().grow(1.0).min_h(0.0).min_w(0.0)
        .child(col().grow(1.0).shrink().min_w(0.0).min_h(0.0).child(page(s, cx)));
    if matches!(s.page, Page::Home | Page::Thread) && s.issues_open && s.has_issue_surface() {
        main = main.child(issues_pane(s));
    }
    if matches!(s.page, Page::Home | Page::Thread | Page::BotInbox(_)) && !s.issues_open && s.dispatch_diff.is_some() {
        main = main.child(crate::dispatch_diff::pane(s));
    }
    main
}

fn issues_pane(s: &State) -> El {
    issues_surface(s, false)
}

/// The same issues surface in the side pane and opened full-width beside the rail: the
/// tab strip, the project scope, the chip row and the one list/detail component. The full
/// view keeps every key and every piece of state; only its frame and the expand affordance
/// differ, so the list is never forked.
fn issues_surface(s: &State, full: bool) -> El {
    let active_pull = s.active_pull.as_deref();
    let selected = s.selected_issue.as_deref().and_then(|key| s.issue_by_key(key));
    let open = s.last_issue.as_deref().and_then(|key| s.issue_by_key(key));
    let mut tabs = row().key("issues-tabs").w_full().h(44.0).shrink()
        .px(if full { 16.0 } else { 12.0 }).gap(6.0).center_y()
        .role("tablist").label("Issues and pull requests")
        .border_sides([0.0, 0.0, 0.0, 0.5], theme::line())
        .child(issue_tab(
            "issues-list-tab",
            "Issues",
            "Issues".to_string(),
            active_pull.is_none() && selected.is_none(),
            false,
            |s: &mut State| s.show_issue_list(),
        ));
    if let Some(issue) = open {
        let id = issue.qualified();
        tabs = tabs.child(issue_tab(
            "issues-detail-tab",
            &issue.short_id(),
            format!("{} · {}", issue.short_id(), issue.title),
            active_pull.is_none()
                && selected.is_some_and(|shown| shown.matches_key(&issue.qualified())),
            false,
            move |s: &mut State| s.show_issue(&id),
        ));
    }
    let pull_tabs: Vec<(String, String, String)> = s.pulls.iter()
        .map(|pane| (pane.url.clone(), pane.tab_title(), pane.tab_name()))
        .collect();
    for (url, shown, name) in pull_tabs {
        let press_url = url.clone();
        tabs = tabs.child(issue_tab(
            &format!("pr-tab-{url}"),
            &shown,
            name,
            active_pull == Some(url.as_str()),
            false,
            move |s: &mut State| s.show_pull(&press_url),
        ));
    }
    tabs = tabs.child(el().grow(1.0).min_w(0.0));
    if let Some(project) = s.issue_pin.clone() {
        let name = s.project_name(&project);
        tabs = tabs.child(quiet_button(
            "issues-scope",
            &format!("{name} · All projects"),
            |s: &mut State| s.show_all_issue_projects(),
        ));
    } else {
        tabs = tabs.child(text("All projects").key("issues-project-scope")
            .font(theme::SMALL).color(theme::muted()).max_w(140.0)
            .min_w(0.0).shrink().truncate());
    }
    let expand_label = if full { "Return issues to sidebar" } else { "Open issues full page" };
    tabs = tabs.child(
        row()
            .key("issues-expand")
            .shrink()
            .size(26.0, 26.0)
            .justify_center()
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .role("button")
            .label(expand_label)
            .help(expand_label)
            .expanded(full)
            .focusable(true)
            .tab_always(true)
            .hover_fill(theme::hover())
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| s.toggle_issues_full())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.toggle_issues_full();
                    true
                } else {
                    false
                }
            })
            .child(issues_expand_glyph(full)),
    );
    let body = if let Some(pane) = s.shown_pull() {
        pull_detail(s, pane)
    } else if let Some(issue) = selected {
        issue_detail(s, issue)
    } else {
        issue_list(s)
    };
    let surface = col()
        .key(if full { "issues-full" } else { "issues-pane" })
        .h_full()
        .shrink()
        .min_h(0.0)
        .fill(if full { theme::panel() } else { theme::ground() });
    if full {
        surface
            .w_full()
            .grow(1.0)
            .min_w(0.0)
            .child(tabs)
            .child(
                row()
                    .key("issues-full-heading")
                    .w_full()
                    .px(16.0)
                    .pt(14.0)
                    .gap(10.0)
                    .center_y()
                    .child(
                        text("Issues")
                            .key("issues-full-title")
                            .font(theme::HEADING)
                            .color(theme::text())
                            .shrink(),
                    )
                    .child(
                        text(format!("{} issues", s.filtered_issues().len()))
                            .key("issues-full-scope")
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .shrink(),
                    ),
            )
            .child(body)
    } else {
        surface
            .w_frac(0.42)
            .min_w(300.0)
            .max_w(758.0)
            .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
            .child(tabs)
            .child(body)
    }
}

fn issues_expand_glyph(full: bool) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let ink = theme::muted();
        let mut shape = Shape::new()
            .stroke(
                vec![
                    [width * 0.16, height * 0.16],
                    [width * 0.84, height * 0.16],
                    [width * 0.84, height * 0.84],
                    [width * 0.16, height * 0.84],
                ],
                1.1,
                ink,
            );
        if full {
            shape = shape
                .stroke(vec![[x + 3.4, y + 3.4], [x + 0.4, y + 0.4]], 1.2, ink)
                .stroke(vec![[x + 0.4, y + 2.6], [x + 0.4, y + 0.4], [x + 2.6, y + 0.4]], 1.2, ink)
                .stroke(vec![[x - 3.4, y - 3.4], [x - 0.4, y - 0.4]], 1.2, ink)
                .stroke(vec![[x - 0.4, y - 2.6], [x - 0.4, y - 0.4], [x - 2.6, y - 0.4]], 1.2, ink);
        } else {
            shape = shape
                .stroke(vec![[x - 0.4, y - 0.4], [x + 3.8, y + 3.8]], 1.2, ink)
                .stroke(vec![[x + 3.8, y + 1.2], [x + 3.8, y + 3.8], [x + 1.2, y + 3.8]], 1.2, ink)
                .stroke(vec![[x + 0.4, y + 0.4], [x - 3.8, y - 3.8]], 1.2, ink)
                .stroke(vec![[x - 3.8, y - 1.2], [x - 3.8, y - 3.8], [x - 1.2, y - 3.8]], 1.2, ink);
        }
        shape
    })
    .key("issues-expand-glyph")
    .w(14.0)
    .h(14.0)
    .shrink()
}

/// The new-issue modal: a dimmed backdrop and one centred card, opened from the composer or
/// palette. The title and description stay the fast path, the four wire-backed property chips
/// reuse the detail's editors, and only what the person set is sent. A refusal keeps the whole
/// form and every typed value; Escape closes at once when nothing would be lost, otherwise the
/// first press only arms close and a second press (or Cancel) closes.
fn issue_modal(s: &State) -> El {
    let Some(compose) = &s.issue_compose else {
        return el().key("issue-modal-missing");
    };
    let project_name = s.project_name(&compose.project);
    let target = PropertyTarget::Compose;
    let close = row()
        .key("issue-modal-close")
        .shrink()
        .size(26.0, 26.0)
        .justify_center()
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label("Close new issue")
        .help("Close new issue")
        .help_keys(["Esc"])
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.cancel_issue_compose())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.cancel_issue_compose();
                true
            } else {
                false
            }
        })
        .child(text("×").font(theme::LABEL).color(theme::muted()).shrink());
    let optional = compose.optional_count();
    let toggle_label = if compose.details_open {
        "Fewer fields".to_string()
    } else if optional > 0 {
        format!("More fields · {optional} set")
    } else {
        "More fields".to_string()
    };
    let mut form = col().key("issue-compose").w_full().gap(12.0)
        .child(
            row()
                .key("issue-compose-breadcrumb-row")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(format!("{project_name} › New issue"))
                        .key("issue-compose-breadcrumb")
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(close),
        )
        .child(
            text_input(&compose.title, theme::TITLE)
                .key("issue-compose-title")
                .label_static("Issue title")
                .single_line()
                .autofocus()
                .w_full()
                .h(44.0)
                .px(0.0)
                .color(theme::text())
                .placeholder("Issue title", theme::muted())
                .border_sides(
                    [0.0, 0.0, 1.0, 0.0],
                    if compose.title.focused {
                        theme::accent()
                    } else {
                        theme::border_strong()
                    },
                )
                .focus_border(theme::accent())
                .on_edit_opt(|s: &mut State| s.issue_compose_title_mut())
                .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
                    s.disarm_issue_compose_escape();
                    tx.instant();
                })
                .on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Escape) {
                        s.escape_issue_compose();
                        true
                    } else {
                        false
                    }
                }),
        )
        .child(
            text_input(&compose.body, theme::BODY)
                .key("issue-compose-body")
                .label_static("Description")
                .w_full()
                .min_h(96.0)
                .px(0.0)
                .py(6.0)
                .color(theme::text())
                .placeholder("Add description", theme::muted())
                .border_sides(
                    [0.0, 0.0, 1.0, 0.0],
                    if compose.body.focused {
                        theme::accent()
                    } else {
                        theme::border_strong()
                    },
                )
                .focus_border(theme::accent())
                .on_edit_opt(|s: &mut State| s.issue_compose_body_mut())
                .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
                    s.disarm_issue_compose_escape();
                    tx.instant();
                })
                .on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Escape) {
                        s.escape_issue_compose();
                        true
                    } else {
                        false
                    }
                }),
        )
        .child(issue_property_bar(s, &target, "issue-compose-chip"))
        .child(compose_toggle(
            "issue-compose-details-toggle",
            &toggle_label,
            compose.details_open,
            |s: &mut State| s.toggle_issue_compose_details(),
        ));
    if compose.details_open {
        let mut details = col().key("issue-compose-details").w_full().gap(12.0);
        details = details.child(compose_text_field(
            "issue-compose-pr-url",
            "Pull request URL",
            "https://github.com/owner/repo/pull/12",
            &compose.pull_request,
            true,
            State::issue_compose_pull_request_mut,
        ));
        let dispatches = s.issue_compose_dispatches(&compose.project);
        if !dispatches.is_empty() {
            let current = compose
                .dispatch
                .as_deref()
                .and_then(|id| dispatches.iter().find(|(known, _)| known == id))
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| "None".to_string());
            let open = compose.picker == Some(ComposePicker::Dispatch);
            let mut group = col().key("issue-compose-dispatch-group").w_full().gap(4.0)
                .child(text("Dispatch").key("issue-compose-dispatch-caption").font(theme::SMALL).color(theme::muted()))
                .child(compose_picker_toggle(
                    "issue-compose-dispatch-toggle",
                    &format!("Dispatch: {current}"),
                    open,
                    |s: &mut State| s.toggle_issue_compose_picker(ComposePicker::Dispatch),
                ));
            if open {
                let mut options = col().key("issue-compose-dispatch-options").w_full().gap(2.0)
                    .px(6.0).py(4.0).radius(theme::RADIUS_CONTROL).fill(theme::panel());
                options = options.child(compose_option(
                    "issue-compose-dispatch-none",
                    "None",
                    compose.dispatch.is_none(),
                    "Dispatch: none".to_string(),
                    |s: &mut State| s.set_issue_compose_dispatch(None),
                ));
                for (id, label) in dispatches {
                    let press_id = id.clone();
                    options = options.child(compose_option(
                        &format!("issue-compose-dispatch-{id}"),
                        &label,
                        compose.dispatch.as_deref() == Some(id.as_str()),
                        format!("Dispatch: {label}"),
                        move |s: &mut State| s.set_issue_compose_dispatch(Some(press_id.clone())),
                    ));
                }
                group = group.child(options);
            }
            details = details.child(group);
        }
        let threads = s.issue_compose_threads(&compose.project);
        if !threads.is_empty() {
            let current = compose
                .thread
                .as_deref()
                .and_then(|id| threads.iter().find(|(known, _)| known == id))
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| "None".to_string());
            let open = compose.picker == Some(ComposePicker::Thread);
            let mut group = col().key("issue-compose-thread-group").w_full().gap(4.0)
                .child(text("Thread").key("issue-compose-thread-caption").font(theme::SMALL).color(theme::muted()))
                .child(compose_picker_toggle(
                    "issue-compose-thread-toggle",
                    &format!("Thread: {current}"),
                    open,
                    |s: &mut State| s.toggle_issue_compose_picker(ComposePicker::Thread),
                ));
            if open {
                let mut options = col().key("issue-compose-thread-options").w_full().gap(2.0)
                    .px(6.0).py(4.0).radius(theme::RADIUS_CONTROL).fill(theme::panel());
                options = options.child(compose_option(
                    "issue-compose-thread-none",
                    "None",
                    compose.thread.is_none(),
                    "Thread: none".to_string(),
                    |s: &mut State| s.set_issue_compose_thread(None),
                ));
                for (id, label) in threads {
                    let press_id = id.clone();
                    options = options.child(compose_option(
                        &format!("issue-compose-thread-{id}"),
                        &label,
                        compose.thread.as_deref() == Some(id.as_str()),
                        format!("Thread: {label}"),
                        move |s: &mut State| s.set_issue_compose_thread(Some(press_id.clone())),
                    ));
                }
                group = group.child(options);
            }
            details = details.child(group);
        }
        form = form.child(details);
    }
    if let Some(error) = &compose.error {
        form = form.child(
            text(error.clone())
                .key("issue-compose-error")
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        );
    }
    let mut actions = row().key("issue-compose-actions").w_full().pt(4.0).gap(10.0).center_y();
    if compose.escape_armed && compose.has_content() {
        actions = actions.child(
            text("Press Esc again to discard")
                .key("issue-compose-discard-hint")
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    }
    actions = actions
        .child(el().grow(1.0).min_w(0.0))
        .child(create_more_toggle(compose.create_more))
        .child(quiet_button("issue-compose-cancel", "Cancel", |s: &mut State| {
            s.cancel_issue_compose();
        }))
        .child(
            row()
                .key("issue-compose-submit")
                .shrink()
                .px(14.0)
                .py(8.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(theme::accent())
                .role("button")
                .label("Create issue")
                .focusable(true)
                .tab_always(true)
                .focus_fill(theme::accent())
                .focus_ring(1.0, 2.0, theme::accent())
                .opacity(if compose.busy { 0.6 } else { 1.0 })
                .on_press(|s: &mut State| s.submit_issue_compose())
                .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.submit_issue_compose();
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text(if compose.busy { "Filing…" } else { "Create issue" })
                        .key("issue-compose-submit-label")
                        .font(theme::LABEL)
                        .color(theme::on_accent())
                        .shrink(),
                ),
        );
    form = form.child(actions);
    let card = col()
        .key("issue-compose-card")
        .w(640.0)
        .shrink()
        .padding(20.0)
        .gap(12.0)
        .radius(theme::RADIUS_CARD)
        .fill(theme::popover())
        .border(1.0, theme::border())
        .box_shadow(theme::overlay_shadow()[0])
        .box_shadow(theme::overlay_shadow()[1])
        .child(form);
    row()
        .key("issue-modal-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .justify_center()
        .center_y()
        .fill(theme::overlay())
        .modal(true, |s: &mut State| {
            s.escape_issue_compose();
        })
        .on_escape(|s: &mut State, _: &mut rune::Tx| {
            s.escape_issue_compose();
        })
        .child(card)
        .children(property_popover_layer(s))
}

fn create_more_toggle(on: bool) -> El {
    let mut item = row()
        .key("issue-compose-create-more")
        .shrink()
        .px(6.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("checkbox")
        .label("Create more")
        .checked(on)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.toggle_issue_compose_create_more())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_issue_compose_create_more();
                true
            } else {
                false
            }
        })
        .child(
            row()
                .size(14.0, 14.0)
                .justify_center()
                .center_y()
                .radius(theme::RADIUS_SM)
                .fill(if on { theme::accent() } else { theme::clear() })
                .border(1.0, if on { theme::accent() } else { theme::border_strong() })
                .child(if on {
                    check_mark("issue-compose-create-more-check".to_string(), theme::on_accent())
                } else {
                    el().key("issue-compose-create-more-empty").size(8.0, 8.0)
                }),
        )
        .child(
            text("Create more")
                .key("issue-compose-create-more-label")
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    item = item.transition(Transition::opacity());
    item
}

fn compose_toggle<A>(key: &str, label: &str, open: bool, action: A) -> El
where
    A: Fn(&mut State) + Clone + 'static,
{
    let press = action.clone();
    let keys = action;
    row().key(key.to_string()).w_fit().shrink().px(4.0).py(4.0)
        .gap(4.0).center_y().radius(theme::RADIUS_CONTROL)
        .role("button").label(label.to_string()).expanded(open)
        .focusable(true).tab_always(true).hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else {
                false
            }
        })
        .child(caret(open).key(format!("{key}-caret")).w(12.0).h(12.0))
        .child(
            text(label.to_string())
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

fn compose_option<A>(key: &str, shown: &str, selected: bool, label: String, action: A) -> El
where
    A: Fn(&mut State) + Clone + 'static,
{
    let press = action.clone();
    let keys = action;
    row().key(key.to_string()).w_full().shrink().px(8.0).py(4.0)
        .radius(theme::RADIUS_CONTROL)
        .role("button").label(label).checked(selected)
        .fill(if selected { theme::raised() } else { theme::clear() })
        .focusable(true).tab_always(true).hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else {
                false
            }
        })
        .child(
            text(shown.to_string())
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(if selected { theme::text() } else { theme::muted() })
                .shrink(),
        )
}

fn compose_picker_toggle<A>(key: &str, label: &str, open: bool, action: A) -> El
where
    A: Fn(&mut State) + Clone + 'static,
{
    let press = action.clone();
    let keys = action;
    row().key(key.to_string()).w_full().shrink().px(8.0).py(6.0)
        .gap(6.0).center_y().radius(theme::RADIUS_CONTROL)
        .fill(theme::raised()).border_sides([0.5, 0.5, 0.5, 0.5], theme::border())
        .role("button").label(label.to_string()).expanded(open)
        .focusable(true).tab_always(true).hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else {
                false
            }
        })
        .child(text(label.to_string()).key(format!("{key}-label")).font(theme::SMALL)
            .color(theme::text()).grow(1.0).min_w(0.0).truncate())
        .child(caret(open).key(format!("{key}-caret")).w(12.0).h(12.0))
}

fn compose_text_field(
    key: &str,
    caption: &'static str,
    placeholder: &str,
    value: &rune::TextEdit,
    single_line: bool,
    edit: fn(&mut State) -> Option<&mut rune::TextEdit>,
) -> El {
    let mut input = text_input(value, theme::BODY)
        .key(key.to_string())
        .label_static(caption)
        .w_full()
        .h(34.0)
        .color(theme::text())
        .placeholder(placeholder.to_string(), theme::muted())
        .border_sides(
            [0.0, 0.0, 1.0, 0.0],
            if value.focused { theme::accent() } else { theme::border_strong() },
        )
        .on_edit_opt(edit)
        .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
            s.disarm_issue_compose_escape();
            tx.instant();
        })
        .on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Escape) {
                s.escape_issue_compose();
                true
            } else {
                false
            }
        });
    if single_line {
        input = input.single_line();
    }
    col()
        .key(format!("{key}-group"))
        .w_full()
        .gap(4.0)
        .child(
            text(caption.to_string())
                .key(format!("{key}-caption"))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
        .child(input)
}

/// One tab in the pane's strip: the list, or the issue that was opened from it. The selected
/// tab sits on the raised step; the issue's tab stays after a return to the list, so a second
/// look at it is one press away.
fn issue_tab<A>(
    key: &str,
    shown: &str,
    name: String,
    selected: bool,
    unread: bool,
    action: A,
) -> El
where
    A: Fn(&mut State) + Clone + 'static,
{
    let press = action.clone();
    let keys = action;
    let font = if unread { theme::LABEL_STRONG } else { theme::LABEL };
    let color = if selected || unread { theme::text() } else { theme::muted() };
    row().key(key.to_string()).shrink().max_w(180.0)
        .px(10.0).py(6.0).radius(theme::RADIUS_CONTROL)
        .hover_group()
        .role("tab").label(name).checked(selected)
        .fill(if selected { theme::raised() } else { theme::clear() })
        .focusable(true).tab_always(true)
        .hover_fill(theme::hover()).focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else { false }
        })
        .child(
            col().key(format!("{key}-label-col")).shrink().min_w(0.0).gap(0.0)
                .child(text(shown.to_string()).key(format!("{key}-title")).font(font)
                    .color(color).group_color(theme::text())
                    .shrink().min_w(0.0).truncate())
                .child(el().key(format!("{key}-underline")).w_full().h(1.0)
                    .fill(theme::muted()).group_opacity(0.0, 1.0)),
        )
}

/// A quiet text action: muted words, no fill, accent only as the focus ring. Fixed
/// label and padding so pressing it never moves what is beside it.
fn quiet_button<A>(key: &str, label: &str, action: A) -> El
where
    A: Fn(&mut State) + Clone + 'static,
{
    let press = action.clone();
    let keys = action;
    row().key(key.to_string()).shrink().px(8.0).py(4.0)
        .radius(theme::RADIUS_CONTROL)
        .role("button").label(label.to_string())
        .focusable(true).tab_always(true)
        .hover_fill(theme::hover()).focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else { false }
        })
        .child(text(label.to_string()).key(format!("{key}-label"))
            .font(theme::SMALL).color(theme::muted()))
}

/// One pull request in the side pane: its title and prose, a checks verdict with the failing
/// and pending checks, the comments newest first, a reply composer, and a minimal title/body
/// editor. Nothing here merges, marks ready or approves.
fn pull_detail(s: &State, pane: &PullPane) -> El {
    let url = pane.url.as_str();
    let mut body = col().key("pr-detail").w_full().px(14.0).pt(16.0).pb(24.0).gap(0.0);
    if pane.loading && pane.overview.is_none() && pane.overview_error.is_none() {
        body = body.child(text("Loading pull request…")
            .key("pr-loading").font(theme::BODY).color(theme::muted()).w_full().wrap());
    }
    if let Some(error) = &pane.overview_error {
        let retry = url.to_string();
        body = body.child(col().key("pr-overview-refusal").w_full().gap(8.0)
            .child(text(error.clone()).key("pr-overview-error")
                .font(theme::BODY).color(theme::danger()).w_full().wrap())
            .child(quiet_button("pr-retry", "Try again", move |s: &mut State| s.retry_pull(&retry))));
    }
    if let Some(overview) = &pane.overview {
        body = body.child(col().key("pr-overview").w_full().gap(0.0)
            .child(pull_header(overview, pane, url))
            .child(if pane.editing {
                pull_editor(pane, url)
            } else {
                pull_body(overview)
            }));
        body = body.child(pull_checks(pane, url));
        body = body.child(pull_comments(pane, url));
        body = body.child(pull_reply(pane, url));
        if !overview.issues.is_empty() {
            body = body.child(pull_issues(s, &overview.issues));
        }
    }
    col().w_full().grow(1.0).min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(body)
}

/// The issues this pull request payload links back to: one quiet row each, opening the
/// issue detail in the pane.
fn pull_issues(s: &State, issues: &[PrIssueRef]) -> El {
    let mut section = col().key("pr-issues").w_full().pt(22.0).gap(4.0)
        .child(text("ISSUES").key("pr-issues-caption")
            .font(theme::CAPTION).color(theme::muted()));
    for (index, issue) in issues.iter().enumerate() {
        let key = format!("pr-issue-{index}");
        let qualified = issue.qualified();
        let press = qualified.clone();
        let keyboard = qualified.clone();
        let project = issue.project.trim();
        let label = if project.is_empty() {
            format!("Open issue {} · {}", issue.short_id(), issue.title)
        } else {
            format!("Open issue {} · {} · {}", issue.short_id(), issue.title, s.project_name(project))
        };
        let mut row_el = row().key(key.clone()).w_full().shrink().px(6.0).py(5.0).gap(8.0).center_y()
            .radius(theme::RADIUS_CONTROL).role("button").label(label)
            .focusable(true).tab_always(true).hover_fill(theme::hover())
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(move |s: &mut State| {
                if !matches!(s.page, Page::Home | Page::Thread) {
                    s.go_home();
                }
                s.open_issue(&press);
            })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    if !matches!(s.page, Page::Home | Page::Thread) {
                        s.go_home();
                    }
                    s.open_issue(&keyboard);
                    true
                } else {
                    false
                }
            })
            .child(text(issue.short_id()).key(format!("{key}-short"))
                .font(theme::CODE).color(theme::muted()).shrink())
            .child(text(issue.title.clone()).key(format!("{key}-title"))
                .font(theme::SMALL).color(theme::text()).grow(1.0).min_w(0.0).truncate())
            .child(state_glyph(issue.status, format!("{key}-status-glyph")))
            .child(text(issue.status.label()).key(format!("{key}-status"))
                .font(theme::SMALL).color(issue.status.style().color).shrink());
        if !project.is_empty() {
            row_el = row_el.child(text(s.project_name(project)).key(format!("{key}-project"))
                .font(theme::SMALL).color(theme::muted()).max_w(90.0).shrink().truncate());
        }
        section = section.child(row_el);
    }
    section
}

fn pull_state_ink(overview: &PullOverviewView) -> rune::Color {
    if overview.draft && overview.state == "open" {
        theme::muted()
    } else {
        match overview.state.as_str() {
            "merged" => theme::purple(),
            "closed" => theme::muted_2(),
            _ => theme::text(),
        }
    }
}

fn pull_header(overview: &PullOverviewView, pane: &PullPane, url: &str) -> El {
    let branches = format!("{} → {}", overview.head, overview.base);
    let mut header = col().key("pr-header").w_full().gap(0.0)
        .child(text(overview.title.clone()).key("pr-title")
            .font(theme::TITLE).color(theme::text()).w_full().wrap())
        .child(row().key("pr-byline").w_full().pt(6.0).gap(8.0).center_y()
            .child(row().key("pr-state-badge").shrink().px(7.0).py(1.0)
                .radius(theme::RADIUS_PILL).fill(theme::panel())
                .border(1.0, theme::line())
                .child(text(overview.state_label()).key("pr-state")
                    .font(theme::SMALL).color(pull_state_ink(overview)).shrink()))
            .child(text(format!("{}#{}", overview.repo, overview.number))
                .key("pr-repo-number").font(theme::SMALL).color(theme::muted())
                .grow(1.0).min_w(0.0).truncate()))
        .child(row().key("pr-branch-row").w_full().pt(4.0).gap(10.0).center_y()
            .child(text(branches).key("pr-branches")
                .font(theme::CODE).color(theme::muted()).shrink().min_w(0.0).truncate())
            .child(text(format!("+{} −{}", overview.additions, overview.deletions))
                .key("pr-stats").font(theme::SMALL).color(theme::muted()).shrink()));
    if !pane.editing {
        let press_url = url.to_string();
        header = header.child(row().key("pr-actions").w_full().pt(8.0)
            .child(quiet_button("pr-edit-toggle", "Edit", move |s: &mut State| {
                s.toggle_pull_edit(&press_url);
            })));
    }
    header
}

fn pull_body(overview: &PullOverviewView) -> El {
    let prose = if overview.body.trim().is_empty() {
        text("No description.").key("pr-body-empty")
            .font(theme::BODY).color(theme::muted()).w_full().wrap()
    } else {
        crate::parts::prose("pr-body", &overview.body)
    };
    col().key("pr-reading").w_full().pt(14.0).child(prose)
}

fn pull_editor(pane: &PullPane, url: &str) -> El {
    let title_url = url.to_string();
    let body_url = url.to_string();
    let save_url = url.to_string();
    let cancel_url = url.to_string();
    let mut form = col().key("pr-edit-form").w_full().pt(14.0).gap(8.0)
        .child(col().key("pr-edit-title-group").w_full().gap(4.0)
            .child(text("Title").key("pr-edit-title-caption").font(theme::SMALL).color(theme::muted()))
            .child(text_input(&pane.edit_title, theme::BODY)
                .key("pr-edit-title").label_static("Title").single_line()
                .w_full().h(36.0).color(theme::text())
                .placeholder("Pull request title", theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0],
                    if pane.edit_title.focused { theme::accent() } else { theme::border_strong() })
                .on_edit_opt(move |s: &mut State| s.pull_mut(&title_url).map(|pane| &mut pane.edit_title))))
        .child(col().key("pr-edit-body-group").w_full().gap(4.0)
            .child(text("Description").key("pr-edit-body-caption").font(theme::SMALL).color(theme::muted()))
            .child(text_input(&pane.edit_body, theme::BODY)
                .key("pr-edit-body").label_static("Description")
                .w_full().min_h(96.0).color(theme::text())
                .placeholder("Describe the pull request", theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0],
                    if pane.edit_body.focused { theme::accent() } else { theme::border_strong() })
                .on_edit_opt(move |s: &mut State| s.pull_mut(&body_url).map(|pane| &mut pane.edit_body))));
    if let Some(error) = &pane.edit_error {
        form = form.child(text(error.clone()).key("pr-edit-error")
            .font(theme::SMALL).color(theme::danger()).w_full().wrap());
    }
    form = form.child(row().key("pr-edit-actions").w_full().pt(4.0).gap(8.0).center_y()
        .child(quiet_button("pr-edit-save", "Save changes", move |s: &mut State| {
            s.save_pull_edit(&save_url);
        }))
        .child(quiet_button("pr-edit-cancel", "Cancel", move |s: &mut State| {
            s.toggle_pull_edit(&cancel_url);
        })));
    form
}

fn pull_checks(pane: &PullPane, url: &str) -> El {
    let open = pane.checks_open;
    let toggle_label = if open { "Hide checks" } else { "Show checks" };
    let press_url = url.to_string();
    let key_url = url.to_string();
    let toggle = row()
        .key("pr-checks-toggle")
        .w_fit()
        .shrink()
        .px(4.0)
        .py(2.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label(toggle_label)
        .help(toggle_label)
        .expanded(open)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.toggle_pull_checks(&press_url))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_pull_checks(&key_url);
                true
            } else {
                false
            }
        })
        .child(caret(open).key("pr-checks-caret"))
        .child(text("CHECKS").key("pr-checks-caption")
            .font(theme::CAPTION).color(theme::muted()).shrink());
    let mut section = col().key("pr-checks").w_full().gap(4.0).pt(22.0).child(toggle);
    if !open {
        return section;
    }
    if let Some(error) = &pane.checks_error {
        let retry = url.to_string();
        section = section.child(col().key("pr-checks-refusal").w_full().pt(4.0).gap(6.0)
            .child(text(error.clone()).key("pr-checks-error")
                .font(theme::SMALL).color(theme::danger()).w_full().wrap())
            .child(quiet_button("pr-checks-retry", "Try again", move |s: &mut State| {
                s.retry_pull(&retry);
            })));
        return section;
    }
    let Some(checks) = &pane.checks else {
        if pane.loading {
            section = section.child(text("Loading checks…").key("pr-checks-loading")
                .font(theme::SMALL).color(theme::muted()).pt(4.0));
        }
        return section;
    };
    section = section.child(row().key("pr-checks-verdict-row").w_full().gap(6.0).center_y()
        .child(home_verdict_glyph("pr-checks-verdict-glyph", checks.verdict))
        .child(text(checks.verdict_line()).key("pr-checks-verdict")
            .font(theme::BODY).color(pull_verdict_ink(checks.verdict))
            .grow(1.0).min_w(0.0).wrap()));
    for (index, check) in checks.failing.iter().enumerate() {
        section = section.child(pull_check_row(
            &format!("pr-check-failing-{index}"), check, theme::danger(), PullVerdict::Failing));
    }
    for (index, check) in checks.pending.iter().enumerate() {
        section = section.child(pull_check_row(
            &format!("pr-check-pending-{index}"), check, theme::warning(), PullVerdict::Pending));
    }
    section
}

fn pull_check_row(
    key: &str,
    check: &PullCheckView,
    detail_ink: rune::Color,
    verdict: PullVerdict,
) -> El {
    let mut line = row().key(key.to_string()).w_full().gap(8.0).pt(4.0).center_y()
        .child(home_verdict_glyph(&format!("{key}-glyph"), verdict))
        .child(text(check.name.clone()).key(format!("{key}-name"))
            .font(theme::LABEL).color(theme::text()).grow(1.0).min_w(0.0).truncate());
    let detail = check.detail();
    if !detail.is_empty() {
        line = line.child(text(detail).key(format!("{key}-detail"))
            .font(theme::SMALL).color(detail_ink).shrink());
    }
    line
}

fn pull_comments(pane: &PullPane, url: &str) -> El {
    let mut section = col().key("pr-comments").w_full().pt(22.0).gap(0.0)
        .child(text("COMMENTS").key("pr-comments-caption")
            .font(theme::CAPTION).color(theme::muted()));
    if let Some(error) = &pane.comments_error {
        let retry = url.to_string();
        section = section.child(col().key("pr-comments-refusal").w_full().pt(4.0).gap(6.0)
            .child(text(error.clone()).key("pr-comments-error")
                .font(theme::SMALL).color(theme::danger()).w_full().wrap())
            .child(quiet_button("pr-comments-retry", "Try again", move |s: &mut State| {
                s.retry_pull(&retry);
            })));
        return section;
    }
    let Some(comments) = &pane.comments else {
        if pane.loading {
            section = section.child(text("Loading comments…").key("pr-comments-loading")
                .font(theme::SMALL).color(theme::muted()).pt(4.0));
        }
        return section;
    };
    if comments.comments.is_empty() {
        section = section.child(text("No comments yet.").key("pr-comments-empty")
            .font(theme::SMALL).color(theme::muted()).pt(8.0).w_full().wrap());
        return section;
    }
    for (index, comment) in comments.comments.iter().enumerate() {
        section = section.child(pull_comment_row(
            &format!("pr-comment-{index}-{}", comment.id), comment));
    }
    section
}

fn pull_comment_row(key: &str, comment: &PullCommentView) -> El {
    let mut meta = row().key(format!("{key}-meta")).w_full().gap(8.0).center_y()
        .child(text(comment.author.clone()).key(format!("{key}-author"))
            .font(theme::YOU).color(theme::text()).shrink());
    if let Some(at) = comment.created_at.as_deref()
        .map(crate::state::hhmm)
        .filter(|at| !at.trim().is_empty())
    {
        meta = meta.child(text(at).key(format!("{key}-time"))
            .font(theme::SMALL).color(theme::muted()).shrink());
    }
    if comment.kind == PullCommentKind::Review {
        let place = match (comment.path.as_deref(), comment.line) {
            (Some(path), Some(line)) => format!("{path}:{line}"),
            (Some(path), None) => path.to_string(),
            _ => "Review comment".to_string(),
        };
        meta = meta.child(text(place).key(format!("{key}-path"))
            .font(theme::CODE).color(theme::muted()).grow(1.0).min_w(0.0).truncate());
        if let Some(resolved) = comment.resolved {
            meta = meta.child(text(if resolved { "Resolved" } else { "Unresolved" })
                .key(format!("{key}-resolved")).font(theme::SMALL).color(theme::muted()).shrink());
        }
    }
    col().key(key.to_string()).w_full().pt(12.0).gap(3.0)
        .child(meta)
        .child(crate::parts::prose(&format!("{key}-body"), &comment.body))
}

fn pull_reply(pane: &PullPane, url: &str) -> El {
    let edit_url = url.to_string();
    let press_url = url.to_string();
    let key_url = url.to_string();
    let submit_url = url.to_string();
    let ready = !pane.reply.text.trim().is_empty() && !pane.reply_sending;
    let send = row().key("pr-reply-send").h(26.0).shrink().px(12.0).center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if ready { theme::accent() } else { theme::clear() })
        .role("button").label_static("Post comment")
        .focusable(true).tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.post_pull_comment(&press_url))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.post_pull_comment(&key_url);
                true
            } else { false }
        })
        .child(text("Post comment").key("pr-reply-send-label")
            .font(theme::SMALL).color(if ready { theme::on_accent() } else { theme::muted() }));
    let mut reply = col().key("pr-reply").w_full().pt(22.0).gap(6.0)
        .child(text("REPLY").key("pr-reply-caption")
            .font(theme::CAPTION).color(theme::muted()))
        .child(text_input(&pane.reply, theme::BODY)
            .key("pr-reply-field").label_static("Comment on the pull request")
            .placeholder("Write a comment", theme::muted())
            .color(theme::text())
            .w_full().min_h(64.0).px(10.0).py(8.0)
            .radius(theme::RADIUS_CONTROL).fill(theme::raised())
            .on_edit_opt(move |s: &mut State| s.pull_mut(&edit_url).map(|pane| &mut pane.reply))
            .on_submit(move |s: &mut State, _: &mut rune::Tx| s.post_pull_comment(&submit_url)))
        .child(row().key("pr-reply-actions").w_full().justify_end().child(send));
    if let Some(error) = &pane.reply_error {
        reply = reply.child(text(error.clone()).key("pr-reply-error")
            .font(theme::SMALL).color(theme::danger()).w_full().wrap());
    }
    reply
}

/// The global pull request list: full width beside the rail. One header with the honest
/// count, scope and state controls, a Refresh that asks once and reports freshness, and
/// sections grouped only by what the wire proves (draft, checks verdict, merged/closed).
/// Per-repository failures are never hidden and empty repositories stay quiet.
fn pulls_page(s: &State) -> El {
    let rows = s.filtered_pulls();
    let list = s.pulls_list.as_ref();
    let count_text = if s.pulls_closed {
        format!("{} recently closed", rows.len())
    } else {
        format!("{} open", rows.len())
    };
    let mut title_row = row()
        .key("pulls-title-row")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(text("Pull requests").key("pulls-title").font(theme::HEADING).color(theme::text()).shrink());
    if list.is_some() {
        title_row = title_row.child(
            text(count_text)
                .key("pulls-count")
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    }
    title_row = title_row
        .child(el().grow(1.0).min_w(0.0))
        .child(pulls_back_button());
    let header = col()
        .key("pulls-header")
        .w_full()
        .shrink()
        .px(24.0)
        .pt(18.0)
        .pb(12.0)
        .gap(12.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(title_row)
        .child(pulls_controls(s));
    let body = pulls_content(s, list, &rows);
    let scroll = col()
        .key("pulls-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            col()
                .key("pulls-content")
                .w_full()
                .px(24.0)
                .pt(10.0)
                .pb(28.0)
                .child(body),
        );
    let mut page = col()
        .key("pulls-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(header)
        .child(scroll);
    if let Some(menu) = pulls_scope_popover(s) {
        page = page.child(menu);
    }
    page
}

fn pulls_back_button() -> El {
    row()
        .key("pulls-back")
        .shrink()
        .size(26.0, 26.0)
        .justify_center()
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label("Close pull requests")
        .help("Close pull requests")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.close_pulls())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.close_pulls();
                true
            } else {
                false
            }
        })
        .child(issues_expand_glyph(true).key("pulls-back-glyph"))
}

fn pulls_controls(s: &State) -> El {
    let all_active = s.pulls_scope.is_none();
    let scope_name = s.pulls_scope.as_deref().map(|id| s.project_name(id));
    let scope_active = scope_name.is_some();
    let menu_open = s.pulls_scope_menu_open;
    let scope_accessible = match &scope_name {
        Some(name) => format!("Filter by project, {name}"),
        None => "Filter by project".to_string(),
    };
    let all = row()
        .key("pulls-scope-all")
        .shrink()
        .h(26.0)
        .px(10.0)
        .center_y()
        .radius(theme::RADIUS_PILL)
        .fill(if all_active { theme::accent() } else { theme::clear() })
        .role("button")
        .label("Show pull requests from all projects")
        .checked(all_active)
        .focusable(true)
        .tab_always(true)
        .hover_fill(if all_active { theme::accent() } else { theme::raised() })
        .focus_ring(1.0, 2.0, theme::link())
        .on_press(|s: &mut State| s.set_pulls_scope(None))
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.set_pulls_scope(None);
                true
            } else {
                false
            }
        })
        .child(
            text("All projects")
                .key("pulls-scope-all-label")
                .font(theme::SMALL)
                .color(if all_active { theme::on_accent() } else { theme::muted() })
                .shrink(),
        );
    let scope = row()
        .key("pulls-scope-menu")
        .shrink()
        .max_w(180.0)
        .h(26.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(theme::RADIUS_PILL)
        .fill(if scope_active || menu_open { theme::raised() } else { theme::clear() })
        .role("button")
        .label(scope_accessible)
        .expanded(menu_open)
        .checked(scope_active)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::link())
        .on_press(|s: &mut State| s.toggle_pulls_scope_menu())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_pulls_scope_menu();
                true
            } else {
                false
            }
        })
        .child(
            text(scope_name.unwrap_or_else(|| "Project".to_string()))
                .key("pulls-scope-menu-label")
                .font(theme::SMALL)
                .color(if scope_active { theme::text() } else { theme::muted() })
                .min_w(0.0)
                .truncate(),
        )
        .child(caret(menu_open).key("pulls-scope-menu-caret").w(12.0).h(12.0));
    let mut right = row().key("pulls-freshness-row").shrink().gap(6.0).center_y();
    if let Some(fresh) = pulls_freshness(s) {
        right = right
            .child(text(fresh).key("pulls-freshness").font(theme::SMALL).color(theme::muted()).shrink())
            .child(text("·").key("pulls-freshness-sep").font(theme::SMALL).color(theme::muted_2()).shrink());
    }
    if s.pulls_loading && s.pulls_list.is_some() {
        right = right.child(
            text("Refreshing…")
                .key("pulls-refreshing")
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    }
    let refresh_label = "Refresh";
    right = right.child(
        row()
            .key("pulls-refresh")
            .shrink()
            .px(8.0)
            .py(4.0)
            .radius(theme::RADIUS_CONTROL)
            .role("button")
            .label(refresh_label)
            .focusable(true)
            .tab_always(true)
            .hover_fill(theme::hover())
            .focus_ring(1.0, 2.0, theme::accent())
            .opacity(if s.pulls_loading { 0.6 } else { 1.0 })
            .on_press(|s: &mut State| s.refresh_pulls())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.refresh_pulls();
                    true
                } else {
                    false
                }
            })
            .child(
                text(refresh_label)
                    .key("pulls-refresh-label")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink(),
            ),
    );
    row()
        .key("pulls-controls")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(all)
        .child(scope)
        .child(pulls_state_pill(
            "pulls-state-open",
            "Open",
            "Show open pull requests",
            !s.pulls_closed,
            false,
        ))
        .child(pulls_state_pill(
            "pulls-state-closed",
            "Recently closed",
            "Show recently closed and merged pull requests",
            s.pulls_closed,
            true,
        ))
        .child(el().grow(1.0).min_w(0.0))
        .child(right)
}

fn pulls_state_pill(
    key: &str,
    label: &str,
    accessible: &str,
    active: bool,
    closed: bool,
) -> El {
    row()
        .key(key.to_string())
        .shrink()
        .h(26.0)
        .px(10.0)
        .center_y()
        .radius(theme::RADIUS_PILL)
        .fill(if active { theme::accent() } else { theme::clear() })
        .role("button")
        .label(accessible)
        .checked(active)
        .focusable(true)
        .tab_always(true)
        .hover_fill(if active { theme::accent() } else { theme::raised() })
        .focus_ring(1.0, 2.0, theme::link())
        .on_press(move |s: &mut State| s.set_pulls_closed(closed))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.set_pulls_closed(closed);
                true
            } else {
                false
            }
        })
        .child(
            text(label.to_string())
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(if active { theme::on_accent() } else { theme::muted() })
                .shrink(),
        )
}

fn pulls_scope_popover(s: &State) -> Option<El> {
    if !s.pulls_scope_menu_open {
        return None;
    }
    let current = s.pulls_scope.clone();
    let mut menu = popover_shell(
        "pulls-scope-popover",
        "Project scope".to_string(),
        "pulls-scope-menu".to_string(),
        240.0,
    );
    let all_selected = current.is_none();
    let all = popover_option_row(
        "pulls-scope-option-all".to_string(),
        "All projects".to_string(),
        all_selected,
    )
    .on_press(|s: &mut State| s.set_pulls_scope(None))
    .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
        if matches!(event.key, rune::Key::Enter)
            || matches!(&event.key, rune::Key::Text(value) if value == " ")
        {
            s.set_pulls_scope(None);
            true
        } else {
            false
        }
    })
    .child(
        text("All projects")
            .key("pulls-scope-option-all-label")
            .font(theme::SMALL)
            .color(if all_selected { theme::text() } else { theme::muted() })
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    let all = if all_selected {
        all.child(check_mark("pulls-scope-option-all-check".to_string(), theme::accent()))
    } else {
        all
    };
    menu = menu.child(all);
    for (id, name) in s.palette_projects() {
        let selected = current.as_deref() == Some(id.as_str());
        let press_id = id.clone();
        let key_id = id.clone();
        let option = popover_option_row(
            format!("pulls-scope-option-{id}"),
            name.clone(),
            selected,
        )
        .on_press(move |s: &mut State| s.set_pulls_scope(Some(press_id.clone())))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.set_pulls_scope(Some(key_id.clone()));
                true
            } else {
                false
            }
        })
        .child(
            text(name)
                .key(format!("pulls-scope-option-{id}-label"))
                .font(theme::SMALL)
                .color(if selected { theme::text() } else { theme::muted() })
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
        let option = if selected {
            option.child(check_mark(format!("pulls-scope-option-{id}-check"), theme::accent()))
        } else {
            option
        };
        menu = menu.child(option);
    }
    Some(menu)
}

fn pulls_freshness(s: &State) -> Option<String> {
    let list = s.pulls_list.as_ref()?;
    let stamp = list
        .fetched_at
        .as_deref()
        .and_then(crate::state::parse_epoch_ms)?;
    let age = crate::state::relative_age(crate::state::now_ms().saturating_sub(stamp));
    let line = crate::state::freshness_line(&age);
    Some(if list.cached {
        format!("Cached · {line}")
    } else {
        line
    })
}

fn pull_row_age(row: &PullListRow) -> Option<String> {
    row.age_ms(crate::state::now_ms())
        .map(crate::state::relative_age)
}

fn pull_row_state_ink(row: &PullListRow) -> rune::Color {
    if row.draft && row.state == PullState::Open {
        theme::muted()
    } else {
        match row.state {
            PullState::Merged => theme::purple(),
            PullState::Closed => theme::muted_2(),
            PullState::Open => theme::text(),
        }
    }
}

fn pull_group_ink(group: PullGroup) -> rune::Color {
    match group {
        PullGroup::ChecksFailing => theme::danger(),
        PullGroup::ChecksPending => theme::warning(),
        PullGroup::ChecksPassing => theme::success(),
        PullGroup::Merged => theme::purple(),
        PullGroup::Draft | PullGroup::NoChecks => theme::muted(),
        PullGroup::Closed => theme::muted_2(),
    }
}

fn pull_merged_glyph(key: &str) -> El {
    canvas_with(|size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let radius = width.min(height) * 0.5 - 0.45;
        Shape::new().stroke(
            vec![
                [x - radius * 0.72, y + radius * 0.02],
                [x - radius * 0.18, y + radius * 0.56],
                [x + radius * 0.78, y - radius * 0.52],
            ],
            1.5,
            theme::purple(),
        )
    })
    .key(key.to_string())
    .w(10.0)
    .h(10.0)
    .shrink()
}

fn pull_closed_glyph(key: &str) -> El {
    canvas_with(|size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let radius = width.min(height) * 0.5 - 0.45;
        let ink = theme::muted_2();
        Shape::new()
            .stroke(vec![[x - radius, y - radius], [x + radius, y + radius]], 1.2, ink)
            .stroke(vec![[x + radius, y - radius], [x - radius, y + radius]], 1.2, ink)
    })
    .key(key.to_string())
    .w(10.0)
    .h(10.0)
    .shrink()
}

fn pull_group_glyph(key: &str, group: PullGroup) -> El {
    match group {
        PullGroup::ChecksFailing => home_verdict_glyph(key, PullVerdict::Failing),
        PullGroup::ChecksPending => home_verdict_glyph(key, PullVerdict::Pending),
        PullGroup::ChecksPassing => home_verdict_glyph(key, PullVerdict::Passing),
        PullGroup::Draft | PullGroup::NoChecks => home_verdict_glyph(key, PullVerdict::None),
        PullGroup::Merged => pull_merged_glyph(key),
        PullGroup::Closed => pull_closed_glyph(key),
    }
}

fn pulls_content(s: &State, list: Option<&PullListView>, rows: &[&PullListRow]) -> El {
    let mut content = col().key("pulls-body").w_full().gap(0.0);
    if let Some(error) = &s.pulls_error {
        content = content.child(pulls_error_strip(error));
    }
    let Some(list) = list else {
        if s.pulls_loading {
            content = content.child(
                text("Loading pulls…")
                    .key("pulls-loading")
                    .font(theme::BODY)
                    .color(theme::muted())
                    .pt(12.0)
                    .w_full()
                    .wrap(),
            );
        }
        return content;
    };
    let repos = s.filtered_pull_repos();
    let unreadable = s.unreadable_pull_repos();
    let empty_repos = s.empty_pull_repos();
    if repos.is_empty() && rows.is_empty() {
        return content.child(pulls_no_repos_card());
    }
    if !unreadable.is_empty() {
        content = content.child(pulls_unavailable_group(&unreadable));
    }
    if s.pulls_all_unreadable() && rows.is_empty() {
        return content.child(
            text("No repository could be read. Resolve the error above, then Refresh.")
                .key("pulls-degraded-hint")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(12.0)
                .w_full()
                .wrap(),
        );
    }
    if rows.is_empty() {
        let title = if s.pulls_closed {
            "No recently closed pull requests"
        } else {
            "No open pull requests"
        };
        let note = if s.pulls_closed {
            if list.closed_per_repo > 0 {
                format!(
                    "The {} most recently updated closed or merged pull requests per repository show up here.",
                    list.closed_per_repo
                )
            } else {
                "Recently closed and merged pull requests show up here.".to_string()
            }
        } else {
            "Open pull requests from your GitHub repositories show up here.".to_string()
        };
        return content.child(pulls_empty_card(title, &note, &empty_repos, s.pulls_closed));
    }
    let groups = crate::state::pull_groups(rows, s.pulls_closed);
    for (index, (group, group_rows)) in groups.iter().enumerate() {
        content = content.child(pulls_group_strip(s, *group, group_rows.len(), index == 0));
        if s.pull_group_open(*group) {
            for row in group_rows {
                content = content.child(pulls_row(s, row));
            }
        }
    }
    if !empty_repos.is_empty() {
        content = content.child(pulls_empty_group(s, &empty_repos));
    }
    content
}

fn pulls_error_strip(error: &str) -> El {
    col()
        .key("pulls-error-strip")
        .w_full()
        .pt(10.0)
        .gap(6.0)
        .child(
            text(error.to_string())
                .key("pulls-error")
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        )
        .child(quiet_button("pulls-retry", "Try again", |s: &mut State| {
            s.refresh_pulls();
        }))
}

fn pulls_no_repos_card() -> El {
    col()
        .key("pulls-empty-norepos")
        .w_full()
        .padding(16.0)
        .gap(4.0)
        .radius(theme::RADIUS_CARD)
        .fill(theme::raised())
        .border(1.0, theme::line())
        .child(
            text("No repositories configured")
                .key("pulls-empty-norepos-title")
                .font(theme::LABEL)
                .color(theme::text()),
        )
        .child(
            text("Add a project with a GitHub origin and its pull requests will show up here.")
                .key("pulls-empty-norepos-line")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
}

fn pulls_empty_card(title: &str, note: &str, repos: &[&PullRepoRow], closed: bool) -> El {
    let mut card = col()
        .key("pulls-empty")
        .w_full()
        .padding(16.0)
        .gap(4.0)
        .radius(theme::RADIUS_CARD)
        .fill(theme::raised())
        .border(1.0, theme::line())
        .child(
            text(title.to_string())
                .key("pulls-empty-title")
                .font(theme::LABEL)
                .color(theme::text()),
        )
        .child(
            text(note.to_string())
                .key("pulls-empty-line")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    if !repos.is_empty() {
        let repo_note = if closed {
            "No recently closed pull requests"
        } else {
            "No open pull requests"
        };
        let mut list = col().key("pulls-empty-repos").w_full().pt(8.0).gap(2.0);
        for repo in repos {
            let key = format!("pulls-empty-repo-{}", repo.repo);
            list = list.child(
                row()
                    .key(key.clone())
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(repo.repo.clone())
                            .key(format!("{key}-name"))
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .shrink(),
                    )
                    .child(
                        text("·")
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink(),
                    )
                    .child(
                        text(repo_note)
                            .key(format!("{key}-note"))
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink(),
                    ),
            );
        }
        card = card.child(list);
    }
    card
}

fn pulls_unavailable_group(repos: &[&PullRepoRow]) -> El {
    let mut section = col().key("pulls-unavailable").w_full().pt(10.0).gap(0.0).child(
        row()
            .key("pulls-unavailable-strip")
            .w_full()
            .h(30.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .fill(theme::raised())
            .radius(theme::RADIUS_CONTROL)
            .child(home_verdict_glyph("pulls-unavailable-glyph", PullVerdict::Failing))
            .child(
                text("Repositories unavailable")
                    .key("pulls-unavailable-label")
                    .font(theme::SMALL)
                    .color(theme::danger())
                    .shrink(),
            )
            .child(
                text(repos.len().to_string())
                    .key("pulls-unavailable-count")
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink(),
            ),
    );
    for repo in repos {
        let key = format!("pulls-repo-error-{}", repo.repo);
        let error = repo
            .error
            .clone()
            .unwrap_or_else(|| "Could not be read.".to_string());
        section = section.child(
            col()
                .key(key.clone())
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(2.0)
                .child(
                    text(repo.repo.clone())
                        .key(format!("{key}-name"))
                        .font(theme::LABEL)
                        .color(theme::text())
                        .w_full()
                        .wrap(),
                )
                .child(
                    text(error)
                        .key(format!("{key}-error"))
                        .font(theme::SMALL)
                        .color(theme::danger())
                        .w_full()
                        .wrap(),
                ),
        );
    }
    section
}

fn pulls_empty_group(s: &State, repos: &[&PullRepoRow]) -> El {
    let open = s.pulls_empty_open;
    let label = if s.pulls_closed {
        "No recently closed pull requests"
    } else {
        "No open pull requests"
    };
    let mut group = col().key("pulls-empty-group").w_full().pt(10.0).gap(0.0).child(
        row()
            .key("pulls-group-empty")
            .w_full()
            .h(30.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .fill(theme::raised())
            .radius(theme::RADIUS_CONTROL)
            .role("button")
            .label(format!("{label} · {}", repos.len()))
            .expanded(open)
            .focusable(true)
            .tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| s.toggle_pulls_empty_group())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.toggle_pulls_empty_group();
                    true
                } else {
                    false
                }
            })
            .child(caret(open).key("pulls-group-empty-caret").w(12.0).h(12.0))
            .child(home_verdict_glyph("pulls-group-empty-glyph", PullVerdict::None))
            .child(
                text(label)
                    .key("pulls-group-empty-label")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink(),
            )
            .child(
                text(repos.len().to_string())
                    .key("pulls-group-empty-count")
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink(),
            ),
    );
    if open {
        let repo_note = if s.pulls_closed {
            "No recently closed pull requests"
        } else {
            "No open pull requests"
        };
        for repo in repos {
            let key = format!("pulls-empty-repo-{}", repo.repo);
            group = group.child(
                row()
                    .key(key.clone())
                    .w_full()
                    .px(10.0)
                    .py(5.0)
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(repo.repo.clone())
                            .key(format!("{key}-name"))
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .shrink(),
                    )
                    .child(
                        text("·")
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink(),
                    )
                    .child(
                        text(repo_note)
                            .key(format!("{key}-note"))
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink(),
                    ),
            );
        }
    }
    group
}

fn pulls_group_strip(s: &State, group: PullGroup, count: usize, first: bool) -> El {
    let open = s.pull_group_open(group);
    let key = format!("pulls-group-{}", group.key());
    row()
        .key(key.clone())
        .w_full()
        .h(30.0)
        .mt(if first { 0.0 } else { 10.0 })
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(theme::raised())
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label(format!("{} · {count}", group.label()))
        .expanded(open)
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.toggle_pulls_group(group))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_pulls_group(group);
                true
            } else {
                false
            }
        })
        .child(caret(open).key(format!("{key}-caret")).w(12.0).h(12.0))
        .child(pull_group_glyph(&format!("{key}-glyph"), group))
        .child(
            text(group.label())
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(pull_group_ink(group))
                .shrink(),
        )
        .child(
            text(count.to_string())
                .key(format!("{key}-count"))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .shrink(),
        )
}

fn pulls_row(s: &State, pull: &PullListRow) -> El {
    let row_id = pull.key();
    let id_key = format!("pulls-row-{row_id}");
    let selected = s.pulls_selected.as_deref() == Some(row_id.as_str());
    let mut accessible = vec![
        format!("Open pull request {row_id}"),
        pull.title.clone(),
        pull.state_label().to_string(),
    ];
    if pull.checks_total > 0 {
        accessible.push(format!(
            "{} {}",
            pull.checks_total,
            match pull.verdict {
                PullVerdict::Failing => "checks failing",
                PullVerdict::Pending => "checks pending",
                PullVerdict::Passing => "checks passing",
                PullVerdict::None => "checks",
            }
        ));
    }
    let label = accessible.join(" · ");
    let press_url = pull.url.clone();
    let press_key = row_id.clone();
    let key_url = pull.url.clone();
    let key_key = row_id.clone();
    let line1 = row()
        .key(format!("{id_key}-line1"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            row()
                .key(format!("{id_key}-id-pill"))
                .shrink()
                .px(6.0)
                .py(1.0)
                .radius(theme::RADIUS_SM)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .child(
                    text(row_id.clone())
                        .key(format!("{id_key}-id"))
                        .font(theme::CODE)
                        .color(theme::muted())
                        .shrink(),
                ),
        )
        .child(
            text(pull.title.clone())
                .key(format!("{id_key}-title"))
                .font(theme::LABEL)
                .color(theme::text())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            row()
                .key(format!("{id_key}-state-badge"))
                .shrink()
                .px(6.0)
                .py(1.0)
                .radius(theme::RADIUS_PILL)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .child(
                    text(pull.state_label())
                        .key(format!("{id_key}-state"))
                        .font(theme::SMALL)
                        .color(pull_row_state_ink(pull))
                        .shrink(),
                ),
        );
    let mut line2 = row()
        .key(format!("{id_key}-meta"))
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(pull.author.clone())
                .key(format!("{id_key}-author"))
                .font(theme::SMALL)
                .color(theme::muted())
                .max_w(140.0)
                .shrink()
                .truncate(),
        );
    if !pull.base.is_empty() || !pull.head.is_empty() {
        line2 = line2
            .child(
                text("·")
                    .key(format!("{id_key}-sep-branches"))
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink(),
            )
            .child(
                text(format!("{} → {}", pull.head, pull.base))
                    .key(format!("{id_key}-branches"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .max_w(220.0)
                    .shrink()
                    .truncate(),
            );
    }
    line2 = line2
        .child(
            text("·")
                .key(format!("{id_key}-sep-stats"))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .shrink(),
        )
        .child(
            text(format!("+{}", pull.additions))
                .key(format!("{id_key}-additions"))
                .font(theme::SMALL)
                .color(if pull.additions > 0 { theme::success() } else { theme::muted_2() })
                .shrink(),
        )
        .child(
            text(format!("−{}", pull.deletions))
                .key(format!("{id_key}-deletions"))
                .font(theme::SMALL)
                .color(if pull.deletions > 0 { theme::danger() } else { theme::muted_2() })
                .shrink(),
        );
    for (index, project) in pull.projects.iter().enumerate() {
        let name = s.project_name(project);
        line2 = line2.child(
            row()
                .key(format!("{id_key}-project-{index}"))
                .shrink()
                .px(5.0)
                .py(1.0)
                .radius(theme::RADIUS_SM)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .child(
                    text(name)
                        .key(format!("{id_key}-project-{index}-text"))
                        .font(theme::SMALL)
                        .color(theme::muted_2())
                        .max_w(110.0)
                        .shrink()
                        .truncate(),
                ),
        );
    }
    let words = col()
        .key(format!("{id_key}-words"))
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(line1)
        .child(line2);
    let mut right = row()
        .key(format!("{id_key}-right"))
        .shrink()
        .gap(8.0)
        .center_y()
        .child(home_verdict_glyph(
            &format!("{id_key}-verdict-glyph"),
            pull.verdict,
        ));
    if pull.checks_total > 0 {
        let count = if pull.checks_total == 1 {
            "1 check".to_string()
        } else {
            format!("{} checks", pull.checks_total)
        };
        right = right.child(
            text(count)
                .key(format!("{id_key}-checks"))
                .font(theme::SMALL)
                .color(pull_verdict_ink(pull.verdict))
                .shrink(),
        );
    }
    if let Some(age) = pull_row_age(pull) {
        right = right.child(
            text(age)
                .key(format!("{id_key}-age"))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .shrink(),
        );
    }
    row()
        .key(id_key)
        .w_full()
        .shrink()
        .min_h(48.0)
        .px(10.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if selected { theme::selected() } else { theme::clear() })
        .role("button")
        .label(label)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.open_pull_from_list(&press_url, &press_key))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_pull_from_list(&key_url, &key_key);
                true
            } else {
                false
            }
        })
        .child(words)
        .child(right)
}

fn issue_list(s: &State) -> El {
    let base = s.visible_issues();
    let filtered = if base.is_empty() { Vec::new() } else { s.filtered_issues() };
    let mut content = col().key("issues-list").w_full().px(6.0).pb(12.0);
    if base.is_empty() {
        content = content.child(
            col().w_full().px(6.0).pt(6.0).child(issue_empty_card(
                "issues-empty",
                "No issues yet",
                "Bots file issues as they work, and they show up here.",
            )),
        );
    } else if filtered.is_empty() {
        content = content.child(
            col().w_full().px(6.0).pt(6.0).child(issue_no_match_card()),
        );
    } else {
        let statuses = [
            Status::InReview,
            Status::InProgress,
            Status::Todo,
            Status::Done,
            Status::Canceled,
        ];
        for (index, status) in statuses.into_iter().enumerate() {
            let count = filtered.iter().filter(|issue| issue.status == status).count();
            let open = !s.closed_issue_groups.contains(&status);
            let style = status.style();
            let label = format!("{} · {count}", style.label);
            let section_key = format!("issues-section-{}", status.as_str());
            let toggle_keys = section_key.clone();
            let strip = row()
                .key(section_key.clone())
                .w_full()
                .h(30.0)
                .mt(if index == 0 { 0.0 } else { 8.0 })
                .px(8.0)
                .gap(6.0)
                .center_y()
                .fill(theme::raised())
                .radius(theme::RADIUS_CONTROL)
                .role("button")
                .label(label.clone())
                .expanded(open)
                .focusable(true)
                .tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .on_press(move |s: &mut State| toggle_issue_group(s, status))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        toggle_issue_group(s, status);
                        true
                    } else {
                        false
                    }
                })
                .child(caret(open).key(format!("{toggle_keys}-caret")).w(12.0).h(12.0))
                .child(state_glyph(status, format!("issues-section-{}-glyph", status.as_str())))
                .child(
                    text(style.label.to_string())
                        .key(format!("issues-section-{}-label", status.as_str()))
                        .font(theme::SMALL)
                        .color(style.color)
                        .shrink(),
                )
                .child(
                    text(count.to_string())
                        .key(format!("issues-section-{}-count", status.as_str()))
                        .font(theme::SMALL)
                        .color(theme::muted_2())
                        .shrink(),
                );
            content = content.child(strip);
            if open {
                for issue in filtered.iter().filter(|issue| issue.status == status) {
                    content = content.child(issue_list_row(s, issue));
                }
            }
        }
    }
    let at = s.issue_list_scroll.clone();
    let mut header = col()
        .key("issues-header")
        .w_full()
        .shrink()
        .child(issue_chip_row(s));
    if s.issue_assignee_menu_open && !s.snapshot.bots.is_empty() {
        header = header.child(issue_assignee_menu(s).absolute(8.0, 42.0).raise());
    }
    let view = col().key("issues-list-view").w_full().grow(1.0).min_h(0.0).child(header);
    view.child(
        col()
            .key("issues-list-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .on_scroll_offset(move |pos: rune::ScrollPos| {
                at.set(pos.offset[1]);
            })
            .on_mount(|s: &mut State, tx: &mut rune::Tx| {
                let at = s.issue_list_scroll.get();
                if at > 0.0 {
                    tx.scroll_to_y("issues-list", at);
                }
            })
            .child(content),
    )
}

/// The chip row above the list: an active filled All pill, the bot-assignee filter and a plain
/// local search over the already-loaded rows. The search is not a daemon query.
fn issue_chip_row(s: &State) -> El {
    let all_active = !s.issue_filter_active();
    let all_keys = s.issue_filter_active();
    let mut chips = row()
        .key("issues-chips")
        .w_full()
        .px(8.0)
        .pt(8.0)
        .pb(6.0)
        .gap(6.0)
        .center_y();
    chips = chips.child(
        row()
            .key("issues-filter-all")
            .shrink()
            .h(26.0)
            .px(10.0)
            .center_y()
            .radius(theme::RADIUS_PILL)
            .fill(if all_active { theme::accent() } else { theme::clear() })
            .role("button")
            .label("Show all issues")
            .checked(all_active)
            .focusable(true)
            .tab_always(true)
            .hover_fill(if all_active { theme::accent() } else { theme::raised() })
            .focus_ring(1.0, 2.0, theme::link())
            .on_press(|s: &mut State| s.clear_issue_filters())
            .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    if all_keys {
                        s.clear_issue_filters();
                    }
                    true
                } else {
                    false
                }
            })
            .child(
                text("All")
                    .key("issues-filter-all-label")
                    .font(theme::SMALL)
                    .color(if all_active { theme::on_accent() } else { theme::muted() })
                    .shrink(),
            ),
    );
    if !s.snapshot.bots.is_empty() {
        let selected = s
            .issue_assignee_filter
            .as_deref()
            .and_then(|id| s.snapshot.bots.iter().find(|bot| bot.id == id));
        let selected_name = selected.map(|bot| bot.name.clone());
        let shown = selected_name.clone().unwrap_or_else(|| "Assignee".to_string());
        let active = selected_name.is_some();
        let menu_open = s.issue_assignee_menu_open;
        let accessible = match &selected_name {
            Some(name) => format!("Filter by assignee, {name}"),
            None => "Filter by assignee bot".to_string(),
        };
        chips = chips.child(
            row()
                .key("issues-assignee-filter")
                .shrink()
                .max_w(170.0)
                .h(26.0)
                .px(8.0)
                .gap(4.0)
                .center_y()
                .radius(theme::RADIUS_PILL)
                .fill(if active || menu_open { theme::raised() } else { theme::clear() })
                .role("button")
                .label(accessible)
                .expanded(menu_open)
                .checked(active)
                .focusable(true)
                .tab_always(true)
                .hover_fill(theme::hover())
                .focus_ring(1.0, 2.0, theme::link())
                .on_press(|s: &mut State| s.toggle_issue_assignee_menu())
                .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.toggle_issue_assignee_menu();
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text(shown)
                        .key("issues-assignee-filter-label")
                        .font(theme::SMALL)
                        .color(if active { theme::text() } else { theme::muted() })
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    caret(menu_open)
                        .key("issues-assignee-filter-caret")
                        .w(12.0)
                        .h(12.0),
                ),
        );
    }
    chips = chips.child(
        text_input(&s.issue_search, theme::SMALL)
            .key("issues-search")
            .label_static("Filter issues")
            .single_line()
            .grow(1.0)
            .min_w(60.0)
            .h(26.0)
            .px(8.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(theme::raised())
            .color(theme::text())
            .placeholder("Filter issues", theme::muted())
            .border(1.0, theme::line())
            .focus_border(theme::accent())
            .on_edit(|s: &mut State| &mut s.issue_search)
            .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
                s.issue_assignee_menu_open = false;
                tx.instant();
            }),
    );
    chips
}

/// The bot-assignee filter popover: the real bot roster, portraits and all, with All bots on
/// top. Picking one filters rows to that assignee id; picking All bots clears the filter.
fn issue_assignee_menu(s: &State) -> El {
    let [ring, drop] = theme::overlay_shadow();
    let mut menu = col()
        .key("issues-assignee-menu")
        .w(240.0)
        .shrink()
        .padding(4.0)
        .gap(2.0)
        .radius(theme::RADIUS_CARD)
        .fill(theme::popover())
        .border(1.0, theme::border())
        .box_shadow(ring)
        .box_shadow(drop)
        .role("listbox")
        .label("Assignees")
        .modal(true, |s: &mut State| s.issue_assignee_menu_open = false)
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Escape) {
                s.issue_assignee_menu_open = false;
                true
            } else {
                false
            }
        });
    menu = menu.child(issue_assignee_option(s, "issues-assignee-all", None, "All bots", None));
    for bot in &s.snapshot.bots {
        menu = menu.child(issue_assignee_option(
            s,
            &format!("issues-assignee-{}", bot.id),
            Some(bot.id.as_str()),
            &bot.name,
            Some(bot),
        ));
    }
    menu
}

fn issue_assignee_option(
    s: &State,
    key: &str,
    bot_id: Option<&str>,
    name: &str,
    bot: Option<&crate::state::BotView>,
) -> El {
    let selected = s.issue_assignee_filter.as_deref() == bot_id;
    let press_bot = bot_id.map(str::to_string);
    let key_bot = press_bot.clone();
    let mut item = row()
        .key(key.to_string())
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("option")
        .label(name.to_string())
        .checked(selected)
        .fill(if selected { theme::selected() } else { theme::clear() })
        .hover_fill(theme::raised())
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.set_issue_assignee_filter(press_bot.clone()))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.set_issue_assignee_filter(key_bot.clone());
                true
            } else {
                false
            }
        });
    if let Some(bot) = bot {
        item = item.child(bot_avatar(s, &bot.id, 20.0).key(format!("{key}-portrait")));
    }
    item = item.child(
        text(name.to_string())
            .key(format!("{key}-name"))
            .font(theme::SMALL)
            .color(theme::text())
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if selected {
        item = item.child(check_mark(format!("{key}-check"), theme::accent()));
    }
    item
}

fn check_mark(key: String, ink: rune::Color) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        Shape::new().stroke(
            vec![
                [x - width * 0.28, y + height * 0.02],
                [x - width * 0.06, y + height * 0.24],
                [x + width * 0.3, y - height * 0.22],
            ],
            1.5,
            ink,
        )
    })
    .key(key)
    .w(10.0)
    .h(10.0)
    .shrink()
}

/// One issue row: ~46 pt, two lines. Line one is the state glyph and the title; line two is
/// the muted qualified id/project and any labels. Right meta carries what wire fields exist:
/// priority, the linked PR pill, the assignee portrait. No age: the payload has no timestamp.
fn issue_list_row(s: &State, issue: &IssueView) -> El {
    let id = issue.qualified();
    let key_id = id.clone();
    let selected = s
        .selected_issue
        .as_deref()
        .is_some_and(|key| issue.matches_key(key));
    let project_tag = if s.issue_pin.is_none() && !issue.project.is_empty() {
        Some(s.project_name(&issue.project))
    } else {
        None
    };
    let mut accessible: Vec<String> = vec![issue.short_id(), issue.title.clone()];
    if let Some(project) = &project_tag {
        accessible.push(project.clone());
    }
    if let Some(priority) = issue.priority {
        accessible.push(priority.label().to_string());
    }
    if let Some(first) = issue.pulls.first() {
        accessible.push(format!("pull request {}", first.label()));
    }
    if let Some(bot) = issue
        .assignee
        .as_deref()
        .map(str::trim)
        .filter(|bot| !bot.is_empty())
    {
        let name = s
            .bot(bot)
            .map(|known| known.name.clone())
            .unwrap_or_else(|| bot.to_string());
        accessible.push(format!("assigned to {name}"));
    }
    let label = accessible.join(" · ");
    let mut row_el = row()
        .key(format!("issues-row-{}", issue.id))
        .w_full()
        .h(46.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if selected { theme::selected() } else { theme::clear() })
        .role("button")
        .label(label)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.open_issue(&id))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_issue(&key_id);
                true
            } else {
                false
            }
        })
        .child(status_glyph(issue, format!("issues-row-{}-status", issue.id)));

    let mut line2 = row()
        .key(format!("issues-row-{}-meta", issue.id))
        .w_full()
        .gap(5.0)
        .center_y();
    if let Some(project) = &project_tag {
        line2 = line2.child(
            text(project.clone())
                .key(format!("issues-row-{}-project", issue.id))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .max_w(96.0)
                .shrink()
                .truncate(),
        );
        line2 = line2.child(
            text("/")
                .key(format!("issues-row-{}-sep", issue.id))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .shrink(),
        );
    }
    line2 = line2.child(
        text(issue.short_id())
            .key(format!("issues-row-{}-id", issue.id))
            .font(theme::SMALL)
            .color(theme::muted_2())
            .shrink(),
    );
    for (index, label) in issue.labels.iter().enumerate() {
        line2 = line2.child(
            row()
                .key(format!("issues-row-{}-label-{index}", issue.id))
                .shrink()
                .px(5.0)
                .py(1.0)
                .radius(theme::RADIUS_SM)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .child(
                    text(label.clone())
                        .key(format!("issues-row-{}-label-{index}-text", issue.id))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .max_w(96.0)
                        .shrink()
                        .truncate(),
                ),
        );
    }
    let words = col()
        .key(format!("issues-row-{}-words", issue.id))
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(issue.title.clone())
                .key(format!("issues-row-{}-title", issue.id))
                .font(theme::LABEL)
                .color(theme::text())
                .w_full()
                .min_w(0.0)
                .truncate(),
        )
        .child(line2);
    row_el = row_el.child(words);

    let mut meta = row()
        .key(format!("issues-row-{}-right", issue.id))
        .shrink()
        .gap(8.0)
        .center_y();
    let mut has_meta = false;
    if let Some(priority) = issue.priority {
        has_meta = true;
        meta = meta.child(
            text(priority.label().to_string())
                .key(format!("issues-row-{}-priority", issue.id))
                .font(theme::SMALL)
                .color(priority_ink(priority))
                .shrink(),
        );
    }
    if let Some(pill) = issue_row_pr_pill(issue) {
        has_meta = true;
        meta = meta.child(pill);
    }
    if let Some(bot) = issue
        .assignee
        .as_deref()
        .map(str::trim)
        .filter(|bot| !bot.is_empty())
    {
        has_meta = true;
        meta = meta.child(
            bot_avatar(s, bot, 20.0)
                .key(format!("issues-row-{}-assignee", issue.id)),
        );
    }
    if has_meta {
        row_el = row_el.child(meta);
    }
    row_el
}

fn priority_ink(priority: IssuePriority) -> rune::Color {
    match priority {
        IssuePriority::Urgent => theme::danger(),
        IssuePriority::High => theme::warning(),
        IssuePriority::Medium => theme::info(),
        IssuePriority::Low => theme::muted_2(),
    }
}

/// The row's linked PR pill: the first `pulls[]` entry as `repo#number`. A readable PR adds a
/// checks-verdict glyph in the ladder's passing/failing/pending ink; an unreadable PR keeps
/// its plain label and draws no verdict at all.
fn issue_row_pr_pill(issue: &IssueView) -> Option<El> {
    let chip = issue.pulls.first()?;
    let mut pill = row()
        .key(format!("issues-row-{}-pr", issue.id))
        .shrink()
        .gap(4.0)
        .center_y()
        .px(6.0)
        .py(2.0)
        .radius(theme::RADIUS_PILL)
        .fill(theme::panel())
        .border(1.0, theme::line());
    let readable = chip.readable;
    if let Some(verdict) = chip.verdict.filter(|_| readable) {
        pill = pill.child(home_verdict_glyph(
            &format!("issues-row-{}-pr-verdict", issue.id),
            verdict,
        ));
    }
    pill = pill.child(
        text(chip.label())
            .key(format!("issues-row-{}-pr-label", issue.id))
            .font(theme::SMALL)
            .color(if readable { theme::muted() } else { theme::muted_2() })
            .max_w(180.0)
            .shrink()
            .truncate(),
    );
    Some(pill)
}

fn issue_empty_card(key: &str, title: &str, line: &str) -> El {
    col()
        .key(key.to_string())
        .w_full()
        .padding(16.0)
        .gap(4.0)
        .radius(theme::RADIUS_CARD)
        .fill(theme::raised())
        .border(1.0, theme::line())
        .child(
            text(title.to_string())
                .key(format!("{key}-title"))
                .font(theme::LABEL)
                .color(theme::text()),
        )
        .child(
            text(line.to_string())
                .key(format!("{key}-line"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
}

fn issue_no_match_card() -> El {
    issue_empty_card(
        "issues-no-match",
        "No issues match",
        "Try a different search, or clear the filter.",
    )
    .child(
        row()
            .key("issues-clear-filter")
            .w_fit()
            .shrink()
            .mt(8.0)
            .px(8.0)
            .py(4.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(theme::panel())
            .border(1.0, theme::line())
            .role("button")
            .label("Clear filter")
            .focusable(true)
            .tab_always(true)
            .hover_fill(theme::hover())
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(|s: &mut State| s.clear_issue_filters())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.clear_issue_filters();
                    true
                } else {
                    false
                }
            })
            .child(
                text("Clear filter")
                    .key("issues-clear-filter-label")
                    .font(theme::SMALL)
                    .color(theme::text())
                    .shrink(),
            ),
    )
}

fn toggle_issue_group(s: &mut State, status: Status) {
    if s.closed_issue_groups.contains(&status) {
        s.closed_issue_groups.retain(|known| *known != status);
    } else {
        s.closed_issue_groups.push(status);
    }
}

fn property_slug(kind: PropertyKind) -> &'static str {
    match kind {
        PropertyKind::Status => "status",
        PropertyKind::Priority => "priority",
        PropertyKind::Assignee => "assignee",
        PropertyKind::Labels => "labels",
    }
}

fn property_shortcut(kind: PropertyKind) -> &'static str {
    match kind {
        PropertyKind::Status => "S",
        PropertyKind::Priority => "P",
        PropertyKind::Assignee => "A",
        PropertyKind::Labels => "L",
    }
}

fn property_prefix(s: &State, target: &PropertyTarget) -> &'static str {
    match target {
        PropertyTarget::Compose => "issue-compose-chip",
        PropertyTarget::Issue(_) => {
            if matches!(s.page, Page::Issue(_)) {
                "issue-page"
            } else {
                "issues-detail"
            }
        }
    }
}

fn property_chip_key(s: &State, target: &PropertyTarget, kind: PropertyKind) -> String {
    format!("{}-{}", property_prefix(s, target), property_slug(kind))
}

fn property_add_key_for_prefix(prefix: &str) -> String {
    match prefix {
        "issue-compose-chip" => "issue-compose-add-property".to_string(),
        _ => format!("{prefix}-add-property"),
    }
}

fn property_add_key(s: &State, target: &PropertyTarget) -> String {
    property_add_key_for_prefix(property_prefix(s, target))
}

fn issue_bot_name(s: &State, id: &str) -> String {
    s.bot(id)
        .map(|bot| bot.name.clone())
        .or_else(|| {
            s.snapshot
                .captains
                .iter()
                .find(|captain| captain.id == id)
                .map(|captain| captain.name.clone())
        })
        .unwrap_or_else(|| id.to_string())
}

fn property_value_text(s: &State, target: &PropertyTarget, kind: PropertyKind) -> String {
    match kind {
        PropertyKind::Status => s
            .target_status(target)
            .map(|status| status.label().to_string())
            .unwrap_or_default(),
        PropertyKind::Priority => s
            .target_priority(target)
            .flatten()
            .map(|priority| priority.label().to_string())
            .unwrap_or_else(|| "None".to_string()),
        PropertyKind::Assignee => s
            .target_assignee(target)
            .flatten()
            .filter(|id| !id.trim().is_empty())
            .map(|id| issue_bot_name(s, &id))
            .unwrap_or_else(|| "Unassigned".to_string()),
        PropertyKind::Labels => {
            let labels = s.target_labels(target);
            match labels.len() {
                0 => "Labels".to_string(),
                1 => labels[0].clone(),
                count => format!("{} +{}", labels[0], count - 1),
            }
        }
    }
}

fn priority_glyph(key: String, priority: Option<IssuePriority>) -> El {
    let ink = priority.map(priority_ink).unwrap_or(theme::muted_3());
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        Shape::new().fill(disc(x, y, width.min(height) * 0.42), ink)
    })
    .key(key)
    .w(10.0)
    .h(10.0)
    .shrink()
}

fn tag_glyph(key: String) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let ink = theme::muted();
        let left = width * 0.14;
        let right = width * 0.86;
        let top = height * 0.18;
        let bottom = height * 0.82;
        let tip = width * 0.32;
        Shape::new().stroke(
            vec![
                [left, top],
                [width * 0.60, top],
                [right, height * 0.5],
                [width * 0.60, bottom],
                [left, bottom],
            ],
            1.2,
            ink,
        )
        .fill(disc(tip, height * 0.5, 1.2), ink)
    })
    .key(key)
    .w(10.0)
    .h(10.0)
    .shrink()
}

fn issue_property_bar(s: &State, target: &PropertyTarget, prefix: &str) -> El {
    let mut bar = row()
        .key(format!("{prefix}-properties"))
        .w_full()
        .pt(14.0)
        .gap(6.0)
        .center_y()
        .flex_wrap();
    for kind in PropertyKind::ALL {
        bar = bar.child(property_chip(s, target, kind, prefix));
    }
    let add_open = s
        .issue_add_property
        .as_ref()
        .is_some_and(|menu| &menu.target == target);
    bar = bar.child(add_property_button(s, target, prefix, add_open));
    if s.issue_edit_busy && matches!(target, PropertyTarget::Issue(_)) {
        bar = bar.child(
            text("Saving…")
                .key(format!("{prefix}-edit-busy"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    }
    let mut area = col()
        .key(format!("{prefix}-property-area"))
        .w_full()
        .gap(4.0)
        .child(bar);
    if matches!(target, PropertyTarget::Issue(_)) && let Some(error) = &s.issue_edit_error {
        area = area.child(
            text(error.clone())
                .key(format!("{prefix}-edit-error"))
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        );
    }
    area
}

fn property_chip(s: &State, target: &PropertyTarget, kind: PropertyKind, prefix: &str) -> El {
    let key = format!("{prefix}-{}", property_slug(kind));
    let open = s
        .issue_popover
        .as_ref()
        .is_some_and(|popover| &popover.target == target && popover.kind == kind);
    let value = property_value_text(s, target, kind);
    let action_label = match kind {
        PropertyKind::Status => format!("{}, {}", kind.action(), value),
        PropertyKind::Priority => format!("{}, {}", kind.action(), value),
        PropertyKind::Assignee => format!("{}, {}", kind.action(), value),
        PropertyKind::Labels => format!("{}, {}", kind.action(), value),
    };
    let target_press = target.clone();
    let target_keys = target.clone();
    let mut chip = row()
        .key(key.clone())
        .shrink()
        .px(8.0)
        .py(5.0)
        .gap(5.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if open { theme::raised() } else { theme::clear() })
        .border(1.0, if open { theme::border_strong() } else { theme::border() })
        .role("button")
        .label(action_label)
        .help(kind.action())
        .help_keys([property_shortcut(kind)])
        .has_popup(HasPopup::Listbox)
        .expanded(open)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::raised())
        .hover_border(theme::border_strong())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.toggle_property_popover(target_press.clone(), kind))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_property_popover(target_keys.clone(), kind);
                true
            } else {
                false
            }
        });
    let text_color;
    match kind {
        PropertyKind::Status => {
            let status = s.target_status(target).unwrap_or(Status::Todo);
            chip = chip.child(state_glyph(status, format!("{key}-glyph")));
            text_color = status.style().color;
        }
        PropertyKind::Priority => {
            let priority = s.target_priority(target).flatten();
            chip = chip.child(priority_glyph(format!("{key}-glyph"), priority));
            text_color = priority.map(priority_ink).unwrap_or(theme::muted());
        }
        PropertyKind::Assignee => {
            let assigned = s
                .target_assignee(target)
                .flatten()
                .filter(|id| !id.trim().is_empty());
            if let Some(id) = assigned {
                chip = chip.child(bot_avatar(s, &id, 14.0).key(format!("{key}-avatar")));
                text_color = theme::text();
            } else {
                text_color = theme::muted();
            }
        }
        PropertyKind::Labels => {
            chip = chip.child(tag_glyph(format!("{key}-glyph")));
            let has_labels = !s.target_labels(target).is_empty();
            text_color = if has_labels { theme::text() } else { theme::muted() };
        }
    }
    chip = chip
        .child(
            text(value)
                .key(format!("{key}-value"))
                .font(theme::SMALL)
                .color(text_color)
                .max_w(190.0)
                .shrink()
                .truncate(),
        )
        .child(caret(open).key(format!("{key}-caret")).w(12.0).h(12.0));
    chip
}

fn add_property_button(s: &State, target: &PropertyTarget, prefix: &str, open: bool) -> El {
    let key = property_add_key_for_prefix(prefix);
    let target_press = target.clone();
    let target_keys = target.clone();
    let _ = s;
    row()
        .key(key)
        .shrink()
        .size(26.0, 26.0)
        .justify_center()
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if open { theme::raised() } else { theme::clear() })
        .border(1.0, if open { theme::border_strong() } else { theme::border() })
        .role("button")
        .label("Add property")
        .help("Add property")
        .expanded(open)
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::raised())
        .hover_border(theme::border_strong())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.toggle_add_property_menu(target_press.clone()))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_add_property_menu(target_keys.clone());
                true
            } else {
                false
            }
        })
        .child(text("+").font(theme::LABEL).color(theme::muted()).shrink())
}

fn property_popover_layer(s: &State) -> Option<El> {
    if let Some(open) = &s.issue_popover {
        if matches!(open.target, PropertyTarget::Compose) && s.issue_compose.is_none() {
            return None;
        }
        return Some(property_popover(s, &open.target, open.kind));
    }
    if let Some(menu) = &s.issue_add_property {
        if matches!(menu.target, PropertyTarget::Compose) && s.issue_compose.is_none() {
            return None;
        }
        return Some(add_property_menu(s, &menu.target));
    }
    None
}

fn popover_shell(key: &str, label: String, anchor: String, width: f32) -> El {
    let [ring, drop] = theme::overlay_shadow();
    col()
        .key(key.to_string())
        .w(width)
        .shrink()
        .padding(4.0)
        .gap(2.0)
        .radius(theme::RADIUS_CARD)
        .fill(theme::popover())
        .border(1.0, theme::border())
        .box_shadow(ring)
        .box_shadow(drop)
        .role("listbox")
        .label(label)
        .anchored(anchor, Side::Bottom, Align::Start, 6.0)
        .modal(true, |s: &mut State| s.close_issue_popover())
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Escape) {
                s.close_issue_popover();
                true
            } else {
                false
            }
        })
        .transition(Transition::offset(0.0, 4.0).combined(Transition::opacity()))
        .transition_motion(theme::MOTION_FAST, theme::MOTION_FAST)
}

fn popover_caption(key: String, label: &str) -> El {
    text(label.to_string())
        .key(key)
        .font(theme::CAPTION)
        .color(theme::muted())
        .w_full()
        .px(8.0)
        .pt(6.0)
        .pb(2.0)
}

fn popover_option_row(key: String, label: String, selected: bool) -> El {
    row()
        .key(key)
        .w_full()
        .shrink()
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("option")
        .label(label)
        .checked(selected)
        .fill(if selected { theme::selected() } else { theme::clear() })
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::raised())
        .focus_ring(1.0, 2.0, theme::accent())
}

fn property_popover(s: &State, target: &PropertyTarget, kind: PropertyKind) -> El {
    let prefix = property_prefix(s, target);
    let anchor = property_chip_key(s, target, kind);
    let width = match kind {
        PropertyKind::Status => 236.0,
        PropertyKind::Priority => 212.0,
        PropertyKind::Assignee => 280.0,
        PropertyKind::Labels => 264.0,
    };
    let mut menu = popover_shell(
        "issues-property-popover",
        format!("{} options", kind.label()),
        anchor,
        width,
    );
    match kind {
        PropertyKind::Status => {
            let current = s.target_status(target).unwrap_or(Status::Todo);
            for (caption, group) in [
                ("Open", vec![Status::Todo, Status::InProgress, Status::InReview]),
                ("Closed", vec![Status::Done, Status::Canceled]),
            ] {
                let caption_key = format!("issues-status-group-{}", caption.to_lowercase());
                menu = menu.child(popover_caption(caption_key, &caption.to_uppercase()));
                for status in group {
                    let key = format!("issues-status-{}", status.as_str());
                    let selected = current == status;
                    let press_target = target.clone();
                    let key_target = target.clone();
                    let row_el = popover_option_row(key.clone(), status.label().to_string(), selected)
                        .on_press(move |s: &mut State| s.select_issue_status(press_target.clone(), status))
                        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                            if matches!(event.key, rune::Key::Enter)
                                || matches!(&event.key, rune::Key::Text(value) if value == " ")
                            {
                                s.select_issue_status(key_target.clone(), status);
                                true
                            } else {
                                false
                            }
                        })
                        .child(state_glyph(status, format!("{key}-glyph")))
                        .child(
                            text(status.label())
                                .key(format!("{key}-label"))
                                .font(theme::SMALL)
                                .color(status.style().color)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        );
                    let row_el = if selected {
                        row_el.child(check_mark(format!("{key}-check"), theme::accent()))
                    } else {
                        row_el
                    };
                    menu = menu.child(row_el);
                }
            }
        }
        PropertyKind::Priority => {
            let current = s.target_priority(target).flatten();
            let option_prefix = match target {
                PropertyTarget::Compose => "issue-compose-priority",
                PropertyTarget::Issue(_) => "issues-priority",
            };
            let none_key = format!("{option_prefix}-none");
            let press_target = target.clone();
            let key_target = target.clone();
            let row_el = popover_option_row(none_key.clone(), "No priority".to_string(), current.is_none())
                .on_press(move |s: &mut State| s.select_issue_priority(press_target.clone(), None))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.select_issue_priority(key_target.clone(), None);
                        true
                    } else {
                        false
                    }
                })
                .child(priority_glyph(format!("{none_key}-glyph"), None))
                .child(
                    text("No priority")
                        .key(format!("{none_key}-label"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                );
            menu = menu.child(if current.is_none() {
                row_el.child(check_mark(format!("{none_key}-check"), theme::accent()))
            } else {
                row_el
            });
            for priority in IssuePriority::ALL {
                let key = format!("{option_prefix}-{}", priority.as_str());
                let selected = current == Some(priority);
                let press_target = target.clone();
                let key_target = target.clone();
                let row_el = popover_option_row(key.clone(), priority.label().to_string(), selected)
                    .on_press(move |s: &mut State| s.select_issue_priority(press_target.clone(), Some(priority)))
                    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                        if matches!(event.key, rune::Key::Enter)
                            || matches!(&event.key, rune::Key::Text(value) if value == " ")
                        {
                            s.select_issue_priority(key_target.clone(), Some(priority));
                            true
                        } else {
                            false
                        }
                    })
                    .child(priority_glyph(format!("{key}-glyph"), Some(priority)))
                    .child(
                        text(priority.label())
                            .key(format!("{key}-label"))
                            .font(theme::SMALL)
                            .color(priority_ink(priority))
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    );
                menu = menu.child(if selected {
                    row_el.child(check_mark(format!("{key}-check"), theme::accent()))
                } else {
                    row_el
                });
            }
        }
        PropertyKind::Assignee => {
            let current = s
                .target_assignee(target)
                .flatten()
                .filter(|id| !id.trim().is_empty());
            let option_prefix = match target {
                PropertyTarget::Compose => "issue-compose-assignee",
                PropertyTarget::Issue(_) => "issues-assignee",
            };
            let none_key = format!("{option_prefix}-none");
            let press_target = target.clone();
            let key_target = target.clone();
            let row_el = popover_option_row(none_key.clone(), "Unassigned".to_string(), current.is_none())
                .on_press(move |s: &mut State| s.select_issue_assignee(press_target.clone(), None))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.select_issue_assignee(key_target.clone(), None);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text("Unassigned")
                        .key(format!("{none_key}-label"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                );
            menu = menu.child(if current.is_none() {
                row_el.child(check_mark(format!("{none_key}-check"), theme::accent()))
            } else {
                row_el
            });
            let options = s.property_assignee_options(target);
            if options.is_empty() {
                menu = menu.child(
                    text("No bots are available to assign.")
                        .key(format!("{option_prefix}-empty"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .px(8.0)
                        .py(6.0)
                        .wrap(),
                );
            } else {
                menu = menu.child(popover_caption(
                    format!("{option_prefix}-caption"),
                    "BOTS",
                ));
            }
            for (id, name) in options {
                let key = format!("{option_prefix}-{id}");
                let selected = current.as_deref() == Some(id.as_str());
                let press_id = id.clone();
                let press_target = target.clone();
                let key_id = id.clone();
                let key_target = target.clone();
                let row_el = popover_option_row(key.clone(), name.clone(), selected)
                    .on_press(move |s: &mut State| {
                        s.select_issue_assignee(press_target.clone(), Some(press_id.clone()))
                    })
                    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                        if matches!(event.key, rune::Key::Enter)
                            || matches!(&event.key, rune::Key::Text(value) if value == " ")
                        {
                            s.select_issue_assignee(key_target.clone(), Some(key_id.clone()));
                            true
                        } else {
                            false
                        }
                    });
                let row_el = if s.bot(&id).is_some() || s.snapshot.captains.iter().any(|c| c.id == id)
                {
                    row_el.child(bot_avatar(s, &id, 18.0).key(format!("{key}-portrait")))
                } else {
                    row_el
                };
                let row_el = row_el.child(
                    text(name)
                        .key(format!("{key}-label"))
                        .font(theme::SMALL)
                        .color(theme::text())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                );
                menu = menu.child(if selected {
                    row_el.child(check_mark(format!("{key}-check"), theme::accent()))
                } else {
                    row_el
                });
            }
        }
        PropertyKind::Labels => {
            let input_key = match target {
                PropertyTarget::Compose => "issue-compose-labels-input".to_string(),
                PropertyTarget::Issue(_) => "issues-labels-input".to_string(),
            };
            let edit_target = target.clone();
            let submit_target = target.clone();
            let label_input = s.property_label_input(target).cloned().unwrap_or_default();
            let mut field = text_input(&label_input, theme::SMALL)
                .key(input_key.clone())
                .label_static("Add a label")
                .single_line()
                .autofocus()
                .w_full()
                .h(30.0)
                .px(8.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(theme::raised())
                .color(theme::text())
                .placeholder("Type a name to create a label", theme::muted())
                .border(1.0, theme::line())
                .focus_border(theme::accent())
                .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
                    s.disarm_issue_compose_escape();
                    tx.instant();
                })
                .on_edit_opt(move |s: &mut State| s.property_label_input_mut(&edit_target));
            field = field.on_submit(move |s: &mut State, _: &mut rune::Tx| {
                s.add_issue_label(submit_target.clone());
            });
            menu = menu.child(field);
            let options = s.property_label_options(target);
            if options.is_empty() {
                menu = menu.child(
                    text("No labels yet.")
                        .key(format!("{prefix}-labels-empty"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .px(8.0)
                        .py(6.0),
                );
            }
            let current = s.target_labels(target);
            for (index, label) in options.iter().enumerate() {
                let key = format!("{prefix}-label-option-{index}");
                let selected = current.iter().any(|known| known == label);
                let press_target = target.clone();
                let press_label = label.clone();
                let key_target = target.clone();
                let key_label = label.clone();
                let row_el = popover_option_row(key.clone(), label.clone(), selected)
                    .on_press(move |s: &mut State| {
                        s.toggle_issue_label(press_target.clone(), &press_label)
                    })
                    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                        if matches!(event.key, rune::Key::Enter)
                            || matches!(&event.key, rune::Key::Text(value) if value == " ")
                        {
                            s.toggle_issue_label(key_target.clone(), &key_label);
                            true
                        } else {
                            false
                        }
                    })
                    .child(tag_glyph(format!("{key}-glyph")))
                    .child(
                        text(label.clone())
                            .key(format!("{key}-label"))
                            .font(theme::SMALL)
                            .color(if selected { theme::text() } else { theme::muted() })
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    );
                menu = menu.child(if selected {
                    row_el.child(check_mark(format!("{key}-check"), theme::accent()))
                } else {
                    row_el
                });
            }
            if matches!(target, PropertyTarget::Issue(_))
                && let Some(error) = &s.issue_edit_error
            {
                menu = menu.child(
                    text(error.clone())
                        .key(format!("{prefix}-labels-error"))
                        .font(theme::SMALL)
                        .color(theme::danger())
                        .w_full()
                        .px(8.0)
                        .py(4.0)
                        .wrap(),
                );
            }
        }
    }
    menu
}

fn add_property_menu(s: &State, target: &PropertyTarget) -> El {
    let anchor = property_add_key(s, target);
    let mut menu = popover_shell(
        "issues-add-property-menu",
        "Add property".to_string(),
        anchor,
        220.0,
    );
    for kind in PropertyKind::ALL {
        let value = property_value_text(s, target, kind);
        let key = format!("issues-add-property-{}", property_slug(kind));
        let press_target = target.clone();
        let key_target = target.clone();
        menu = menu.child(
            popover_option_row(key.clone(), format!("{}: {value}", kind.label()), false)
                .role("button")
                .on_press(move |s: &mut State| s.open_property_from_add(press_target.clone(), kind))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.open_property_from_add(key_target.clone(), kind);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    col()
                        .w_full()
                        .gap(0.0)
                        .child(
                            text(kind.label())
                                .key(format!("{key}-label"))
                                .font(theme::SMALL)
                                .color(theme::text()),
                        )
                        .child(
                            text(value)
                                .key(format!("{key}-value"))
                                .font(theme::SMALL)
                                .color(theme::muted())
                                .truncate(),
                        ),
                ),
        );
    }
    menu
}

fn issue_detail(s: &State, issue: &IssueView) -> El {
    let id = issue.qualified();
    let target = PropertyTarget::Issue(id.clone());
    let mut body = col()
        .key(format!("issues-detail-content-{}", issue.id))
        .w_full()
        .px(14.0)
        .pt(24.0)
        .pb(24.0)
        .child(
            text(issue.title.clone())
                .key("issues-detail-title")
                .font(theme::TITLE)
                .color(theme::text())
                .w_full()
                .wrap(),
        )
        .child(
            text(issue.short_id())
                .key("issues-detail-id")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0),
        );
    if !issue.project.trim().is_empty() {
        body = body.child(
            text(format!("in {}", s.project_name(&issue.project)))
                .key("issues-detail-project")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
                .truncate(),
        );
    }
    body = body
        .child(
            text(format!("Filed by {}", filed_by(s, issue)))
                .key("issues-detail-filed-by")
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(4.0)
                .w_full()
                .wrap(),
        )
        .child(issue_property_bar(s, &target, "issues-detail"));
    if let Some(error) = &s.issue_detail_error {
        body = body.child(
            text(error.clone())
                .key("issues-detail-refresh-error")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap()
                .pt(8.0),
        );
    }
    if !issue.pulls.is_empty() || !issue.dispatches.is_empty() || !issue.threads.is_empty() {
        body = body.child(issue_chips(s, issue, "issues-detail"));
    } else if let Some(url) = issue.pull_request.clone() {
        let press_url = url.clone();
        let label = match crate::state::pull_number_of_url(&url) {
            Some(number) => format!("Pull request #{number}"),
            None => "Pull request".to_string(),
        };
        body = body.child(
            row()
                .key("issues-detail-pull")
                .w_full()
                .pt(12.0)
                .child(quiet_button("issue-pull-request", &label, move |s: &mut State| {
                    s.open_pull(&press_url);
                })),
        );
    }
    body = body.child(match issue.body() {
        Some(body) => crate::parts::prose("issues-detail-body", body).mt(24.0),
        None => text("No description yet.")
            .key("issues-detail-body-empty")
            .font(theme::BODY)
            .color(theme::muted())
            .mt(24.0),
    });
    body = body.child(issue_comments(s, issue));
    col()
        .key("issues-detail")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("issues-detail-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(body),
        )
        .child(issue_comment_composer(s, issue))
}

/// The issue's activity: the comments the wire carries, one quiet card each. There are no
/// other timeline entry kinds on the payload, so there are no filter tabs; a comment that a
/// dispatch produced names that dispatch and opens it.
fn issue_comments(s: &State, issue: &IssueView) -> El {
    let mut section = col()
        .key("issues-comments")
        .w_full()
        .pt(24.0)
        .gap(10.0)
        .child(
            row()
                .key("issues-comments-heading")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("Activity")
                        .key("issues-comments-caption")
                        .font(theme::CAPTION)
                        .color(theme::muted())
                        .shrink(),
                )
                .child(
                    text(if issue.comments.len() == 1 {
                        "1 comment".to_string()
                    } else {
                        format!("{} comments", issue.comments.len())
                    })
                    .key("issues-comments-count")
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink(),
                ),
        );
    if issue.comments.is_empty() {
        return section.child(
            text("No comments yet.")
                .key("issues-comments-empty")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    for (index, comment) in issue.comments.iter().enumerate() {
        let key = format!("issues-comment-{index}");
        let mut head = row()
            .key(format!("{key}-head"))
            .w_full()
            .gap(6.0)
            .center_y()
            .child(
                text(issue_bot_name(s, &comment.bot))
                    .key(format!("{key}-bot"))
                    .font(theme::LABEL)
                    .color(theme::text())
                    .shrink(),
            );
        if !comment.at.trim().is_empty() {
            head = head.child(
                text(comment.at.clone())
                    .key(format!("{key}-at"))
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink(),
            );
        }
        head = head.child(el().grow(1.0).min_w(0.0));
        if let Some(dispatch) = comment
            .dispatch
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let press_id = dispatch.to_string();
            let key_id = dispatch.to_string();
            head = head.child(
                row()
                    .key(format!("{key}-dispatch"))
                    .shrink()
                    .px(6.0)
                    .py(2.0)
                    .radius(theme::RADIUS_CONTROL)
                    .border(1.0, theme::line())
                    .role("button")
                    .label(format!("Open dispatch {}", short_issue_id(dispatch)))
                    .help("Open dispatch")
                    .focusable(true)
                    .tab_always(true)
                    .hover_fill(theme::raised())
                    .focus_ring(1.0, 2.0, theme::accent())
                    .on_press(move |s: &mut State| {
                        s.open_dispatch_diff(&press_id, None);
                    })
                    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                        if matches!(event.key, rune::Key::Enter)
                            || matches!(&event.key, rune::Key::Text(value) if value == " ")
                        {
                            s.open_dispatch_diff(&key_id, None);
                            true
                        } else {
                            false
                        }
                    })
                    .child(
                        text(format!("dispatch {}", short_issue_id(dispatch)))
                            .key(format!("{key}-dispatch-label"))
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .shrink(),
                    ),
            );
        }
        let mut card = col()
            .key(key.clone())
            .w_full()
            .shrink()
            .px(10.0)
            .py(8.0)
            .gap(6.0)
            .radius(theme::RADIUS_CARD)
            .fill(theme::panel())
            .border(1.0, theme::line())
            .child(head);
        if !comment.body.trim().is_empty() {
            card = card.child(crate::parts::prose(
                &format!("{key}-body"),
                comment.body.as_str(),
            ));
        }
        section = section.child(card);
    }
    section
}

/// The pinned comment composer: the draft stays in state, the posting bot is the filing bot
/// (else the root bot) as the route requires, Post sends only when there are words, a refusal
/// keeps the draft and shows the daemon's words, and a success clears it.
fn issue_comment_composer(s: &State, issue: &IssueView) -> El {
    let key = issue.qualified();
    let submit_key = key.clone();
    let bot = s.issue_comment_bot(issue);
    let bot_name = bot
        .as_deref()
        .map(|id| issue_bot_name(s, id))
        .unwrap_or_else(|| "no bot".to_string());
    let busy = s.issue_comment_busy;
    let ready = !s.issue_comment.text.trim().is_empty() && !busy && bot.is_some();
    let field = text_input(&s.issue_comment, theme::SMALL)
        .key("issue-comment-field")
        .label_static("Comment on this issue")
        .w_full()
        .min_h(52.0)
        .px(10.0)
        .py(8.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::raised())
        .color(theme::text())
        .placeholder("Write a comment", theme::muted())
        .border(1.0, theme::line())
        .focus_border(theme::accent())
        .on_edit(|s: &mut State| &mut s.issue_comment)
        .on_submit(move |s: &mut State, _: &mut rune::Tx| {
            s.submit_issue_comment(&submit_key);
        });
    let press_key = key.clone();
    let keyboard_key = key;
    let submit_row = row()
        .key("issue-comment-submit")
        .shrink()
        .px(10.0)
        .py(6.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(if ready { theme::accent() } else { theme::clear() })
        .role("button")
        .label("Post comment")
        .focusable(true)
        .tab_always(true)
        .hover_fill(if ready { theme::accent() } else { theme::hover() })
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.submit_issue_comment(&press_key))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.submit_issue_comment(&keyboard_key);
                true
            } else {
                false
            }
        })
        .child(
            text(if busy { "Posting…" } else { "Post comment" })
                .key("issue-comment-submit-label")
                .font(theme::SMALL)
                .color(if ready { theme::on_accent() } else { theme::muted() })
                .shrink(),
        );
    let mut footer = col()
        .key("issues-detail-composer")
        .w_full()
        .shrink()
        .px(14.0)
        .py(10.0)
        .gap(6.0)
        .fill(theme::panel())
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(field)
        .child(
            row()
                .key("issue-comment-actions")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(format!("Comment as {bot_name}"))
                        .key("issue-comment-identity")
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(submit_row),
        );
    if let Some(error) = &s.issue_comment_error {
        footer = footer.child(
            text(error.clone())
                .key("issue-comment-error")
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        );
    }
    footer
}

/// The issue payload's linked chips: pull requests, dispatches and threads, each section only
/// when the wire gave rows. A PR chip opens the PR pane, a dispatch chip opens the dispatch
/// surface, a thread chip opens that conversation. Unreadable GitHub chips say so plainly.
fn issue_chips(s: &State, issue: &IssueView, prefix: &str) -> El {
    let mut block = col().key(format!("{prefix}-chips")).w_full().pt(16.0).gap(6.0);
    if !issue.pulls.is_empty() {
        block = block.child(issue_chip_section(format!("{prefix}-pulls"), "PULL REQUESTS",
            issue.pulls.iter().enumerate().map(|(index, chip)| {
                issue_pull_chip_row(s, &format!("{prefix}-pull-{index}"), chip)
            }).collect()));
    }
    if !issue.dispatches.is_empty() {
        block = block.child(issue_chip_section(format!("{prefix}-dispatches"), "DISPATCHES",
            issue.dispatches.iter().enumerate().map(|(index, chip)| {
                issue_dispatch_chip_row(s, &format!("{prefix}-dispatch-{index}"), chip)
            }).collect()));
    }
    if !issue.threads.is_empty() {
        block = block.child(issue_chip_section(format!("{prefix}-threads"), "THREADS",
            issue.threads.iter().enumerate().map(|(index, chip)| {
                issue_thread_chip_row(s, &format!("{prefix}-thread-{index}"), chip)
            }).collect()));
    }
    block
}

fn issue_chip_section(key: String, caption: &str, rows: Vec<El>) -> El {
    col().key(key.clone()).w_full().gap(4.0)
        .child(text(caption.to_string()).key(format!("{key}-caption"))
            .font(theme::CAPTION).color(theme::muted()).w_full())
        .children(rows)
}

fn chip_button_shell(key: String, label: String) -> El {
    row().key(key).w_full().shrink().px(6.0).py(4.0).gap(6.0).center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button").label(label)
        .focusable(true).tab_always(true)
        .hover_fill(theme::hover()).focus_ring(1.0, 2.0, theme::accent())
}

fn issue_pull_chip_row(s: &State, key: &str, chip: &IssuePullChip) -> El {
    let _ = s;
    let label = chip.label();
    let mut row_el = chip_button_shell(
        key.to_string(),
        format!("Open pull request {label}"),
    );
    let press_url = chip.url.clone();
    let key_url = press_url.clone();
    row_el = row_el
        .on_press(move |s: &mut State| s.open_pull(&press_url))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_pull(&key_url);
                true
            } else {
                false
            }
        })
        .child(text(label.clone()).key(format!("{key}-label"))
            .font(theme::LABEL).color(theme::text()).shrink());
    if chip.readable {
        if let Some(title) = &chip.title {
            row_el = row_el.child(text(title.clone()).key(format!("{key}-title"))
                .font(theme::SMALL).color(theme::muted()).grow(1.0).min_w(0.0).truncate());
        } else {
            row_el = row_el.child(el().grow(1.0).min_w(0.0));
        }
        if let Some(state) = chip.state_label() {
            row_el = row_el.child(text(state).key(format!("{key}-state"))
                .font(theme::SMALL).color(theme::muted()).shrink());
        }
        if let Some(verdict) = chip.verdict_label() {
            let ink = if chip.verdict == Some(PullVerdict::Failing) {
                theme::danger()
            } else {
                theme::muted()
            };
            row_el = row_el.child(text(verdict.to_string()).key(format!("{key}-verdict"))
                .font(theme::SMALL).color(ink).shrink());
        }
    } else {
        row_el = row_el.child(el().grow(1.0).min_w(0.0));
    }
    let error_line = if !chip.readable {
        Some(match &chip.error {
            Some(error) => format!("Could not read from GitHub: {error}"),
            None => "Could not read from GitHub.".to_string(),
        })
    } else {
        chip.error.as_ref().map(|error| format!("Checks could not be read: {error}"))
    };
    if let Some(error) = error_line {
        col().key(format!("{key}-group")).w_full().shrink().gap(1.0)
            .child(row_el)
            .child(text(error).key(format!("{key}-error"))
                .font(theme::SMALL).color(theme::danger()).w_full().wrap().pl(6.0))
    } else {
        row_el
    }
}

fn dispatch_chip_state(state: &str) -> &str {
    match state {
        "queued" => "waiting",
        "running" => "working",
        other => other,
    }
}

fn issue_dispatch_chip_row(s: &State, key: &str, chip: &IssueDispatchChip) -> El {
    let state = dispatch_chip_state(&chip.state);
    let danger = matches!(chip.state.as_str(), "failed" | "cancelled");
    let id = if chip.id.is_empty() { key.to_string() } else { chip.id.clone() };
    let press_id = id.clone();
    let key_id = id.clone();
    let mut row_el = chip_button_shell(
        format!("{key}-button"),
        format!("Open dispatch {} — {state}", short_issue_id(&id)),
    )
    .on_press(move |s: &mut State| { s.open_dispatch_diff(&press_id, None); })
    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
        if matches!(event.key, rune::Key::Enter)
            || matches!(&event.key, rune::Key::Text(value) if value == " ")
        {
            s.open_dispatch_diff(&key_id, None);
            true
        } else {
            false
        }
    });
    let mut main = row().w_full().gap(6.0).center_y();
    if !state.is_empty() {
        main = main.child(text(state.to_string()).key(format!("{key}-state"))
            .font(theme::SMALL).color(if danger { theme::danger() } else { theme::muted() }).shrink());
    }
    if matches!(chip.state.as_str(), "settled" | "failed" | "cancelled")
        && let Some(ms) = chip.duration_ms
    {
        main = main.child(text(crate::state::duration_label(ms)).key(format!("{key}-duration"))
            .font(theme::SMALL).color(theme::muted()).shrink());
    }
    if let Some(summary) = chip.summary.as_deref().map(str::trim).filter(|summary| !summary.is_empty()) {
        main = main.child(text(summary.to_string()).key(format!("{key}-summary"))
            .font(theme::SMALL).color(theme::text()).grow(1.0).min_w(0.0).truncate());
    } else {
        main = main.child(el().grow(1.0).min_w(0.0));
    }
    if !chip.at.trim().is_empty() {
        main = main.child(text(chip.at.clone()).key(format!("{key}-at"))
            .font(theme::SMALL).color(theme::muted()).shrink());
    }
    row_el = row_el.child(main);
    let _ = s;
    row_el
}

fn issue_thread_chip_row(s: &State, key: &str, chip: &IssueThreadChip) -> El {
    let bot_name = chip.bot.as_deref().and_then(|bot| {
        s.bot(bot).map(|known| known.name.clone())
            .or_else(|| s.snapshot.captains.iter().find(|known| known.id == bot).map(|known| known.name.clone()))
    });
    let project_name = chip.project.as_deref().filter(|project| !project.trim().is_empty())
        .map(|project| s.project_name(project));
    let shown_name = bot_name.clone().or_else(|| project_name.clone())
        .unwrap_or_else(|| short_issue_id(&chip.id));
    let unread = crate::attention::Unread::new(chip.unread, chip.unread_count);
    let label = crate::attention::with_unread(&format!("Open thread {shown_name}"), unread);
    let press_id = chip.id.clone();
    let key_id = chip.id.clone();
    let mut row_el = chip_button_shell(format!("{key}-button"), label)
        .on_press(move |s: &mut State| s.open_thread(&press_id))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_thread(&key_id);
                true
            } else {
                false
            }
        });
    row_el = row_el.child(text(shown_name).key(format!("{key}-bot"))
        .font(theme::SMALL).color(theme::text()).shrink());
    if let (Some(bot), Some(project)) = (bot_name.as_ref(), project_name.as_ref())
        && bot != project
    {
        row_el = row_el.child(text(project.clone()).key(format!("{key}-project"))
            .font(theme::SMALL).color(theme::muted()).shrink());
    }
    row_el = row_el.child(el().grow(1.0).min_w(0.0));
    if unread.is_unread() {
        row_el = row_el.child(text(unread.label()).key(format!("{key}-unread"))
            .font(theme::SMALL).color(theme::text()).shrink());
    }
    row_el
}

/// One sidebar toggle: a small panel glyph, open or closed, and the words that name the
/// effect. The accessibility name is those same words, and `expanded` says whether the
/// sidebar it controls is showing, so the control is never an unlabeled icon.
fn sidebar_control(
    key: &str,
    label: &str,
    open: bool,
    controls: &str,
    press: fn(&mut State),
) -> El {
    let on_key = press;
    row()
        .key(key.to_string())
        .shrink()
        .px(8.0)
        .py(4.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label(label.to_string())
        .help(label.to_string())
        .expanded(open)
        .controls(controls.to_string())
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .focus_fill(theme::hover())
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                on_key(s);
                true
            } else {
                false
            }
        })
        .child(sidebar_glyph(open, controls == "issues-pane").key(format!("{key}-glyph")))
}

/// A sidebar in miniature: its frame, and its first column filled when it is open. Muted ink
/// only; focus is the one accent mark, and it belongs to the control, not the glyph.
fn sidebar_glyph(open: bool, right_side: bool) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (left, top) = (width * 0.16, height * 0.18);
        let (right, bottom) = (width * 0.84, height * 0.82);
        let frame = vec![[left, top], [right, top], [right, bottom], [left, bottom]];
        let mut shape = Shape::new().stroke_with(frame, true, 1.0, LineCap::Round, theme::muted());
        if open {
            shape = shape.rect(
                [if right_side { right - width * 0.26 - 1.2 } else { left + 1.2 },
                    top + 1.2, width * 0.26, bottom - top - 2.4],
                theme::muted(),
            );
        }
        let x = width * 0.64;
        let y = height * 0.5;
        let points = if open {
            vec![[x + 1.0, y - 2.0], [x - 1.0, y], [x + 1.0, y + 2.0]]
        } else {
            vec![[x - 1.0, y - 2.0], [x + 1.0, y], [x - 1.0, y + 2.0]]
        };
        shape = shape.stroke(points, 1.0, theme::muted());
        shape
    })
    .w(13.0)
    .h(13.0)
    .shrink()
}

fn settings(s: &State) -> El {
    let mut content = col().key("settings-content").w(theme::MEASURE).shrink().pt(44.0).pb(32.0).gap(16.0)
        .child(text("Settings").key("settings-title").font(theme::TITLE).color(theme::text()))
        .child(text("Choose the engine Monkey runs on and review setup.").key("settings-description").font(theme::BODY).color(theme::muted()).wrap());
    if let Some(error) = &s.setup_error {
        content = content.child(text(error.clone()).key("settings-error").font(theme::BODY).color(theme::danger()).wrap());
    }
    content = content.child(col().key("settings-engine").w_full().gap(6.0)
        .child(text("Engine").key("settings-engine-title").font(theme::CAPTION).color(theme::muted()))
        .child(if s.engine.engines.is_empty() {
            text("Run setup again to choose an engine and connect a model endpoint.")
                .key("settings-engine-empty").font(theme::SMALL).color(theme::muted()).w_full().wrap()
        } else {
            crate::onboarding::engine_options::<State>(
                "settings-engine",
                &s.engine.engines,
                s.engine.kind.as_deref(),
                s.engine_busy.as_deref(),
                |s: &mut State, kind: &str| { s.select_engine(kind); },
            )
        }));
    if let Some(error) = &s.engine_error {
        content = content.child(text(error.message()).key("settings-engine-error").font(theme::SMALL).color(theme::danger()).wrap());
    }
    if let Some(settings_page) = crate::engine_settings::section(s) {
        content = content.child(settings_page);
    }
    content = content.child(crate::route::settings_section(s));
    content = content.child(crate::doctor::settings_section(s));
    content = content.child(row().key("settings-setup").role("button").label("Run setup again").focusable(true).tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.restart_setup())
        .on_key(|s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                s.restart_setup(); true
            } else { false }
        })
        .child(text("Run setup again").font(theme::LABEL).color(theme::text())));
    content = content.child(settings_credits());
    content = content.child(crate::shortcuts::settings_section());
    col().key("settings").w_full().grow(1.0).min_h(0.0).min_w(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(row().key("settings-center").w_full().justify_center().child(content))
}

/// The bot portraits' licence credits: the CC-BY assets credited in full beneath a quiet
/// summary line, wrapping cleanly inside the Settings column.
fn settings_credits() -> El {
    let mut section = col()
        .key("settings-credits")
        .w_full()
        .gap(6.0)
        .pt(16.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(
            text("Credits")
                .key("settings-credits-title")
                .font(theme::CAPTION)
                .color(theme::muted()),
        )
        .child(
            text("Bot portraits: CC-BY assets credited beneath")
                .key("settings-credits-summary")
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    for credit in crate::avatars::CREDITS {
        section = section.child(
            text(credit.line)
                .key(format!("settings-credits-{}", credit.id))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .w_full()
                .wrap(),
        );
    }
    section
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
    let filed_by = filed_by(s, issue);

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
                    text(format!("Filed by {filed_by}"))
                    .key("issue-byline-filed")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .wrap(),
                ),
        );
    let reading = if !issue.pulls.is_empty()
        || !issue.dispatches.is_empty()
        || !issue.threads.is_empty()
    {
        reading.child(issue_chips(s, issue, "issue-page"))
    } else if let Some(url) = issue.pull_request.clone() {
        let press_url = url.clone();
        let label = match crate::state::pull_number_of_url(&url) {
            Some(number) => format!("Pull request #{number}"),
            None => "Pull request".to_string(),
        };
        reading.child(row().key("issue-pull-request-row").w_full().pt(10.0)
            .child(quiet_button("issue-pull-request", &label, move |s: &mut State| {
                s.open_pull(&press_url);
            })))
    } else {
        reading
    };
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

    let property_panel = col()
        .key("property-status")
        .w_full()
        .gap(6.0)
        .pt(8.0)
        .child(
            text(caption)
                .key("issue-properties-caption")
                .font(theme::CAPTION)
                .color(theme::muted()),
        )
        .child(issue_property_bar(
            s,
            &PropertyTarget::Issue(issue.qualified()),
            "issue-page",
        ));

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
                    text(filed_by.clone())
                        .key("property-filed-value")
                        .font(theme::BODY)
                        .color(theme::text()),
                ),
        );

    let mut activity_rows = col().key("issue-activity").w_full().pt(8.0).gap(8.0);
    activity_rows = activity_rows.child(
        text(activity)
            .key("issue-activity-caption")
            .font(theme::CAPTION)
            .color(theme::muted()),
    );
    let facts = [
        format!("Filed by {filed_by}"),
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
                        .child(property_panel)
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

    row()
        .key("thread")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(content)
}

/// One row in the virtualized timeline, with the stable key its element carries across
/// commits. Rows are derived from the snapshot the way the flat column used to derive its
/// children; only the rows the viewport and its overscan touch are built into elements.
#[derive(Clone)]
struct TranscriptRowSpec {
    key: String,
    kind: TranscriptRowKind,
}

#[derive(Clone)]
enum TranscriptRowKind {
    HomeHeading,
    ConversationHeading(String),
    LastAt(String),
    CatchUp(String),
    Empty,
    Entry(usize),
    ToolGroup(usize, usize),
    Journal(usize),
    AloneDispatch(String),
    ProposalAsk(String),
    Ask(String),
    Work(usize),
}

/// The row key a live work row carries: its entry's own key when the daemon named one, so the
/// streamed block and the stored entry are the same row, same node, same measured height.
fn work_row_key(row: &crate::state::LiveWorkRow, index: usize) -> String {
    crate::state::live_work_key(row, index)
}

/// Flattens the conversation group into keyed rows for the virtualized timeline: the heading
/// and its quiet lines, the entries (with contiguous tool runs kept as one row and superseded
/// journal entries dropped), detached dispatches, proposed and open asks, and live work rows,
/// in the same reading order the flat column drew them.
fn transcript_row_specs(s: &State) -> Vec<TranscriptRowSpec> {
    let mut rows = Vec::new();
    let mut push = |key: String, kind: TranscriptRowKind| rows.push(TranscriptRowSpec { key, kind });
    // The page title belongs to the content: the root's conversation is the wordmark, and any
    // other conversation is named by its bot, so a page with the rail closed still says where
    // the person is. The name is the daemon's; nothing is derived from an id.
    if s.page == Page::Home {
        push("home-heading".to_string(), TranscriptRowKind::HomeHeading);
    } else if let Some(name) = s.conversation_title() {
        push("conversation-heading".to_string(), TranscriptRowKind::ConversationHeading(name));
    }
    let shown = s.shown_thread();
    let said = shown.map(|thread| thread.entries.as_slice()).unwrap_or_default();
    if let Some(thread) = shown
        && let Some(at) = s.snapshot.home.threads.iter()
            .find(|brief| brief.id == thread.id)
            .map(|brief| brief.last_at.as_str())
            .filter(|at| !at.is_empty())
    {
        push("conversation-last-at".to_string(), TranscriptRowKind::LastAt(format!("Last message · {at}")));
    }
    if let Some(bot) = s.shown_bot() {
        let catch_up = if bot.kind == crate::state::BotKind::Root {
            &s.snapshot.home.root_catch_up
        } else {
            s.snapshot.home.changed_bots.iter()
                .find(|catch| catch.bot == bot.id)
                .map(|catch| &catch.catch_up)
                .unwrap_or(&bot.catch_up)
        };
        if !catch_up.trim().is_empty() {
            push("conversation-catch-up".to_string(), TranscriptRowKind::CatchUp(catch_up.clone()));
        }
    }
    // A dispatch filed outside a turn — `monkeyd dispatch new` — has no tool part to sit
    // under, so it keeps the end of the conversation as its own group. A dispatch the
    // daemon lists is never invisible.
    let alone: Vec<String> = shown
        .map(|thread| {
            let attached: Vec<String> = said
                .iter()
                .flat_map(|entry| entry.parts.iter())
                .filter_map(|part| dispatch_id(part).or_else(|| match part {
                    PartView::WorkJournal { work, state: Some(_), .. } => Some(work.clone()),
                    _ => None,
                }))
                .collect();
            thread
                .live
                .dispatches
                .values()
                .filter(|dispatch| !attached.contains(&dispatch.id))
                .filter(|dispatch| !s.dispatch_work_live(&dispatch.id))
                .map(|dispatch| dispatch.id.clone())
                .collect()
        })
        .unwrap_or_default();
    // An ask is drawn in the bot's own conversation, where the bot is working: the open ones
    // nearest the composer, the answered ones keeping their place and their record.
    let asks = s.asks_here();
    let works = s.live_works();
    // Nothing said yet is a claim about the whole conversation: a group or a live turn under
    // it makes the sentence a lie, so it is only said when the column holds nothing else.
    if said.is_empty() && alone.is_empty() && asks.is_empty() && works.is_empty() {
        push("empty".to_string(), TranscriptRowKind::Empty);
    }
    let mut index = 0;
    while index < said.len() {
        let entry = &said[index];
        let journal = entry.parts.iter().find_map(|part| match part {
            PartView::WorkJournal { work, state: Some(state), result } =>
                Some((work, state, result)),
            _ => None,
        });
        if let Some((work, state, _)) = journal {
            let superseded = said[index + 1..].iter().any(|later| later.parts.iter().any(|part| {
                matches!(part, PartView::WorkJournal { work: other, state: Some(_), .. } if other == work)
            }));
            let at = index;
            index += 1;
            if superseded || (s.dispatch_work_live(work)
                && !matches!(state.as_str(), "settled" | "failed" | "cancelled")) {
                continue;
            }
            push(format!("journal-work-{work}"), TranscriptRowKind::Journal(at));
            continue;
        }
        if tool_run_entry(entry) {
            let start = index;
            while index < said.len() && tool_run_entry(&said[index]) {
                index += 1;
            }
            push(format!("tool-group-{}", said[start].id), TranscriptRowKind::ToolGroup(start, index));
            continue;
        }
        push(format!("entry-{}", entry.id), TranscriptRowKind::Entry(index));
        index += 1;
    }
    // The reply in flight follows the transcript. It is never drawn in place of a person's row:
    // that row stays in `said` until the store's own copy replaces it.
    for id in alone {
        push(format!("dispatch-{id}"), TranscriptRowKind::AloneDispatch(id));
    }
    for ask in asks.iter().filter(|ask| ask.proposal.is_some()) {
        let key = ask.proposal.as_ref()
            .map(|proposal| format!("proposal-{}", proposal.id))
            .unwrap_or_else(|| format!("ask-{}", ask.id));
        push(key, TranscriptRowKind::ProposalAsk(ask.id.clone()));
    }
    // Every work item in flight is its own row, in start order: the conversation turn, then
    // a dispatch streaming the child's own text and tools.
    for (index, row) in works.iter().enumerate() {
        push(work_row_key(row, index), TranscriptRowKind::Work(index));
    }
    // An ask reads where it was put, in the ask's own language, with the same air above it
    // as a turn — last, so the open question sits nearest the composer that answers it. A
    // proposal is one of these: the ask carries it.
    for ask in asks.iter().filter(|ask| ask.proposal.is_none()) {
        push(format!("ask-{}", ask.id), TranscriptRowKind::Ask(ask.id.clone()));
    }
    rows
}

/// Builds one row of the virtualized timeline on demand. Indexes into entries, asks and live
/// work are resolved against the same state the row list was derived from in this commit.
fn transcript_row_el(s: &State, rows: &[TranscriptRowSpec], index: usize) -> El {
    let Some(spec) = rows.get(index) else {
        return col();
    };
    let shown = s.shown_thread();
    let captain = s.shown_captain();
    let author = captain.map(|captain| captain.name.clone());
    let bot_id = captain.map(|captain| captain.id.clone());
    match &spec.kind {
        TranscriptRowKind::HomeHeading => text("monkey").key("home-heading")
            .font(theme::HEADING).color(theme::text()),
        TranscriptRowKind::ConversationHeading(name) => text(name.clone()).key("conversation-heading")
            .font(theme::HEADING).color(theme::text()).w_full().wrap(),
        TranscriptRowKind::LastAt(line) => text(line.clone()).key("conversation-last-at")
            .font(theme::SMALL).color(theme::muted()).w_full(),
        TranscriptRowKind::CatchUp(text_line) => text(text_line.clone()).key("conversation-catch-up")
            .font(theme::SMALL).color(theme::muted()).w_full().wrap(),
        TranscriptRowKind::Empty => text("Nothing said yet.").key("empty")
            .font(theme::BODY).color(theme::muted()),
        TranscriptRowKind::Entry(index) => shown
            .and_then(|thread| thread.entries.get(*index))
            .map(|entry| entry_block(s, shown, entry, author.as_deref(), bot_id.as_deref()))
            .unwrap_or_else(|| col().key(spec.key.clone())),
        TranscriptRowKind::ToolGroup(start, end) => shown
            .filter(|thread| *end <= thread.entries.len() && *start < *end)
            .map(|thread| tool_group_block(
                s,
                shown,
                &thread.entries[*start..*end],
                author.as_deref(),
                bot_id.as_deref(),
            ))
            .unwrap_or_else(|| col().key(spec.key.clone())),
        TranscriptRowKind::Journal(index) => {
            let Some(entry) = shown.and_then(|thread| thread.entries.get(*index)) else {
                return col().key(spec.key.clone());
            };
            let Some((work, state_name, result)) = entry.parts.iter().find_map(|part| match part {
                PartView::WorkJournal { work, state: Some(state), result } =>
                    Some((work, state, result)),
                _ => None,
            }) else {
                return col().key(spec.key.clone());
            };
            let bot = s.shown_bot();
            let mut dispatch = crate::state::ConversationDispatch {
                id: work.clone(),
                bot: bot.map(|bot| bot.id.clone())
                    .or_else(|| captain.map(|captain| captain.id.clone())).unwrap_or_default(),
                project: bot.and_then(|bot| bot.project.clone()).unwrap_or_default(),
                state: state_name.clone(),
                result: result.clone(),
                ..Default::default()
            };
            dispatch.duration_ms = entry.duration_ms;
            if let Some(record) = s.snapshot.home.changed_dispatches.iter().find(|known| &known.id == work) {
                dispatch.at = record.at.clone();
                dispatch.cost = record.cost.clone();
                if dispatch.duration_ms.is_none() {
                    dispatch.duration_ms = record.duration_ms;
                }
            }
            dispatch_block(s, &format!("journal-work-{work}"), &dispatch)
        }
        TranscriptRowKind::AloneDispatch(id) => shown
            .and_then(|thread| thread.live.dispatches.get(id))
            .map(|dispatch| dispatch_block(s, &format!("dispatch-{id}"), dispatch))
            .unwrap_or_else(|| col().key(spec.key.clone())),
        TranscriptRowKind::ProposalAsk(id) | TranscriptRowKind::Ask(id) => s
            .snapshot
            .asks
            .iter()
            .find(|ask| &ask.id == id)
            .map(|ask| ask_row(s, ask))
            .unwrap_or_else(|| col().key(spec.key.clone())),
        TranscriptRowKind::Work(index) => {
            let works = s.live_works();
            works
                .get(*index)
                .map(|row| work_block(s, row, *index))
                .unwrap_or_else(|| col().key(spec.key.clone()))
        }
    }
}

fn transcript(s: &State) -> El {
    let rows = Rc::new(transcript_row_specs(s));
    let keys: Rc<Vec<String>> = Rc::new(rows.iter().map(|row| row.key.clone()).collect());
    // The key list is hashed once per view: Rune skips asking every row for its key when the
    // hash is unchanged, so streaming text inside rows commits without rescanning the thread.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    keys.len().hash(&mut hasher);
    for key in keys.iter() {
        key.hash(&mut hasher);
    }
    let version = hasher.finish();
    let key_source = Rc::clone(&keys);
    let build_source = Rc::clone(&rows);
    let entries = col()
        .key("entries")
        .w_full()
        .gap(theme::TURN_GAP)
        .growth(GrowthSpec::default())
        .virtual_rows(
            keys.len(),
            TRANSCRIPT_ROW_ESTIMATE,
            move |_: &State, index| Cow::Owned(key_source.get(index).cloned().unwrap_or_default()),
            move |s: &State, index| transcript_row_el(s, &build_source, index),
        )
        .virtual_rows_version(version)
        .virtual_overscan(TRANSCRIPT_OVERSCAN, TRANSCRIPT_OVERSCAN_EDGE);
    let open_ask = s
        .asks_here()
        .iter()
        .any(|ask| ask.resolution == crate::state::AskResolution::Open);
    let conversation = s.conversation_key();
    let scroll_key = format!("conversation-scroll-{conversation}");
    let scroll = s.conversation_scrolls.get(&conversation).cloned();
    let saved = scroll.as_ref().map(|value| value.get()).unwrap_or(-1.0);
    let restore_key = scroll_key.clone();
    let bottom_key = conversation;
    let glide_key = scroll_key.clone();
    let instant_key = scroll_key.clone();
    let mut viewport = col()
        .key(scroll_key.clone())
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .pt(36.0)
        .scroll(ScrollSpec::stick_bottom())
        .scroll_edge_fade(20.0)
        .scroll_margin(20.0)
        .on_at_bottom_if(move |s: &mut State, at_bottom| {
            s.set_transcript_at_bottom(&bottom_key, at_bottom)
        })
        .child(row().key("transcript-center").w_full().px(theme::MARGIN).justify_center()
            .child(col().key("transcript-column").w_full().max_w(theme::MEASURE).shrink()
                .pb(if open_ask { 28.0 } else { 16.0 })
                .child(entries)));
    if let Some(scroll) = scroll {
        viewport = viewport.on_scroll_offset(move |position: rune::ScrollPos| {
            let value = if position.offset[1] >= position.max[1] - 1.0 { -1.0 } else { position.offset[1] };
            scroll.set(value);
        }).on_mount(move |_: &mut State, tx: &mut rune::Tx| {
            if saved >= 0.0 {
                tx.scroll_to_y(restore_key.clone(), saved);
            }
        });
    }
    let mut layers = col().key("transcript-scroll").w_full().grow(1.0).shrink().min_h(0.0);
    // The jump control is mounted before the viewport so Tab reaches it without walking
    // every entry's Copy control; its paint order lifts it above the transcript.
    if !s.transcript_at_bottom() {
        let jump = row()
            .key("jump-to-latest")
            .pin(None, None, Some(0.0), Some(JUMP_BOTTOM))
            .role("button")
            .label("Jump to latest")
            .focusable(true)
            .tab_always(true)
            .px(10.0)
            .py(5.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(theme::panel())
            .border(1.0, theme::line())
            .hover_fill(theme::hover())
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press_tx(move |_: &mut State, tx: &mut rune::Tx| {
                // The pointer press glides; Rune's glide honours reduced motion.
                tx.scroll_to_bottom(glide_key.clone());
            })
            .on_key(move |_: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    // A keyboard action lands at once: motion belongs to pointer physics.
                    tx.scroll_to_bottom_instant(instant_key.clone());
                    true
                } else {
                    false
                }
            })
            .child(
                text("Jump to latest")
                    .key("jump-to-latest-label")
                    .font(theme::SMALL)
                    .color(theme::muted()),
            );
        layers = layers.child(
            row()
                .key("transcript-jump-layer")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .paint_order(1)
                .w_full()
                .px(theme::MARGIN)
                .justify_center()
                .wheel_passes_below()
                .child(
                    col()
                        .key("transcript-jump-column")
                        .w_full()
                        .max_w(theme::MEASURE)
                        .shrink()
                        .child(jump),
                ),
        );
    }
    layers = layers.child(viewport);
    col()
        .key("transcript")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .min_w(0.0)
        .child(layers)
}

/// One entry: the person's words are signed "You" in text ink, with no sigil; the bot's words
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
    // Settled entries only: a row still receiving the engine's stream has no Copy or Reply
    // control, because its words are not final yet and its id is not stored. The controls
    // ride the entry's hover group so the pointer over the entry, or keyboard focus on the
    // control itself, shows them.
    let settled = !entry_streaming(shown, entry);
    let copy = if signed && settled {
        let text = crate::state::entry_copy_text(entry);
        (!text.is_empty()).then_some(text)
    } else {
        None
    };
    let reply = signed && settled && !entry.id.starts_with("pending-");
    let mut block = col().key(format!("entry-{}", entry.id)).w_full();
    if copy.is_some() || reply {
        block = block.hover_group();
    }
    if entry.parts.iter().any(|part| matches!(part, PartView::Tool { .. })) {
        block = block.fold_glide(theme::SPRING_BASE).fold_feather(FOLD_FEATHER);
    }
    if captain {
        block = block.child(attribution(
            s,
            entry,
            author,
            bot_id,
            live,
            running,
            EntryActions {
                copy: copy.as_deref(),
                reply,
            },
        ));
    } else if person {
        block = block.child(you_line(
            s,
            &format!("entry-{}", entry.id),
            &entry.id,
            copy.as_deref(),
            reply,
        ));
    }
    let has_context = entry.reply_to.is_some();
    if let Some(target) = entry.reply_to.as_deref() {
        let context = reply_context(s, shown, target, author, &format!("entry-{}", entry.id));
        block = block.child(if signed {
            context.mt(theme::ATTR_GAP)
        } else {
            context
        });
    }
    let first_gap = if has_context { 4.0 } else { theme::ATTR_GAP };
    let answer = if captain && settled && bot_id.is_some_and(|id| s.is_root(id)) {
        entry.parts.iter().find_map(|part| match part {
            PartView::RootAnswer(answer) => Some(answer.as_ref()),
            _ => None,
        })
    } else {
        None
    };
    if let Some(answer) = answer {
        block = block.child(root_answer_card(s, &entry.id, answer).mt(first_gap));
    }
    let mut tools_drawn = false;
    for (index, part) in entry.parts.iter().enumerate() {
        if matches!(part, PartView::RootAnswer(_)) || (answer.is_some() && index == 0) {
            continue;
        }
        if matches!(part, PartView::WorkJournal { .. }) {
            continue;
        }
        let key = format!("part-{}-{index}", entry.id);
        let dispatch = dispatch_id(part)
            .and_then(|id| shown.and_then(|thread| thread.live.dispatches.get(&id)));
        if let Some(dispatch) = dispatch
            && dispatch.result.is_none()
            && s.dispatch_work_live(&dispatch.id)
        {
            continue;
        }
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
                PartView::Text(prose) if index == 0 && captain => {
                    let thread = shown.map(|thread| thread.id.as_str()).unwrap_or_default();
                    if let Some(paced) = s.paced_stored_text(thread, &entry.id, prose) {
                        crate::parts::prose_paced(&key, &paced, theme::BODY, theme::text(), WORD_FADE)
                    } else {
                        crate::parts::draw(part, &key)
                    }
                }
                PartView::Tool { .. } => {
                    if tools_drawn {
                        continue;
                    }
                    let counts = crate::state::tool_counts(entry.parts.iter().filter_map(|part| match part {
                        PartView::Tool { name, .. } if dispatch_id(part).is_none() => Some(name.as_str()),
                        _ => None,
                    }));
                    if counts.is_empty() {
                        continue;
                    }
                    tools_drawn = true;
                    let tools_key = format!("entry-{}-tools", entry.id);
                    let rows_key = format!("{tools_key}-rows");
                    let refs = [entry];
                    tool_activity_stack(s, &tools_key, &counts, || {
                        stored_group_detail(s, &refs, &rows_key)
                    })
                }
                other => crate::parts::draw(other, &key),
            }
        };
        let upper = if filed {
            theme::TURN_GAP
        } else if index == 0 {
            if signed {
                first_gap
            } else if has_context {
                4.0
            } else {
                0.0
            }
        } else {
            theme::PART_GAP
        };
        block = block.child(if upper > 0.0 { drawn.mt(upper) } else { drawn });
    }
    if !entry_streaming(shown, entry) {
        if let Some(ms) = entry.duration_ms {
            let mut settled_line = col()
                .key(format!("entry-{}-settled", entry.id))
                .w_full()
                .gap(2.0)
                .mt(theme::ATTR_GAP)
                .child(
                    text(format!("Worked for {}", crate::state::duration_label(ms)))
                        .key(format!("entry-{}-duration", entry.id))
                        .font(theme::SMALL)
                        .color(theme::muted()),
                );
            if let Some(route) = &entry.route {
                settled_line = settled_line.child(
                    crate::route::line(&format!("entry-{}-route", entry.id), route),
                );
            }
            block = block.child(settled_line);
        } else if let Some(route) = &entry.route {
            block = block.child(
                crate::route::line(&format!("entry-{}-route", entry.id), route).mt(theme::ATTR_GAP),
            );
        }
    }
    block
}

fn root_answer_card(s: &State, entry: &str, answer: &crate::root_answer::RootAnswer) -> El {
    use crate::root_answer::Target;
    let key = format!("root-answer-{entry}");
    let mut body = col().key(format!("{key}-body")).w_full().gap(12.0).px(16.0).py(16.0)
        .child(text(format!("Snapshot · {}", answer.observed_at))
            .key(format!("{key}-observed")).font(theme::SMALL).color(theme::muted()).w_full().wrap());
    if answer.status == "partial" {
        body = body.child(text("Partial coverage").key(format!("{key}-partial"))
            .font(theme::SMALL).color(theme::warning()).w_full().wrap());
    }
    for (index, line) in answer.coverage.iter().enumerate() {
        body = body.child(text(line.clone()).key(format!("{key}-coverage-{index}"))
            .font(theme::SMALL).color(theme::muted()).w_full().wrap());
    }
    for (section_index, section) in answer.sections.iter().enumerate() {
        let mut group = col().key(format!("{key}-section-{section_index}")).w_full().gap(6.0)
            .child(text(section.title.clone()).font(theme::LABEL_STRONG).color(theme::text()).w_full().wrap());
        for (item_index, item) in section.items.iter().enumerate() {
            let sources = item.refs.iter().filter_map(|reference| answer.sources.iter()
                .find(|source| &source.reference == reference))
                .map(|source| format!("{} · {}", source.label, source.observed_at))
                .collect::<Vec<_>>().join("  ·  ");
            group = group.child(col().key(format!("{key}-item-{section_index}-{item_index}")).w_full().gap(3.0)
                .child(text(item.text.clone()).font(theme::BODY).color(theme::text()).w_full().wrap())
                .child(text(format!("Sources: {sources}")).font(theme::SMALL).color(theme::muted()).w_full().wrap()));
        }
        body = body.child(group);
    }
    for (index, action) in answer.actions.iter().enumerate() {
        let target = action.target.clone();
        let available = match &target {
            Target::Issue { project, issue } => s.issue_by_key(&format!("{project}/{issue}")).is_some(),
            Target::Thread { bot, thread } => s.digest_thread_belongs(bot, thread),
            Target::Dispatch { dispatch, .. } => s.digest_dispatch(dispatch).is_some_and(|row| row.result.is_some()),
            Target::Pull { repo, number, url } => {
                *number > 0 && *url == format!("https://github.com/{repo}/pull/{number}")
                    && s.digest_pull_recorded(url)
            }
            _ => false,
        };
        if available {
            body = body.child(home_card_quiet_button(&format!("{key}-action-{index}"), &action.label,
                move |s: &mut State| match &target {
                    Target::Issue { project, issue } => s.open_issue(&format!("{project}/{issue}")),
                    Target::Thread { thread, .. } => s.open_thread(thread),
                    Target::Dispatch { dispatch, .. } => { s.open_dispatch_evidence(dispatch); },
                    Target::Pull { url, .. } => s.open_pull(url),
                    _ => {},
                }));
        } else {
            body = body.child(text(format!("{} · unavailable in the current view", action.label))
                .key(format!("{key}-unavailable-{index}")).font(theme::SMALL).color(theme::muted()).w_full().wrap());
        }
    }
    home_card_shell(&key).child(body)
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
    // The status line and, once settled, the summary stay tight. Each later group — paths,
    // findings, the report, where the questions went — is separated by air, not a mark.
    let mut block = col().key(key.to_string()).w_full().gap(16.0)
        .fold_glide(theme::SPRING_BASE).fold_feather(FOLD_FEATHER);
    let danger = matches!(dispatch.state.as_str(), "failed" | "cancelled");
    let mut lead = col().key(format!("{key}-lead")).w_full().gap(4.0)
        .child(dispatch_eyebrow(s, key, &dispatch.bot, &dispatch.project,
            dispatch_state(&dispatch.state), danger, false));
    if let Some(meta) = dispatch_meta(dispatch, key) {
        lead = lead.child(meta);
    }
    if let Some(link) = dispatch_issue_link(s, key, dispatch) {
        lead = lead.child(link);
    }
    if danger {
        if let Some(reason) = &dispatch.reason {
            lead = lead.child(text(reason.clone()).key(format!("{key}-reason"))
                .font(theme::SMALL).color(theme::muted()).w_full().wrap());
        }
        if dispatch.timeout_recovery {
            let review = dispatch.recovery_choices.iter().any(|choice| choice == "review");
            let retry = dispatch.recovery_choices.iter().any(|choice| choice == "retry_fresh");
            let guidance = if review {
                "Partial work was retained. Review it, or retry fresh from the project’s current base; the retry does not include those changes."
            } else {
                "No verified partial branch is available. A fresh retry starts over from the project’s current base."
            };
            lead = lead.child(text(guidance).key(format!("{key}-recovery"))
                .font(theme::SMALL).color(theme::muted()).w_full().wrap());
            let mut actions = row().key(format!("{key}-recovery-actions")).shrink().gap(16.0);
            if review {
                actions = actions.child(dispatch_changes_action(s, &format!("{key}-changes-action"), &dispatch.id));
            }
            if s.dispatch_retries.contains(&dispatch.id) {
                actions = actions.child(text("Fresh retry requested").key(format!("{key}-retry-requested"))
                    .font(theme::SMALL).color(theme::muted()));
            } else if retry {
                let press = dispatch.clone();
                let keyboard = dispatch.clone();
                actions = actions.child(row().key(format!("{key}-retry-fresh")).shrink()
                    .role("button").label("Retry fresh").focusable(true).tab_always(true)
                    .focus_ring(1.0, 2.0, theme::accent())
                    .on_press(move |s: &mut State| s.retry_dispatch_fresh(&press))
                    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                        if matches!(event.key, rune::Key::Enter)
                            || matches!(&event.key, rune::Key::Text(value) if value == " ")
                        {
                            s.retry_dispatch_fresh(&keyboard);
                            true
                        } else { false }
                    })
                    .child(text("Retry fresh").key(format!("{key}-retry-fresh-label"))
                        .font(theme::SMALL).color(theme::muted())));
            }
            return block.child(lead).child(actions);
        }
        return block
            .child(lead)
            .child(dispatch_changes_action(s, &format!("{key}-changes-action"), &dispatch.id));
    }
    // A dispatch the window has no live work row for — a daemon that has not published
    // `works` yet — still shows what it is doing from the record's own progress.
    if dispatch.result.is_none()
        && let Some(progress) = &dispatch.progress
    {
        if !progress.text.trim().is_empty() {
            lead = lead.child(text(progress.text.clone()).key(format!("{key}-progress"))
                .font(theme::BODY).color(theme::muted()).w_full().wrap());
        }
        let counts = crate::state::tool_counts(progress.tools.iter().map(String::as_str));
        if !counts.is_empty() {
            let tools_key = format!("{key}-progress-tools");
            let rows_key = format!("{tools_key}-rows");
            let tools = progress.tools.clone();
            let progress_key = key.to_string();
            lead = lead.child(
                growth_stack(&format!("{tools_key}-stack")).child(tool_activity_row(
                    s,
                    &tools_key,
                    &counts,
                    || {
                        let mut detail = col().key(rows_key).w_full().gap(2.0);
                        for (index, tool) in tools.iter().enumerate() {
                            detail = detail.child(text(tool.clone())
                                .key(format!("{progress_key}-progress-tool-{index}"))
                                .font(theme::SMALL).color(theme::muted()).w_full().wrap());
                        }
                        detail
                    },
                )),
            );
        }
    }
    let Some(result) = &dispatch.result else {
        return block
            .child(lead)
            .child(dispatch_changes_action(s, &format!("{key}-changes-action"), &dispatch.id));
    };
    lead = lead.child(text(result.summary.clone()).key(format!("{key}-summary"))
        .font(theme::BODY).color(theme::text()).w_full().wrap());
    block = block.child(lead);
    let paths_key = format!("{key}-paths");
    let paths_open = s.tool_expanded(&paths_key);
    let mut changes = col().key(format!("{key}-changes-group")).w_full().gap(4.0);
    if !result.changed.is_empty() {
        let mut paths = col().key(format!("{key}-changed")).w_full().gap(2.0);
        for (index, path) in result.changed.iter().take(if paths_open { usize::MAX } else { 3 }).enumerate() {
            paths = paths.child(dispatch_change_path(&format!("{key}-path-{index}"), path, &dispatch.id));
        }
        if result.changed.len() > 3 {
            let label = if paths_open { "Show less".to_string() } else { format!("+{} more", result.changed.len() - 3) };
            paths = paths.child(quiet_action(&paths_key, &label));
        }
        changes = changes.child(paths);
    }
    let mut actions = row()
        .key(format!("{key}-changes-actions"))
        .shrink()
        .gap(16.0)
        .child(dispatch_changes_action(s, &format!("{key}-changes-action"), &dispatch.id));
    if !result.evidence.is_empty() {
        actions = actions.child(dispatch_evidence_action(
            s,
            &format!("{key}-evidence-action"),
            &dispatch.id,
        ));
    }
    changes = changes.child(actions);
    block = block.child(changes);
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
            report_group = report_group.child(crate::parts::prose(&format!("{key}-report-body"), report));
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

/// One changed path in a settled result: the same muted dir / text file ink, now a quiet
/// button that opens the dispatch's diff pane at that file.
fn dispatch_change_path(key: &str, path: &str, id: &str) -> El {
    let press_id = id.to_string();
    let press_path = path.to_string();
    let key_id = press_id.clone();
    let key_path = press_path.clone();
    let start = path.rfind('/').map_or(0, |index| index + 1);
    row()
        .key(key.to_string())
        .w_full()
        .shrink()
        .role("button")
        .label(format!("View changes in {path}"))
        .help(format!("View changes in {path}"))
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State| {
            s.open_dispatch_diff(&press_id, Some(&press_path));
        })
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_dispatch_diff(&key_id, Some(&key_path));
                true
            } else {
                false
            }
        })
        .child(
            rune::rich(
                path.to_string(),
                vec![rune::Span::new(start, path.len()).color(theme::text())],
            )
            .key(format!("{key}-label"))
            .font(theme::SMALL)
            .color(theme::muted())
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
        )
}

/// Open or close a dispatch's changes beside the conversation: one quiet text action, the
/// same weight as the report and path disclosures.
fn dispatch_changes_action(s: &State, key: &str, id: &str) -> El {
    let open = s.dispatch_diff.as_ref().is_some_and(|pane| {
        pane.dispatch == id && pane.tab == crate::dispatch_diff::DetailTab::Changes
    });
    let label = if open { "Hide changes" } else { "View changes" };
    let press_id = id.to_string();
    let key_id = press_id.clone();
    row()
        .key(key.to_string())
        .shrink()
        .role("button")
        .label(label.to_string())
        .help(label.to_string())
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State| toggle_dispatch_diff(s, &press_id))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                toggle_dispatch_diff(s, &key_id);
                true
            } else {
                false
            }
        })
        .child(
            text(label.to_string())
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

fn toggle_dispatch_diff(s: &mut State, id: &str) {
    if s.dispatch_diff.as_ref().is_some_and(|pane| {
        pane.dispatch == id && pane.tab == crate::dispatch_diff::DetailTab::Changes
    }) {
        s.close_dispatch_diff();
    } else {
        s.open_dispatch_diff(id, None);
    }
}

/// Open or close a settled dispatch's evidence beside the conversation: one quiet text
/// action, drawn only when the result carries evidence.
fn dispatch_evidence_action(s: &State, key: &str, id: &str) -> El {
    let open = s.dispatch_diff.as_ref().is_some_and(|pane| {
        pane.dispatch == id && pane.tab == crate::dispatch_diff::DetailTab::Evidence
    });
    let label = if open { "Hide evidence" } else { "View evidence" };
    let press_id = id.to_string();
    let key_id = press_id.clone();
    row()
        .key(key.to_string())
        .shrink()
        .role("button")
        .label(label.to_string())
        .help(label.to_string())
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State| toggle_dispatch_evidence(s, &press_id))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                toggle_dispatch_evidence(s, &key_id);
                true
            } else {
                false
            }
        })
        .child(
            text(label.to_string())
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

fn toggle_dispatch_evidence(s: &mut State, id: &str) {
    if s.dispatch_diff.as_ref().is_some_and(|pane| {
        pane.dispatch == id && pane.tab == crate::dispatch_diff::DetailTab::Evidence
    }) {
        s.close_dispatch_diff();
    } else {
        s.open_dispatch_evidence(id);
    }
}

/// Apply and Open draft, under the settled groups. Two quiet text actions, the same
/// weight, neither a fill and neither accent. A landing that has happened is a muted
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
        let mut draft_line = text(line.clone()).key(format!("{key}-draft-line"))
            .font(theme::SMALL).color(theme::muted()).w_full().wrap();
        if let Some(url) = landing.pull_url.clone() {
            let press = url.clone();
            draft_line = draft_line
                .role("button").label(format!("Open pull request {line}"))
                .focusable(true).tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .on_press(move |s: &mut State| s.open_pull(&press))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.open_pull(&url);
                        true
                    } else { false }
                });
        }
        group = group.child(draft_line);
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

/// A landing verb: muted text, no fill, the accent ring only while it has focus.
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

/// A quiet action: muted text, no fill, no mark of its own. The accent ring appears only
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

/// The person's attribution: the word "You", in text ink, on the column's edge, and the quiet
/// Copy control at the line's right end when the entry is settled. No sigil — the brighter
/// ink is the mark, and a second mark would say the person is a bot.
fn you_line(s: &State, key: &str, entry_id: &str, copy: Option<&str>, reply: bool) -> El {
    let mut line = row()
        .key(format!("{key}-attribution"))
        .w_full()
        .gap(7.0)
        .center_y()
        .child(
            text("You")
                .key(format!("{key}-author"))
                .font(theme::YOU)
                .color(theme::text())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    if reply {
        line = line.child(entry_reply(key, entry_id));
    }
    if let Some(text) = copy {
        line = line.child(entry_copy(s, key, entry_id, text));
    }
    line
}

/// The bot's attribution line: its sigil, then who is speaking, and — when the entry is
/// the live one — the activity mark at the line's right end: a small dot that breathes
/// while the stream writes into this block and goes still the moment the turn settles.
/// The dot rides inside the line's own height, so mounting it moves nothing above or below
/// it, holding it still moves nothing either, and the line's left edge never travels.
/// The quiet controls a settled entry's attribution line carries: its copied words and
/// whether it offers Reply.
struct EntryActions<'a> {
    copy: Option<&'a str>,
    reply: bool,
}

fn attribution(
    s: &State,
    entry: &EntryView,
    author: Option<&str>,
    bot_id: Option<&str>,
    live: bool,
    running: bool,
    actions: EntryActions<'_>,
) -> El {
    let key = format!("entry-{}", entry.id);
    let mut line = activity_line(s, &key, author, bot_id, live, running);
    if actions.reply {
        line = line.child(entry_reply(&key, &entry.id));
    }
    if let Some(text) = actions.copy {
        line = line.child(entry_copy(s, &key, &entry.id, text));
    }
    line
}

/// The quiet Reply control on a settled entry: it sets the composer's reply target and puts
/// the keyboard back in the field. Like Copy it rests invisible until the entry is hovered
/// or the control takes focus, and fixes its width so showing it moves nothing.
fn entry_reply(key: &str, entry_id: &str) -> El {
    let press_id = entry_id.to_string();
    let key_id = press_id.clone();
    row()
        .key(format!("{key}-reply"))
        .w(REPLY_WIDTH)
        .h(17.0)
        .shrink()
        .center_y()
        .justify_center()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label("Reply to entry")
        .focusable(true)
        .tab_always(true)
        .group_opacity(0.0, 1.0)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
            s.set_reply_target(&press_id);
            tx.focus_when_shown("draft", true);
        })
        .on_key(move |s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.set_reply_target(&key_id);
                tx.focus_when_shown("draft", true);
                true
            } else {
                false
            }
        })
        .child(
            text("Reply")
                .key(format!("{key}-reply-label"))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

/// The role-led name a reply line gives an entry: "You" for the person, the bot's own name
/// for a captain, and the wire's role word otherwise.
fn entry_speaker(s: &State, entry: &EntryView, captain: Option<&str>) -> String {
    match entry.role.as_str() {
        "person" => "You".to_string(),
        "captain" => captain
            .map(str::to_string)
            .or_else(|| s.shown_bot().map(|bot| bot.name.clone()))
            .or_else(|| s.shown_captain().map(|known| known.name.clone()))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "the captain".to_string()),
        "routine" => "routine".to_string(),
        other if other.trim().is_empty() => "entry".to_string(),
        other => other.to_string(),
    }
}

/// One short single-line excerpt of an entry for a reply context line: its prose folded to
/// whitespace, or the first attached file's name when it has no prose.
fn entry_excerpt(entry: &EntryView, limit: usize) -> String {
    let mut words = crate::state::entry_copy_text(entry);
    if words.trim().is_empty()
        && let Some(PartView::File { name, .. }) = entry
            .parts
            .iter()
            .find(|part| matches!(part, PartView::File { .. }))
    {
        words = format!("attached {name}");
    }
    let folded = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.is_empty() {
        return String::new();
    }
    if folded.chars().count() <= limit {
        return folded;
    }
    let cut: String = folded.chars().take(limit.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Scrolls the transcript to the entry a reply refers to, when that entry is in the thread.
fn jump_to_entry(s: &State, tx: &mut rune::Tx, target: &str, instant: bool) {
    let scope = format!("conversation-scroll-{}", s.conversation_key());
    if instant {
        tx.instant();
    }
    tx.scroll_into_view_in(scope, format!("entry-{target}"));
}

/// The quiet reply context line above an entry that carries `reply_to`: who and what it
/// replies to, with a short excerpt. When the target is present in the thread the line is a
/// quiet button that reveals it; when the target is absent the line names the entry id and
/// invents nothing.
fn reply_context(
    s: &State,
    shown: Option<&ThreadView>,
    target_id: &str,
    author: Option<&str>,
    key: &str,
) -> El {
    let target = shown.and_then(|thread| {
        thread
            .entries
            .iter()
            .find(|entry| entry.id == target_id && !entry.id.starts_with("pending-"))
    });
    let Some(target) = target else {
        return text(format!("Replying to entry {target_id}"))
            .key(format!("{key}-reply-context"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .truncate();
    };
    let who = entry_speaker(s, target, author);
    let excerpt = entry_excerpt(target, 80);
    let line = if excerpt.is_empty() {
        format!("Replying to {who}")
    } else {
        format!("Replying to {who} · {excerpt}")
    };
    let target_id = target.id.clone();
    let press_id = target_id.clone();
    row()
        .key(format!("{key}-reply-context"))
        .w_full()
        .h(18.0)
        .shrink()
        .gap(4.0)
        .center_y()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label(format!("Jump to the entry this replies to: {who}"))
        .help("Jump to the entry this replies to")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
            jump_to_entry(s, tx, &press_id, false);
        })
        .on_key(move |s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                jump_to_entry(s, tx, &target_id, true);
                true
            } else {
                false
            }
        })
        .child(
            text(line)
                .key(format!("{key}-reply-context-label"))
                .font(theme::SMALL)
                .color(theme::muted())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
}

/// Whether an entry's words are still being written by the engine: the live row matching its
/// id, or a work row streaming into it. Only settled entries carry a Copy control.
fn entry_streaming(shown: Option<&ThreadView>, entry: &EntryView) -> bool {
    shown.is_some_and(|thread| {
        let live_row = thread.live.entry == entry.id
            && (thread.live.state == TurnState::Working || thread.live.streaming);
        let work_row = thread.live.works.iter().any(|work| {
            work.work.is_none() && work.entry == entry.id && work.streaming && !work.settled
        });
        live_row || work_row
    })
}

/// The quiet Copy control on a settled entry. It keeps a fixed width so "Copy" and the brief
/// "Copied" state never resize it or move the row; it rests invisible until the entry is
/// hovered or the control itself takes keyboard focus, and it is the entry's own clipboard
/// action through Rune. The accent ring is the only mark, while it has focus.
fn entry_copy(s: &State, key: &str, entry_id: &str, words: &str) -> El {
    let copied = s.copied_entry(entry_id);
    let label = if copied { "Copied" } else { "Copy" };
    let press_id = entry_id.to_string();
    let press_text = words.to_string();
    let key_id = press_id.clone();
    let key_text = press_text.clone();
    row()
        .key(format!("{key}-copy"))
        .w(COPY_WIDTH)
        .h(17.0)
        .shrink()
        .center_y()
        .justify_center()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label(if copied { "Copied" } else { "Copy entry" })
        .focusable(true)
        .tab_always(true)
        .group_opacity(0.0, 1.0)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press_tx(move |_s: &mut State, tx: &mut rune::Tx| {
            copy_entry(tx, &press_id, &press_text)
        })
        .on_key(move |_s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                copy_entry(tx, &key_id, &key_text);
                true
            } else {
                false
            }
        })
        .child(
            text(label)
                .key(format!("{key}-copy-label"))
                .font(theme::SMALL)
                .color(theme::muted()),
        )
}

/// Copies one settled entry's text with Rune's own clipboard action. The "Copied" label and
/// the confirmation toast appear only once the clipboard accepts the write; a rejected write
/// shows its own error instead of claiming success. The wake schedules the poll that returns
/// the button to "Copy" and dismisses the toast.
fn copy_entry(tx: &mut rune::Tx, entry_id: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let entry = entry_id.to_string();
    tx.copy_then(text.to_string(), move |s: &mut State, result, tx| {
        match result {
            Ok(()) => {
                s.mark_copied(&entry);
                s.show_toast(ToastKind::Success, "Copied");
                tx.wake_after(crate::state::COPIED_FEEDBACK);
            }
            Err(error) => {
                s.show_toast(ToastKind::Danger, format!("Could not copy: {error}"));
            }
        }
        if let Some(remaining) = s.toast_remaining() {
            tx.wake_after(remaining);
        }
    });
}

/// An attribution line under a stable key: the bot's sigil, who is speaking, and — when
/// the block is a live one — the activity mark at the line's right end. Shared by the
/// scene path (a hand-built entry with an id) and the wired path (the daemon's stream,
/// which has no entry id yet). The body under this line starts at the same left edge as
/// the sigil, not under the name.
fn activity_line(s: &State, key: &str, author: Option<&str>, bot_id: Option<&str>, live: bool, running: bool) -> El {
    let stale = s.daemon_offline;
    let running = running && !stale;
    let mut line = row()
        .key(format!("{key}-attribution"))
        .w_full()
        .gap(7.0)
        .center_y();
    if let Some(id) = bot_id {
        line = line.child(bot_avatar(s, id, 20.0).key(format!("{key}-sigil")));
    }
    line = line.child(
        text(author.unwrap_or("the captain"))
            .key(format!("{key}-author"))
            .font(theme::SMALL)
            .color(theme::muted())
            .max_w(260.0)
            .shrink()
            .min_w(0.0)
            .truncate(),
    );
    if live && running {
        let root = bot_id.is_some_and(|id| s.is_root(id));
        let label = if root {
            "One sec, I’m on it…".to_string()
        } else if let Some(start) = s.running_turn_started_at() {
            format!(
                "Working for {}",
                crate::state::elapsed_label(crate::state::now_ms().saturating_sub(start))
            )
        } else {
            "Working".to_string()
        };
        line = line.child(
            text(label)
                .key(format!("{key}-working"))
                .font(theme::SMALL)
                .color(theme::text())
                .shrink(),
        );
        if !root {
            let mut dots = text("⋯")
                .key(format!("{key}-working-dots"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink();
            if !s.view_reduced_motion() {
                dots = dots.looping(LoopSpec::opacity(1.4, 0.0, 0.35, 1.0));
            }
            line = line.child(dots);
        }
    }
    line = line.child(el().grow(1.0).min_w(0.0));
    if live {
        if stale {
            line = line.child(
                text("Unconfirmed")
                    .key(format!("{key}-unconfirmed"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink(),
            );
        }
        let mut mark = canvas_with(move |size, _scale| {
            let [width, height] = size;
            let radius = width.min(height) * 0.5;
            Shape::new().fill(disc(width * 0.5, height * 0.5, radius), theme::muted())
        })
        .key(format!("{key}-mark"))
        .w(6.0)
        .h(6.0)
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

/// The eyebrow over a dispatch: who runs it, the project it runs in when that is a different
/// word, and the state the record names. It reads the same whether the dispatch is live or
/// settled, so a running row and its record are recognisably the same work.
fn dispatch_eyebrow(
    s: &State,
    key: &str,
    bot: &str,
    project: &str,
    state: &str,
    danger: bool,
    live: bool,
) -> El {
    let bot = s.snapshot.bots.iter().find(|known| known.id == bot)
        .map(|known| known.name.as_str())
        .or_else(|| s.snapshot.captains.iter().find(|known| known.id == bot).map(|known| known.name.as_str()))
        .unwrap_or(bot);
    let project = s.snapshot.project_names.iter().find(|(id, _)| id == project)
        .map(|(_, name)| name.as_str()).unwrap_or(project);
    let mut line = row().key(format!("{key}-dispatch-line")).w_full().min_w(0.0).center_y()
        .child(text(bot.to_string()).key(format!("{key}-bot")).font(theme::SMALL)
            .color(theme::muted()).shrink().min_w(0.0).max_w(235.0).truncate());
    // A bot and the project it works in are often the same word. Said twice it reads as a
    // stutter, so the eyebrow says it once.
    if bot != project && !project.is_empty() {
        line = line
            .child(text(" · ").font(theme::SMALL).color(theme::muted()))
            .child(text(project.to_string()).key(format!("{key}-project")).font(theme::SMALL)
                .color(theme::muted()).shrink().min_w(0.0).max_w(235.0).truncate());
    }
    if !state.is_empty() && (!bot.is_empty() || !project.is_empty()) {
        line = line.child(text(" · ").font(theme::SMALL).color(theme::muted()));
    }
    line.child(text(state.to_string()).key(format!("{key}-state")).font(theme::SMALL)
            .color(if danger {
                theme::danger()
            } else if live {
                theme::text()
            } else {
                theme::muted()
            }))
}

/// What the daemon calls a dispatch, in the window's one word for it.
fn dispatch_state(state: &str) -> &str {
    match state {
        "queued" => "waiting",
        "running" => "working",
        other => other,
    }
}

/// Where a dispatch links back to its issue, when the payload carries `issue_qualified_id`
/// (or an issue and project): a quiet action opening that issue's detail.
fn dispatch_issue_link(
    s: &State,
    key: &str,
    dispatch: &crate::state::ConversationDispatch,
) -> Option<El> {
    let qualified = dispatch.issue_link_key()?;
    let issue = s.issue_by_key(&qualified);
    let issue_id = issue
        .map(|issue| issue.short_id())
        .or_else(|| dispatch.issue.as_deref().map(short_issue_id))
        .unwrap_or_else(|| short_issue_id(&qualified));
    let label = format!("Issue {issue_id}");
    let press = qualified.clone();
    let keyboard = qualified;
    Some(
        row().key(format!("{key}-issue-link"))
            .w_fit().shrink().px(4.0).py(2.0)
            .radius(theme::RADIUS_CONTROL)
            .role("button").label(format!("Open issue {issue_id}"))
            .help(format!("Open issue {issue_id}"))
            .focusable(true).tab_always(true)
            .hover_fill(theme::hover()).focus_ring(1.0, 2.0, theme::accent())
            .on_press(move |s: &mut State| {
                if !matches!(s.page, Page::Home | Page::Thread) {
                    s.go_home();
                }
                s.open_issue(&press);
            })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    if !matches!(s.page, Page::Home | Page::Thread) {
                        s.go_home();
                    }
                    s.open_issue(&keyboard);
                    true
                } else {
                    false
                }
            })
            .child(text(label).key(format!("{key}-issue-link-label"))
                .font(theme::SMALL).color(theme::muted())),
    )
}

fn dispatch_meta(dispatch: &crate::state::ConversationDispatch, key: &str) -> Option<El> {
    let settled = dispatch.terminal();
    let mut values: Vec<String> = [dispatch.at.as_str(), dispatch.cost.as_str()]
        .into_iter()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect();
    if settled && let Some(ms) = dispatch.duration_ms {
        values.push(crate::state::duration_label(ms));
    }
    if settled && let Some(route) = &dispatch.route {
        values.push(route.line());
    }
    if values.is_empty() && !settled {
        return None;
    }
    // The settled metadata line keeps a two-line quiet slot: a route line joins it when the
    // wire carries one, and the summary below never moves when it arrives.
    let mut slot = col().key(format!("{key}-meta-slot")).w_full();
    if settled {
        slot = slot.min_h(34.0);
    }
    if !values.is_empty() {
        slot = slot.child(
            text(values.join(" · "))
                .key(format!("{key}-meta"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    Some(slot)
}

/// One live row: the conversation turn, or one dispatch. The wire lists them in start order
/// and they stay separate rows — two things running are two things, never one block.
fn work_block(s: &State, row: &crate::state::LiveWorkRow, index: usize) -> El {
    let base = crate::state::live_work_key(row, index);
    match &row.work {
        Some(id) => dispatch_work_block(s, row, &base, id),
        None => turn_work_block(s, row, &base),
    }
}

/// A growth stack whose rows glide independently: every row below it can keep its own keyed
/// height while its neighbours are positioned by the presented heights.
fn growth_stack(key: &str) -> El {
    col().key(key.to_string()).w_full().growth(GrowthSpec::default())
}

/// A disclosure row that folds open and shut on the snap spring (0.25 s, no bounce),
/// keeping velocity when a toggle reverses it mid-flight. The caller places it in a growth
/// stack.
fn fold_row(key: &str) -> El {
    col()
        .key(key.to_string())
        .w_full()
        .fold_glide(theme::SPRING_BASE)
        .fold_feather(FOLD_FEATHER)
}

/// The clickable header of a disclosure: a caret, a muted caption, and a focus ring. The
/// header is held on screen across the fold so its top never moves.
fn disclosure_header(
    header_key: &str,
    toggle_key: &str,
    open: bool,
    label: String,
    caption_key: &str,
    caption: String,
) -> El {
    trace_row(header_key, toggle_key, open, label, caption_key, caption, None, false, true)
}

/// One trace row, about thirty points tall: a leading caret, a muted label that brightens on
/// hover or keyboard focus, optional right-aligned metadata (a tool's duration when the wire
/// carries it), and a quiet chevron that fades in on hover/focus without moving the layout.
/// It is a real button with its expanded state exposed; Enter and Space toggle it.
#[allow(clippy::too_many_arguments)]
fn trace_row(
    header_key: &str,
    toggle_key: &str,
    open: bool,
    label: String,
    caption_key: &str,
    caption: String,
    meta: Option<(String, String)>,
    failed: bool,
    interactive: bool,
) -> El {
    let press_toggle = toggle_key.to_string();
    let press_hold = header_key.to_string();
    let key_toggle = toggle_key.to_string();
    let key_hold = header_key.to_string();
    let mut head = row()
        .key(header_key.to_string())
        .w_full()
        .min_h(30.0)
        .px(6.0)
        .py(3.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .hover_group();
    if interactive {
        head = head
            .role("button")
            .label(label)
            .expanded(open)
            .focusable(true)
            .tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .hover_fill(theme::hover())
            .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
                s.toggle_tool(&press_toggle);
                tx.keep_on_screen(press_hold.clone());
            })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.toggle_tool(&key_toggle);
                    tx.keep_on_screen(key_hold.clone());
                    true
                } else {
                    false
                }
            })
            .child(caret(open).key(format!("{header_key}-caret")));
    }
    head = head.child(
        text(caption)
            .key(caption_key.to_string())
            .font(theme::TRACE)
            .color(if failed { theme::danger() } else { theme::muted() })
            .group_color(theme::text())
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
    );
    if let Some((meta_key, meta_text)) = meta {
        head = head.child(
            text(meta_text)
                .key(meta_key)
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    }
    if interactive {
        head = head.child(
            text("›")
                .key(format!("{header_key}-chevron"))
                .font(theme::LABEL)
                .color(theme::muted())
                .w(10.0)
                .shrink()
                .group_opacity(0.0, 1.0),
        );
    }
    head
}

/// The line a tool trace row reads: its tool name followed by its command or summary, never
/// doubled when the stored command already carries the name as its prefix.
fn tool_row_label(name: &str, command: &str) -> String {
    if name.is_empty() || command.starts_with(&format!("{name} · ")) || command == name {
        command.to_string()
    } else if command.is_empty() {
        name.to_string()
    } else {
        format!("{name} · {command}")
    }
}

/// The command a terminal block's prompt line shows: the stored command without the row
/// label's tool-name prefix, so a real command lands after `$` once and never twice.
fn tool_terminal_command(name: &str, command: &str) -> String {
    let prefix = format!("{name} · ");
    if !name.is_empty() && command.starts_with(&prefix) {
        command[prefix.len()..].to_string()
    } else {
        command.to_string()
    }
}

/// The summary line for a tool run: one count per real tool name, in first-seen order.
fn activity_counts_line(counts: &[(String, usize)]) -> String {
    counts
        .iter()
        .map(|(name, count)| format!("{name} × {count}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One compact tool-activity row: counts per real tool kind while collapsed, with the
/// per-call detail behind the disclosure when expanded.
fn tool_activity_row(
    s: &State,
    key: &str,
    counts: &[(String, usize)],
    detail: impl FnOnce() -> El,
) -> El {
    let open = s.tool_expanded(key);
    let summary = activity_counts_line(counts);
    let label = format!("Tool calls: {summary}");
    let mut fold = fold_row(key).child(disclosure_header(
        &format!("{key}-header"),
        key,
        open,
        label,
        &format!("{key}-counts"),
        summary,
    ));
    if open {
        fold = fold.child(
            col()
                .key(format!("{key}-detail"))
                .w_full()
                .pt(6.0)
                .child(detail()),
        );
    }
    fold
}

/// A standalone tool-activity summary: its own growth stack so the detail folds smoothly
/// even when the summary sits inside a plain column.
fn tool_activity_stack(
    s: &State,
    key: &str,
    counts: &[(String, usize)],
    detail: impl FnOnce() -> El,
) -> El {
    growth_stack(&format!("{key}-stack")).child(tool_activity_row(s, key, counts, detail))
}

/// What the model is thinking: collapsed by default to a quiet muted hint. A finished block
/// whose engine reported a measured duration reads `Thought for 19s`; without one (or while
/// still streaming) the hint keeps the live word count. Expanding reveals muted lead prose
/// whose new words fade in as they stream.
fn thinking_row(s: &State, key: &str, thinking: &str, duration_ms: Option<u64>) -> El {
    let open = s.tool_expanded(key);
    let words = thinking.split_whitespace().count();
    let words_label = if words == 1 {
        "1 word".to_string()
    } else {
        format!("{words} words")
    };
    let caption = match duration_ms {
        Some(ms) => format!("Thought for {}", crate::state::duration_label(ms)),
        None => format!("Thinking · {words_label}"),
    };
    let label = if open {
        "Hide thinking".to_string()
    } else {
        format!("Show thinking, {caption}")
    };
    let mut fold = fold_row(key).child(disclosure_header(
        &format!("{key}-header"),
        key,
        open,
        label,
        &format!("{key}-caption"),
        caption,
    ));
    if open {
        fold = fold.child(
            text(thinking.to_string())
                .key(format!("{key}-text"))
                .font(theme::THOUGHT)
                .color(theme::muted())
                .w_full()
                .wrap()
                .reveal(WORD_FADE)
                .pl(26.0)
                .pt(4.0),
        );
    }
    fold
}

/// The thinking rows for one live work item: one row per non-empty thinking block, each with
/// its own measured duration when the engine reported one, else a single row over the joined
/// thinking string in the live word-count wording.
fn thinking_rows(
    s: &State,
    base: &str,
    thinking: &str,
    blocks: &[crate::state::ThinkingBlockView],
) -> Vec<El> {
    let mut rows = Vec::new();
    let blocks: Vec<&crate::state::ThinkingBlockView> = blocks
        .iter()
        .filter(|block| !block.text.trim().is_empty())
        .collect();
    if blocks.is_empty() {
        if !thinking.trim().is_empty() {
            rows.push(thinking_row(s, base, thinking, None));
        }
        return rows;
    }
    for (index, block) in blocks.iter().enumerate() {
        let key = if index == 0 {
            base.to_string()
        } else {
            format!("{base}-{index}")
        };
        rows.push(thinking_row(s, &key, &block.text, block.duration_ms));
    }
    rows
}

/// One stored tool run's detail: each real call as its own trace row, opening to the catalog
/// terminal block with the command, its stdout, and the exit code and duration when the wire
/// carries them. The original part keys stay.
fn stored_group_detail(s: &State, entries: &[&EntryView], rows_key: &str) -> El {
    let mut detail = col().key(rows_key.to_string()).w_full().gap(2.0);
    for entry in entries {
        for (index, part) in entry.parts.iter().enumerate() {
            if let PartView::Tool { name, command, output, exit_code, duration_ms, status, .. } = part {
                if dispatch_id(part).is_some() {
                    continue;
                }
                let key = format!("part-{}-{}", entry.id, index);
                let open_key = format!("{key}-row");
                let open = s.tool_expanded(&open_key);
                let row_label = tool_row_label(name, command);
                let accessible = format!("Tool call: {row_label}");
                let meta = duration_ms.map(|ms| (format!("{key}-duration"), crate::state::duration_label(ms)));
                let failed = status.as_deref() == Some("failed");
                let mut fold = fold_row(&open_key).child(trace_row(
                    &format!("{key}-header"),
                    &open_key,
                    open,
                    accessible,
                    &format!("{key}-command"),
                    row_label,
                    meta,
                    failed,
                    true,
                ));
                if open {
                    let output_key = format!("{key}-output");
                    fold = fold.child(
                        col()
                            .key(format!("{key}-detail"))
                            .w_full()
                            .pl(26.0)
                            .pt(4.0)
                            .child(crate::parts::tool(
                                &output_key,
                                &tool_terminal_command(name, command),
                                output,
                                s.tool_expanded(&output_key),
                                true,
                                *exit_code,
                                *duration_ms,
                                status.as_deref(),
                            )),
                    );
                }
                detail = detail.child(fold);
            }
        }
    }
    detail
}

/// Whether an entry is one stored tool call that can join a run: a captain's tool-only entry
/// that is not a dispatch attachment.
fn tool_run_entry(entry: &EntryView) -> bool {
    entry.role == "captain"
        && !entry.parts.is_empty()
        && entry.parts
            .iter()
            .all(|part| matches!(part, PartView::Tool { .. }) && dispatch_id(part).is_none())
}

/// A contiguous run of stored tool calls: one attribution line and one compact activity
/// summary carrying frozen counts. The calls stay available behind the disclosure.
fn tool_group_block(
    s: &State,
    shown: Option<&ThreadView>,
    entries: &[EntryView],
    author: Option<&str>,
    bot_id: Option<&str>,
) -> El {
    let group_key = format!("tool-group-{}", entries[0].id);
    let tools_key = format!("{group_key}-tools");
    let rows_key = format!("{tools_key}-rows");
    let live = shown.is_some_and(|thread| entries.iter().any(|entry| entry.id == thread.live.entry));
    let running = live && shown.is_some_and(|thread| thread.live.state == TurnState::Working);
    let counts = crate::state::tool_counts(entries.iter().flat_map(|entry| entry.parts.iter()).filter_map(|part| match part {
        PartView::Tool { name, .. } => Some(name.as_str()),
        _ => None,
    }));
    let refs: Vec<&EntryView> = entries.iter().collect();
    let mut block = col()
        .key(group_key.clone())
        .w_full()
        .fold_glide(theme::SPRING_BASE)
        .fold_feather(FOLD_FEATHER)
        .child(activity_line(s, &group_key, author, bot_id, live, running));
    if !counts.is_empty() {
        block = block.child(
            growth_stack(&format!("{group_key}-stack"))
                .pt(theme::ATTR_GAP)
                .child(tool_activity_row(s, &tools_key, &counts, || {
                    stored_group_detail(s, &refs, &rows_key)
                })),
        );
    }
    block
}

/// The conversation's own turn in flight: the bot's attribution with the breathing mark,
/// what it is thinking, the words so far, and the one compact tool-activity summary.
///
/// The wire names the entry this turn is writing into, and the store writes the same words
/// under that id, so the block carries the entry's own keys: what streams and what settles
/// are one block — same key, same width, same place — and the mark is the only thing that
/// stops. A daemon that names no entry falls back to keys of the live row's own.
fn turn_work_block(s: &State, row: &crate::state::LiveWorkRow, base: &str) -> El {
    let captain = s.shown_captain();
    let author = captain.map(|captain| captain.name.clone());
    let bot_id = captain.map(|captain| captain.id.clone());
    let mut rows: Vec<El> = Vec::new();
    rows.extend(thinking_rows(s, &format!("{base}-thinking"), &row.thinking, &row.thinking_blocks));
    if !row.text.trim().is_empty() {
        // The words sit where the stored entry's first part sits, under the same key. Only
        // the paced prefix is in the element; growing it a character at a time extends the
        // last line and adds lines below, never re-wrapping what is already read.
        let key = if row.entry.is_empty() {
            format!("{base}-text")
        } else {
            format!("part-{}-0", row.entry)
        };
        let thread = s.shown_thread_id();
        let paced = s.paced_live_text(&thread, base, &row.text);
        rows.push(
            fold_row(&format!("{base}-text-row")).child(crate::parts::prose_paced(
                &key,
                &paced,
                theme::BODY,
                theme::text(),
                WORD_FADE,
            )),
        );
    }
    let counts = crate::state::tool_counts(row.tools.iter().map(|tool| tool.name.as_str()));
    if !counts.is_empty() {
        let tools_key = format!("{base}-tools");
        let rows_key = format!("{tools_key}-rows");
        rows.push(tool_activity_row(s, &tools_key, &counts, || {
            live_tools_detail(s, row, &row.tools, &rows_key)
        }));
    }
    if let Some(details) = row_snapshot(row) {
        rows.push(
            fold_row(&format!("{base}-snapshot-row")).child(
                text(details)
                    .key(format!("{base}-snapshot"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            ),
        );
    }
    let mut block = col()
        .key(base.to_string())
        .w_full()
        .fold_glide(theme::SPRING_BASE)
        .fold_feather(FOLD_FEATHER)
        .child(activity_line(s, base, author.as_deref(), bot_id.as_deref(), true, row.running));
    if !rows.is_empty() {
        block = block.child(
            growth_stack(&format!("{base}-stack"))
                .pt(theme::ATTR_GAP)
                .gap(theme::PART_GAP)
                .children(rows),
        );
    }
    block
}

/// A dispatch in flight: the same eyebrow its settled record will carry, then the child's
/// own thinking, the text it has streamed, and the one compact tool-activity summary. This
/// is the dispatch's progress, not transcript history; once the work settles the record's
/// group takes its place with the typed result.
fn dispatch_work_block(s: &State, row: &crate::state::LiveWorkRow, base: &str, id: &str) -> El {
    let (bot, project, state, danger) = match &row.dispatch {
        Some(dispatch) => (
            dispatch.bot.as_str(),
            dispatch.project.as_str(),
            dispatch.state.as_str(),
            matches!(dispatch.state.as_str(), "failed" | "cancelled"),
        ),
        None => (
            s.shown_bot().map(|bot| bot.id.as_str()).unwrap_or(id),
            "",
            "",
            false,
        ),
    };
    let state = if s.daemon_offline {
        "unconfirmed"
    } else {
        dispatch_state(state)
    };
    let mut head = col()
        .key(format!("{base}-head"))
        .w_full()
        .gap(theme::ATTR_GAP)
        .child(dispatch_eyebrow(s, base, bot, project, state, danger && !s.daemon_offline, !s.daemon_offline));
    if let Some(dispatch) = &row.dispatch
        && let Some(meta) = dispatch_meta(dispatch, base)
    {
        head = head.child(meta);
    }
    if let Some(dispatch) = &row.dispatch
        && let Some(link) = dispatch_issue_link(s, base, dispatch)
    {
        head = head.child(link);
    }
    let mut rows: Vec<El> = Vec::new();
    rows.extend(thinking_rows(s, &format!("{base}-thinking"), &row.thinking, &row.thinking_blocks));
    let progress = row.dispatch.as_ref().and_then(|dispatch| dispatch.progress.as_ref());
    let streamed_text = progress.map_or(row.text.as_str(), |progress| progress.text.as_str());
    if !streamed_text.trim().is_empty() {
        let thread = s.shown_thread_id();
        let paced = s.paced_live_text(&thread, base, streamed_text);
        rows.push(
            fold_row(&format!("{base}-text-row")).child(crate::parts::prose_paced(
                &format!("{base}-text"),
                &paced,
                theme::BODY,
                theme::text(),
                WORD_FADE,
            )),
        );
    }
    if let Some(progress) = progress {
        let counts = crate::state::tool_counts(progress.tools.iter().map(String::as_str));
        if !counts.is_empty() {
            let tools_key = format!("{base}-progress-tools");
            let rows_key = format!("{tools_key}-rows");
            let tools = progress.tools.clone();
            let progress_base = base.to_string();
            rows.push(tool_activity_row(s, &tools_key, &counts, || {
                let mut detail = col().key(rows_key).w_full().gap(2.0);
                for (index, tool) in tools.iter().enumerate() {
                    detail = detail.child(
                        text(tool.clone())
                            .key(format!("{progress_base}-progress-tool-{index}"))
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .w_full()
                            .wrap(),
                    );
                }
                detail
            }));
        }
    } else {
        let counts = crate::state::tool_counts(row.tools.iter().map(|tool| tool.name.as_str()));
        if !counts.is_empty() {
            let tools_key = format!("{base}-tools");
            let rows_key = format!("{tools_key}-rows");
            rows.push(tool_activity_row(s, &tools_key, &counts, || {
                live_tools_detail(s, row, &row.tools, &rows_key)
            }));
        }
    }
    if let Some(details) = row_snapshot(row) {
        rows.push(
            fold_row(&format!("{base}-snapshot-row")).child(
                text(details)
                    .key(format!("{base}-snapshot"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            ),
        );
    }
    let mut block = col()
        .key(base.to_string())
        .w_full()
        .fold_glide(theme::SPRING_BASE)
        .fold_feather(FOLD_FEATHER)
        .child(head);
    if !rows.is_empty() {
        block = block.child(
            growth_stack(&format!("{base}-stack"))
                .pt(theme::ATTR_GAP)
                .gap(theme::PART_GAP)
                .children(rows),
        );
    }
    if row.work.is_some() {
        block = block.child(
            col()
                .key(format!("{base}-changes-row"))
                .w_full()
                .pt(theme::ATTR_GAP)
                .child(dispatch_changes_action(s, &format!("{base}-changes"), id)),
        );
    }
    block
}

/// The quiet snapshot line a live row shows before it has streamed any words or tools.
fn row_snapshot(row: &crate::state::LiveWorkRow) -> Option<String> {
    if !row.text.trim().is_empty()
        || !row.tools.is_empty()
        || row.dispatch.as_ref().and_then(|dispatch| dispatch.progress.as_ref()).is_some()
    {
        return None;
    }
    let mut details = Vec::new();
    if let Some(steps) = row.steps {
        details.push(format!("{steps} steps"));
    }
    if let Some(tool) = row.last_tool.as_deref().filter(|tool| !tool.is_empty()) {
        details.push(tool.to_string());
    }
    if let Some(at) = row.last_activity.as_deref().filter(|at| !at.is_empty()) {
        details.push(at.to_string());
    }
    (!details.is_empty()).then(|| details.join(" · "))
}

/// One tool call in a live row's expanded detail: its trace row, opening to the same
/// terminal block a stored call draws over the tail the poll carries. Opening the block
/// shows the tail with its clamp; asking for the rest fetches the whole output once.
fn live_tool_el(
    s: &State,
    row: &crate::state::LiveWorkRow,
    tool: &crate::state::LiveToolView,
    index: usize,
) -> El {
    let line = tool_row_label(&tool.name, &tool.summary);
    let prefix = if row.work.is_some() { "live-dispatch-tool" } else { "live-tool" };
    let key = if tool.call.is_empty() {
        format!("{prefix}-{index}")
    } else {
        format!("{prefix}-{}", tool.call)
    };
    // A dispatch's child tools carry identity and tail, not the conversation's own live
    // calls, so only the bot's own turn opens a call's full output.
    let interactive = row.work.is_none() && !tool.call.is_empty();
    let open_key = format!("{key}-row");
    let open = interactive && s.tool_expanded(&open_key);
    let meta = tool
        .duration_ms
        .map(|ms| (format!("{key}-duration"), crate::state::duration_label(ms)));
    let accessible = format!("Tool call: {line}");
    let failed = tool.status.as_deref() == Some("failed");
    let mut fold = fold_row(&open_key).child(trace_row(
        &format!("{key}-header"),
        &open_key,
        open,
        accessible,
        &format!("{key}-command"),
        line,
        meta,
        failed,
        interactive,
    ));
    if open {
        let output_key = format!("{key}-output");
        let command = tool_terminal_command(&tool.name, &tool.summary);
        let full = s.live_output(&tool.call);
        let expanded = s.live_expanded(&tool.call);
        let (output, total, open_full) = match full {
            Some(output) if expanded => (output, tool.lines.max(output.len()), true),
            Some(output) => (output, tool.lines.max(output.len()), false),
            None => (tool.tail.as_slice(), tool.lines, false),
        };
        fold = fold.child(
            col()
                .key(format!("{key}-detail"))
                .w_full()
                .pl(26.0)
                .pt(4.0)
                .child(crate::parts::live_tool(
                    &output_key,
                    Some(&tool.call),
                    &command,
                    output,
                    total,
                    open_full,
                    tool.exit_code,
                    tool.duration_ms,
                    tool.status.as_deref(),
                )),
        );
    }
    fold
}

/// The expanded detail of a live row's tools: each call's row, in order.
fn live_tools_detail(
    s: &State,
    row: &crate::state::LiveWorkRow,
    tools: &[crate::state::LiveToolView],
    rows_key: &str,
) -> El {
    let mut detail = col().key(rows_key.to_string()).w_full().gap(2.0);
    for (index, tool) in tools.iter().enumerate() {
        detail = detail.child(live_tool_el(s, row, tool, index));
    }
    detail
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

/// The composer's quiet metadata row, below the box: only what the wire and config actually
/// carry — the bot, its project, the selected engine and model, and the session's context and
/// queue readings. Absent fields are omitted, and when nothing is real the row is not drawn.
fn composer_metadata(s: &State) -> Option<El> {
    let target = s.composer_target();
    let bot = target
        .as_ref()
        .map(|target| target.name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            s.shown_bot()
                .map(|bot| bot.name.trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .or_else(|| s.conversation_title());
    let project = target
        .as_ref()
        .and_then(|target| target.project.clone())
        .or_else(|| s.shown_bot().and_then(|bot| bot.project.clone()))
        .filter(|project| !project.is_empty())
        .map(|project| s.project_name(&project));
    let engine = s
        .engine
        .label
        .clone()
        .filter(|label| !label.trim().is_empty())
        .or_else(|| s.engine.kind.clone().filter(|kind| !kind.trim().is_empty()));
    let model = s
        .engine
        .model
        .clone()
        .filter(|model| !model.trim().is_empty());
    let mut live_words = Vec::new();
    if let Some(shown) = s.shown_thread() {
        if let Some(percent) = shown.live.context_percent {
            live_words.push(format!("Context {percent}%"));
        }
        if shown.live.queued > 0 {
            live_words.push(format!("{} queued", shown.live.queued));
        }
    }
    let live = live_words.join(" · ");

    let mut left: Vec<(&'static str, String)> = Vec::new();
    if let Some(bot) = bot {
        left.push(("bot", bot));
    }
    if let Some(project) = project {
        left.push(("project", project));
    }
    if let Some(engine) = engine {
        left.push(("engine", engine));
    }
    if left.is_empty() && model.is_none() && live.is_empty() {
        return None;
    }

    let mut children: Vec<El> = Vec::new();
    for (index, (kind, value)) in left.iter().enumerate() {
        if index > 0 {
            children.push(
                text("·")
                    .key(format!("composer-meta-sep-{index}"))
                    .font(theme::SMALL)
                    .color(theme::muted_3())
                    .shrink(),
            );
        }
        match *kind {
            "bot" => children.push(
                text(value.clone())
                    .key("composer-meta-bot")
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink()
                    .max_w(140.0)
                    .truncate(),
            ),
            "project" => children.push(
                row()
                    .key("composer-meta-project")
                    .h(18.0)
                    .shrink()
                    .center_y()
                    .px(6.0)
                    .radius(theme::RADIUS_SM)
                    .fill(theme::raised())
                    .border(1.0, theme::line())
                    .child(
                        text(value.clone())
                            .key("composer-meta-project-label")
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .max_w(110.0)
                            .truncate(),
                    ),
            ),
            _ => children.push(
                text(value.clone())
                    .key("composer-meta-engine")
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .shrink()
                    .max_w(100.0)
                    .truncate(),
            ),
        }
    }
    let has_model = model.is_some();
    if let Some(model) = model {
        if !left.is_empty() {
            children.push(
                text("·")
                    .key("composer-meta-sep-model")
                    .font(theme::SMALL)
                    .color(theme::muted_3())
                    .shrink(),
            );
        }
        children.push(
            text(model)
                .key("composer-meta-model")
                .font(theme::SMALL)
                .color(theme::muted_2())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    } else if !left.is_empty() && !live.is_empty() {
        children.push(el().grow(1.0).min_w(0.0));
    }
    if !live.is_empty() {
        if !left.is_empty() || has_model {
            children.push(
                text("·")
                    .key("composer-meta-sep-live")
                    .font(theme::SMALL)
                    .color(theme::muted_3())
                    .shrink(),
            );
        }
        children.push(
            text(live)
                .key("composer-meta")
                .font(theme::SMALL)
                .color(theme::muted_2())
                .shrink(),
        );
    }
    Some(
        row()
            .key("composer-metadata")
            .w_full()
            .pl(14.0)
            .pr(14.0)
            .gap(6.0)
            .center_y()
            .children(children),
    )
}

/// The composer's quiet suggestion popover: the two slash verbs while the command word is
/// typed, or the bots the `@` fragment matches. It floats above the box on the popover step
/// with the card radius, border and overlay shadow and no entry motion; the keyboard's
/// highlighted row carries the selection fill and accent mark, descriptions sit in muted_2,
/// and picking one either completes the command or opens that bot's conversation with the
/// mention in the draft.
fn composer_suggestions(s: &State) -> Option<El> {
    let rows = s.suggestion_rows();
    if rows.is_empty() {
        return None;
    }
    let total = rows.len();
    let selected = s.highlighted_suggestion().unwrap_or(0);
    const PAD: f32 = 4.0;
    let content_h = total as f32 * SUGGESTION_ROW_H
        + total.saturating_sub(1) as f32 * SUGGESTION_GAP
        + PAD * 2.0;
    let visible_h = SUGGESTION_VISIBLE_ROWS as f32 * SUGGESTION_ROW_H
        + (SUGGESTION_VISIBLE_ROWS - 1) as f32 * SUGGESTION_GAP
        + PAD * 2.0;
    let split = rows
        .iter()
        .position(|row| matches!(row, ComposerSuggestion::Mention { .. }))
        .unwrap_or(total);
    let mut inner = col().w_full().gap(SUGGESTION_GAP);
    if split > 0 {
        let mut group = col().key("slash-suggestions").w_full().gap(SUGGESTION_GAP);
        for (index, row) in rows[..split].iter().enumerate() {
            group = group.child(composer_suggestion_row(index, total, row, index == selected));
        }
        inner = inner.child(group);
    }
    if split < total {
        let mut group = col().key("mention-suggestions").w_full().gap(SUGGESTION_GAP);
        for (offset, row) in rows[split..].iter().enumerate() {
            let index = split + offset;
            group = group.child(composer_suggestion_row(index, total, row, index == selected));
        }
        inner = inner.child(group);
    }
    let [ring, drop] = theme::overlay_shadow();
    Some(
        col()
            .key("composer-suggestions")
            .w(theme::MEASURE)
            .h(content_h.min(visible_h))
            .padding(PAD)
            .gap(SUGGESTION_GAP)
            .radius(theme::RADIUS_CARD)
            .fill(theme::popover())
            .border(1.0, theme::border())
            .box_shadow(ring)
            .box_shadow(drop)
            .role("listbox")
            .label("Suggestions")
            .scroll(ScrollSpec { stick_bottom: false })
            .on_mount(|s: &mut State, tx: &mut rune::Tx| {
                crate::shortcuts::reveal_suggestion(s, tx);
            })
            .child(inner),
    )
}

fn composer_suggestion_row(
    index: usize,
    total: usize,
    suggestion: &ComposerSuggestion,
    selected: bool,
) -> El {
    let key = suggestion.key(index);
    let mut item = row()
        .key(key.clone())
        .w_full()
        .h(SUGGESTION_ROW_H)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("option")
        .label(suggestion.label())
        .checked(selected)
        .focus_selected(selected)
        .position_in_set(index + 1, total)
        .fill(if selected { theme::selected() } else { theme::clear() })
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::raised())
        .focus_fill(theme::raised())
        .focus_ring(1.0, 2.0, theme::accent());
    if selected {
        item = item.child(
            el()
                .key(format!("{key}-mark"))
                .absolute(0.0, 8.0)
                .size(2.0, 12.0)
                .fill(theme::accent()),
        );
    }
    match suggestion {
        ComposerSuggestion::Slash { name, hint } => {
            let name_for_press = name.to_string();
            let name_for_key = name.to_string();
            item = item
                .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
                    s.complete_slash(&name_for_press);
                    tx.focus_when_shown("draft", true);
                })
                .on_key(move |s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.complete_slash(&name_for_key);
                        tx.focus_when_shown("draft", true);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text(name.to_string())
                        .key(format!("{key}-name"))
                        .font(theme::LABEL)
                        .color(theme::text())
                        .shrink(),
                )
                .child(
                    text(hint.to_string())
                        .key(format!("{key}-hint"))
                        .font(theme::SMALL)
                        .color(theme::muted_2())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .align(Align::End),
                );
        }
        ComposerSuggestion::Mention { id, name, detail } => {
            let id_for_press = id.clone();
            let name_for_press = name.clone();
            let id_for_key = id.clone();
            let name_for_key = name.clone();
            let shown = format!("@{name}");
            item = item
                .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
                    s.pick_mention(&id_for_press, &name_for_press);
                    tx.focus_when_shown("draft", true);
                })
                .on_key(move |s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.pick_mention(&id_for_key, &name_for_key);
                        tx.focus_when_shown("draft", true);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text(shown)
                        .key(format!("{key}-name"))
                        .font(theme::LABEL)
                        .color(theme::text())
                        .shrink()
                        .max_w(300.0)
                        .truncate(),
                );
            if let Some(detail) = detail {
                item = item.child(
                    text(detail.clone())
                        .key(format!("{key}-detail"))
                        .font(theme::SMALL)
                        .color(theme::muted_2())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .align(Align::End),
                );
            }
        }
    }
    item
}

/// The composer's reply bar: the target's speaker and a one-line excerpt, with a quiet
/// Cancel control. It names the entry an unknown id refers to without inventing content.
fn composer_reply_bar(s: &State) -> Option<El> {
    let target_id = s.reply_to.as_deref()?;
    let (who, excerpt) = match s.reply_target_entry() {
        Some(entry) => (
            entry_speaker(s, entry, s.shown_captain().map(|captain| captain.name.as_str())),
            entry_excerpt(entry, 72),
        ),
        None => (format!("entry {target_id}"), String::new()),
    };
    let prefix = format!("Replying to {who}");
    let line = if excerpt.is_empty() {
        prefix.clone()
    } else {
        format!("{prefix} · {excerpt}")
    };
    let spans = if excerpt.is_empty() {
        vec![]
    } else {
        vec![
            rune::Span::new(0, prefix.len()).color(theme::muted()),
            rune::Span::new(prefix.len(), line.len()).color(theme::text()),
        ]
    };
    let cancel = row()
        .key("reply-cancel")
        .h(22.0)
        .shrink()
        .px(8.0)
        .center_y()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label("Cancel reply")
        .help("Cancel reply")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.clear_reply_target())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.clear_reply_target();
                true
            } else {
                false
            }
        })
        .child(
            text("Cancel")
                .key("reply-cancel-label")
                .font(theme::SMALL)
                .color(theme::muted()),
        );
    Some(
        row()
            .key("composer-reply-bar")
            .w_full()
            .max_w(theme::MEASURE)
            .shrink()
            .gap(8.0)
            .center_y()
            .pl(10.0)
            .pr(4.0)
            .py(4.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(theme::panel())
            .border(1.0, theme::line())
            .child(
                rune::rich(line, spans)
                    .key("composer-reply-label")
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(cancel),
    )
}

/// The composer's pending file chips: each a quiet raised pill naming the file, with a
/// path tooltip and a small removable × button. They wrap into rows so a long list never
/// runs past the reading measure.
fn composer_pending_chips(s: &State) -> Option<El> {
    if s.pending_attachments.is_empty() {
        return None;
    }
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut width = 0.0f32;
    for (index, file) in s.pending_attachments.iter().enumerate() {
        let chip_w = 62.0 + (file.name.chars().count() as f32 * 7.0).min(180.0);
        if !current.is_empty() && width + chip_w + 6.0 > theme::MEASURE {
            rows.push(std::mem::take(&mut current));
            width = 0.0;
        }
        width += chip_w + 6.0;
        current.push(index);
    }
    if !current.is_empty() {
        rows.push(current);
    }
    let mut list = col()
        .key("composer-attachments")
        .w_full()
        .max_w(theme::MEASURE)
        .shrink()
        .gap(6.0);
    for (row_index, indices) in rows.into_iter().enumerate() {
        let mut line = row()
            .key(format!("composer-attachments-row-{row_index}"))
            .w_full()
            .shrink()
            .gap(6.0)
            .center_y();
        for index in indices {
            let file = &s.pending_attachments[index];
            let name = file.name.clone();
            let path = file.path.clone();
            let remove_index = index;
            let remove = row()
                .key(format!("pending-attachment-{index}-remove"))
                .size(20.0, 20.0)
                .shrink()
                .center_y()
                .justify_center()
                .radius(theme::RADIUS_PILL)
                .role("button")
                .label(format!("Remove attachment {name}"))
                .help(format!("Remove {name}\n{path}"))
                .focusable(true)
                .tab_always(true)
                .hover_fill(theme::hover())
                .focus_ring(1.0, 2.0, theme::accent())
                .on_press(move |s: &mut State| s.remove_attachment(remove_index))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.remove_attachment(remove_index);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text("×")
                        .key(format!("pending-attachment-{index}-remove-label"))
                        .font(theme::SMALL)
                        .color(theme::muted()),
                );
            let chip = row()
                .key(format!("pending-attachment-{index}"))
                .w_fit()
                .h(24.0)
                .shrink()
                .gap(4.0)
                .pl(8.0)
                .pr(2.0)
                .center_y()
                .radius(theme::RADIUS_PILL)
                .fill(theme::raised())
                .border(1.0, theme::line())
                .label(format!("Attachment {name} at {path}"))
                .help(format!("{name}\n{path}"))
                .child(
                    text(name)
                        .key(format!("pending-attachment-{index}-name"))
                        .font(theme::LABEL)
                        .color(theme::text())
                        .max_w(180.0)
                        .truncate(),
                )
                .child(remove);
            line = line.child(chip);
        }
        list = list.child(line);
    }
    Some(list)
}

/// The inline path field the Attach control opens: an absolute path, or one relative to the
/// thread's project root. Enter adds a chip and keeps the field open for the next file;
/// Escape closes it and returns the keyboard to the message field.
fn composer_attach_field(s: &State) -> Option<El> {
    if !s.attach_open {
        return None;
    }
    let input = text_input(&s.attach_path, theme::BODY)
        .key("attach-path")
        .label_static("Path to a file to attach")
        .placeholder("Absolute path, or relative to the project root", theme::muted())
        .color(theme::text())
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .on_edit(|s: &mut State| &mut s.attach_path)
        .on_submit(|s: &mut State, tx: &mut rune::Tx| {
            if s.attach_pending() {
                tx.focus_when_shown("attach-path", true);
            }
        })
        .on_input_key(|s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Escape) {
                s.close_attach_field();
                tx.focus_when_shown("draft", true);
                true
            } else {
                false
            }
        });
    let can_add = !s.attach_path.text.trim().is_empty();
    let add = row()
        .key("attach-add")
        .h(24.0)
        .shrink()
        .px(10.0)
        .center_y()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label("Add attachment")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| {
            s.attach_pending();
        })
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.attach_pending();
                true
            } else {
                false
            }
        })
        .child(
            text("Add")
                .key("attach-add-label")
                .font(theme::SMALL)
                .color(if can_add { theme::text() } else { theme::muted() }),
        );
    let cancel = row()
        .key("attach-cancel")
        .h(24.0)
        .shrink()
        .px(8.0)
        .center_y()
        .radius(theme::RADIUS_SM)
        .role("button")
        .label("Close attach field")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.close_attach_field())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.close_attach_field();
                true
            } else {
                false
            }
        })
        .child(
            text("Close")
                .key("attach-cancel-label")
                .font(theme::SMALL)
                .color(theme::muted()),
        );
    Some(
        row()
            .key("composer-attach-field")
            .w_full()
            .max_w(theme::MEASURE)
            .shrink()
            .gap(6.0)
            .center_y()
            .pl(12.0)
            .pr(4.0)
            .py(5.0)
            .radius(theme::RADIUS_FIELD)
            .fill(theme::raised())
            .border(1.0, theme::line())
            .child(input)
            .child(add)
            .child(cancel),
    )
}

/// The composer: a raised box on the reading column, with the draft on its first row and the
/// Attach and Send controls sharing the row below it. It rests on the white .09 hairline and
/// lights the accent focus-within ring while the draft holds focus; under the box runs the
/// muted metadata row the wire and config actually fill.
fn composer(s: &State) -> El {
    let addressed = s.shown_bot()
        .map(|bot| bot.name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| s.conversation_title())
        .unwrap_or_else(|| "monkey".to_string());
    let root_bot = s.page == Page::Home
        || s.shown_bot().is_some_and(|bot| bot.kind == crate::state::BotKind::Root);
    let placeholder = if root_bot {
        format!("Ask {addressed} anything…")
    } else {
        format!("Message {addressed}")
    };
    let mut field = text_input(&s.draft, theme::BODY)
        .key("draft")
        .label_static("Message the captain")
        .placeholder(placeholder, theme::muted_2())
        .color(theme::text())
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .on_edit(|s: &mut State| &mut s.draft)
        .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
            s.suggestions_changed();
            crate::shortcuts::reveal_suggestion(s, tx);
        })
        .on_key_preview(|s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            crate::shortcuts::composer_suggestions(s, event, tx)
        })
        .on_submit(|s: &mut State, _: &mut rune::Tx| s.submit());
    if let Some(key) = s.highlighted_suggestion_key() {
        field = field
            .role("combobox")
            .has_popup(HasPopup::Listbox)
            .auto_complete(AutoComplete::List)
            .controls("composer-suggestions")
            .expanded(true)
            .active_descendant(key);
    }
    field = field.w_full().grid_place(0, 2, 0, 1).no_focus_ring();

    let working = !s.daemon_offline
        && s.shown_thread()
            .is_some_and(|thread| thread.live.state == TurnState::Working);
    let can_steer = !working || s.can_steer_mid_turn();
    let ready = s.has_composer_content() && can_steer && !s.send_busy();
    let attach = row()
        .key("composer-attach")
        .h(28.0)
        .shrink()
        .px(8.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label("Attach a file")
        .help("Attach a file")
        .expanded(s.attach_open)
        .controls("composer-attach-field")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::popover())
        .focus_fill(theme::popover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press_tx(|s: &mut State, tx: &mut rune::Tx| {
            let opening = !s.attach_open;
            s.toggle_attach_field();
            if opening {
                tx.focus_when_shown("attach-path", true);
            } else {
                tx.focus_when_shown("draft", true);
            }
        })
        .on_key(|s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                let opening = !s.attach_open;
                s.toggle_attach_field();
                if opening {
                    tx.focus_when_shown("attach-path", true);
                } else {
                    tx.focus_when_shown("draft", true);
                }
                true
            } else {
                false
            }
        })
        .child(
            text("Attach")
                .key("composer-attach-label")
                .font(theme::SMALL)
                .color(theme::muted()),
        )
        .grid_place(0, 1, 1, 1);
    let send = row()
        .key("send")
        .h(28.0)
        .w_full()
        .justify_center()
        .px(12.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if ready { theme::accent() } else { theme::clear() })
        .motion(theme::SPRING_FAST)
        .role("button")
        .label("Send")
        .help("Send")
        .help_keys(["Enter"])
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .aria_disabled(!ready)
        .on_press(move |s: &mut State| {
            if ready {
                s.submit();
            }
        })
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if !ready {
                return false;
            }
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.submit();
                true
            } else {
                false
            }
        })
        .child(
            text("Send")
                .key("send-label")
                .font(theme::LABEL)
                .color(if ready { theme::on_accent() } else { theme::muted() })
                .shrink(),
        )
        .grid_place(1, 1, 1, 1);

    let wide = matches!(s.page, Page::Triage);
    let field_row = row()
        .key("composer-field")
        .w_full()
        .grid_columns(&[rune::GridTrack::new(0.0, 1.0), rune::GridTrack::fixed(64.0)])
        .gap(4.0)
        .px(12.0)
        .pt(10.0)
        .pb(8.0)
        .radius(theme::RADIUS_COMPOSER)
        .fill(theme::raised())
        .border(1.0, if s.draft.focused { theme::border() } else { theme::line() })
        .focus_within_ring(1.5, 0.0, theme::accent())
        .focus_within_ring_except("composer-attach")
        .focus_within_ring_except("send")
        .child(attach)
        .child(field)
        .child(send);
    let field_row = if wide { field_row.w_full() } else { field_row.w_full().max_w(theme::MEASURE) };
    let strips = if s.error_shown_inline() { None } else { error_strip(s) };
    let content = col()
        .key("composer-column")
        .shrink()
        .gap(8.0)
        .children(strips)
        .children(composer_suggestions(s))
        .children(composer_reply_bar(s))
        .children(composer_pending_chips(s))
        .children(composer_attach_field(s))
        .child(field_row)
        .children(composer_metadata(s));
    let mut content = content;
    if working && !s.can_steer_mid_turn() {
        content = content.child(
            text("This engine can't take messages mid-turn. Wait for it to finish.")
                .key("composer-no-steer")
                .font(theme::SMALL)
                .color(theme::muted())
                .w(theme::MEASURE)
                .pl(14.0)
                .wrap(),
        );
    }
    let content = if wide { content.w_full() } else { content.w_full().max_w(theme::MEASURE) };
    let outer = row()
        .key("composer")
        .w_full()
        .shrink()
        .pb(24.0)
        .px(theme::MARGIN)
        .child(content);
    if wide { outer } else { outer.justify_center() }
}

fn bot_inbox_page(s: &State, id: &str) -> El {
    let name = s.bot(id).map(|bot| bot.name.as_str()).unwrap_or("Bot");
    let refresh = id.to_string();
    let conversation = id.to_string();
    let inbox_title = if name.ends_with('s') {
        format!("{name}' inbox")
    } else {
        format!("{name}'s inbox")
    };
    let mut body = col().key("bot-inbox-column").w_full().px(theme::MARGIN).pt(32.0).pb(16.0).gap(16.0)
        .child(text(inbox_title).key("bot-inbox-title")
            .font(theme::TITLE).color(theme::text()).w_full().wrap())
        .child(row().gap(8.0)
            .child(home_card_quiet_button("bot-inbox-refresh", "Refresh", move |s: &mut State| s.open_bot_inbox(&refresh)))
            .child(home_card_quiet_button("bot-inbox-conversation", "Open conversation", move |s: &mut State| s.open_bot(&conversation))));
    if let Some(digest) = bot_inbox_digest_section(s, id) {
        body = body.child(digest);
    }
    match s.bot_inbox.as_ref().filter(|(bot, _)| bot == id).and_then(|(_, result)| result.as_ref()) {
        None => {
            body = body.child(text("Loading inbox…").key("bot-inbox-loading").font(theme::SMALL).color(theme::muted()));
        }
        Some(Err(error)) => {
            body = body.child(text(error.clone()).key("bot-inbox-error").font(theme::SMALL).color(theme::danger()).w_full().wrap());
        }
        Some(Ok(inbox)) => {
            let mut count = 0;
            let actionable: Vec<_> = inbox.asks.iter().filter(|item| item.actionable && !s.cleared_home_asks.contains(&item.ask.id)).collect();
            if !actionable.is_empty() {
                body = body.child(text(format!("Needs you · {}", actionable.len()))
                    .key("bot-inbox-needs-you").font(theme::HEADING).color(theme::text()));
            }
            for item in actionable {
                count += 1;
                if s.bot_inbox_expanded.get(id).and_then(|ask| ask.as_deref()) == Some(item.ask.id.as_str()) {
                    let ask = s.snapshot.asks.iter().find(|ask| ask.id == item.ask.id
                        && home_ask_bot_id(s, ask) == item.bot).unwrap_or(&item.ask);
                    let card = match &ask.proposal {
                        Some(proposal) => home_proposal_card(s, ask, proposal),
                        None => home_ask_card(s, ask),
                    };
                    body = body.child(home_inbox_row(&ask.id, card));
                } else {
                    let title = item.ask.proposal.as_ref().map(|proposal| proposal.name.as_str()).unwrap_or(&item.ask.question).to_string();
                    let bot = id.to_string();
                    let ask_id = item.ask.id.clone();
                    body = body.child(home_inbox_row(&item.ask.id, home_card_quiet_button(&format!("bot-inbox-expand-{}", item.ask.id), &format!("{title}  ›"), move |s: &mut State| {
                        s.bot_inbox_expanded.insert(bot.clone(), Some(ask_id.clone()));
                    })));
                }
            }
            let parent_asks: Vec<_> = inbox.asks.iter().filter(|item| !item.actionable && !s.cleared_home_asks.contains(&item.ask.id)).collect();
            let mut parent_group = col().key("bot-inbox-parent-questions").w_full().gap(8.0);
            if !parent_asks.is_empty() {
                parent_group = parent_group.child(text(format!("With your bots · {}", parent_asks.len()))
                    .key("bot-inbox-with-bots").font(theme::HEADING).color(theme::text()));
            }
            for item in parent_asks {
                count += 1;
                let title = item.ask.proposal.as_ref().map(|proposal| proposal.name.as_str()).unwrap_or(&item.ask.question);
                let mut card = home_card_shell(&format!("bot-inbox-ask-{}", item.ask.id))
                    .child(col().w_full().px(16.0).py(14.0).gap(6.0)
                        .child(text("For the parent bot").font(theme::SMALL).color(theme::muted()))
                        .child(text(title.to_string()).font(theme::HEADING).color(theme::text()).w_full().wrap()));
                if let Some(detail) = item.ask.proposal.as_ref().map(|proposal| proposal.charter.as_str()).or(item.ask.detail.as_deref()) {
                    card = card.child(text(detail.to_string()).font(theme::SMALL).color(theme::muted()).w_full().px(16.0).pb(14.0).wrap());
                }
                parent_group = parent_group.child(card);
            }
            count += inbox.completions.len();
            if !inbox.completions.is_empty() {
                let scope = format!("bot-inbox:{id}");
                let all = s.results_show_all.contains(&scope);
                let mut results = home_card_shell("bot-inbox-results");
                for item in inbox.completions.iter().take(if all { usize::MAX } else { 3 }) {
                    results = results.child(completion_row(s, &scope, "bot-inbox", &item.dispatch,
                        &item.dispatch.assignment, &item.evidence, Some((id, item.revision))));
                }
                if inbox.completions.len() > 3 {
                    results = results.child(results_toggle(&scope, all));
                }
                body = body.child(text("Results").font(theme::HEADING).color(theme::text())).child(results);
            }
            body = body.child(parent_group);
            if let Some(error) = s.bot_inbox_refresh_errors.get(id) {
                body = body.child(text(format!("Inbox refresh failed; showing the last reading: {error}"))
                    .key("bot-inbox-refresh-error").font(theme::SMALL)
                    .color(theme::danger()).w_full().wrap());
            }
            if count == 0 {
                body = body.child(text("No open asks or unacknowledged completions.").key("bot-inbox-empty").font(theme::SMALL).color(theme::muted()));
            }
        }
    }
    col().key("bot-inbox").w_full().grow(1.0).min_h(0.0).fill(theme::panel())
        .child(col().key("bot-inbox-scroll").w_full().grow(1.0).shrink().min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false }).child(body))
        .child(composer(s))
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

fn home(s: &State, cx: &mut Cx<State>) -> El {
    let wide = cx.layout_with("home-column", |rect| rect[2] >= 944.0).unwrap_or(false);
    let mut body = col()
        .key("home-column")
        .w_full()
        .max_w(1120.0)
        .shrink()
        .pt(16.0)
        .pb(16.0);
    body = body.child(col().key("home-dashboard").w_full()
        .child(home_dashboard(s, wide)));
    col()
        .key("mission-home")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::panel())
        .child(col().key("mission-home-scroll").w_full().grow(1.0).shrink().min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .child(row().w_full().px(theme::MARGIN).justify_center().child(body)))
        .child(composer(s))
}

fn home_dashboard(s: &State, wide: bool) -> El {
    let mut body = col().key("home-bands").w_full().gap(0.0);
    body = body.child(home_lead(s));
    if let Some(digest) = home_digest_section(s) {
        body = body.child(digest);
    }
    let root = home_root_bot_id(s);
    let count = s.bot_inbox.as_ref().filter(|(bot, _)| bot == &root)
        .and_then(|(_, result)| result.as_ref()).and_then(|result| result.as_ref().ok())
        .map(|inbox| inbox.asks.iter().filter(|item| item.actionable
            && matches!(item.ask.resolution, crate::state::AskResolution::Open)
            && !s.cleared_home_asks.contains(&item.ask.id)).count());
    let heading = count.map_or_else(|| "Needs you".to_string(), |count| format!("Needs you · {count}"));
    let decisions = col().key("home-decisions").min_w(0.0).w_full()
        .child(home_section("inbox", &heading, None, home_inbox(s)))
        .children(home_other_questions(s));
    let results = col().key("home-results").min_w(0.0).w_full().child(home_section(
        "briefing",
        "Work & results",
        Some(home_card_quiet_button("briefing-refresh", "Refresh", |s: &mut State| s.refresh_briefing())),
        home_briefing(s),
    )).child(home_landing_history(s));
    let has_questions = count.is_none_or(|count| count > 0);
    let columns = if !has_questions {
        col().key("home-columns").w_full().child(results).child(decisions)
    } else if wide {
        row().key("home-columns").w_full().items_start().gap(24.0)
            .child(decisions.grow(2.0).shrink())
            .child(results.grow(1.0).shrink())
    } else {
        col().key("home-columns").w_full().child(decisions).child(results)
    };
    body = body.child(columns);
    body
}

fn home_digest_section(s: &State) -> Option<El> {
    let bot = home_root_bot_id(s);
    let slot = s.digest_slot(&bot)?;
    if matches!(slot.view.as_ref(), Some(Err(crate::state::BotDigestReadError::Unsupported))) {
        return None;
    }
    let mut summary = col().key("home-digest-section").w_full().max_w(theme::MEASURE).pt(8.0).gap(6.0);
    if let Some(Ok(view)) = &slot.view {
        if let Some(fact) = view.digest.as_ref().and_then(|record| record.lines.iter()
            .find(|line| line.kind == crate::state::DigestLineKind::Fact
                && !line.refs.iter().any(|reference| reference.starts_with("ask:"))))
        {
            summary = summary.child(text(fact.text.clone()).key("home-digest-brief")
                .font(theme::SMALL).color(theme::text()).w_full().wrap());
        } else {
            summary = summary.child(el().key("home-digest-brief-empty").h(18.0));
        }
        let status = if !view.generated.available {
            format!("Summary unavailable — {}", view.generated.note.as_deref().unwrap_or("generation is unavailable"))
        } else if view.stale == Some(crate::state::DigestStaleness::Changed) {
            "Summary out of date".to_string()
        } else if view.digest.is_some() {
            "Summary up to date".to_string()
        } else {
            "No summary yet".to_string()
        };
        summary = summary.child(text(status).key("home-digest-freshness")
            .font(theme::SMALL).color(theme::muted()).w_full().wrap());
    } else if let Some(Err(error)) = &slot.view {
        summary = summary.child(text(error.message()).key("home-digest-error")
            .font(theme::SMALL).color(theme::danger()).w_full().wrap());
    } else {
        summary = summary.child(text("Loading summary…").key("home-digest-loading")
            .font(theme::SMALL).color(theme::muted()));
    }
    if let Some(error) = &slot.generate_error {
        summary = summary.child(text(error.clone()).key("home-summary-generate-error")
            .font(theme::SMALL).color(theme::danger()).w_full().wrap());
    }
    let label = if s.home_briefing_open { "Hide briefing" } else { "Full briefing" };
    let mut controls = row().key("home-digest-controls").w_full().gap(12.0).flex_wrap()
        .child(home_card_quiet_button("home-digest-toggle", label, |s: &mut State| {
            s.home_briefing_open = !s.home_briefing_open;
        }));
    if let Some(action) = digest_generate_action(&bot, "home-digest", slot) {
        controls = controls.child(action);
    }
    summary = summary.child(controls);
    if s.home_briefing_open {
        summary = summary.child(digest_card(s, &bot, "home-digest", slot));
    }
    Some(summary)
}

fn bot_inbox_digest_section(s: &State, bot: &str) -> Option<El> {
    let slot = s.digest_slot(bot)?;
    if matches!(slot.view.as_ref(), Some(Err(crate::state::BotDigestReadError::Unsupported))) {
        return None;
    }
    let open = s.bot_briefings_open.contains(bot);
    let mut section = col().key("bot-inbox-digest-section").w_full()
        .max_w(theme::MEASURE).gap(6.0);
    if let Some(Ok(view)) = &slot.view {
        if let Some(fact) = view.digest.as_ref().and_then(|record| record.lines.iter()
            .find(|line| line.kind == crate::state::DigestLineKind::Fact
                && !line.refs.iter().any(|reference| reference.starts_with("ask:"))))
        {
            section = section.child(text(fact.text.clone()).key("bot-inbox-digest-brief")
                .font(theme::SMALL).color(theme::text()).w_full().wrap());
        }
        let status = if !view.generated.available {
            format!("Summary unavailable — {}", view.generated.note.as_deref().unwrap_or("generation is unavailable"))
        } else if view.stale == Some(crate::state::DigestStaleness::Changed) {
            "Summary out of date".to_string()
        } else if view.digest.is_some() {
            "Summary up to date".to_string()
        } else {
            "No summary yet".to_string()
        };
        section = section.child(text(status).key("bot-inbox-digest-freshness")
            .font(theme::SMALL).color(theme::muted()).w_full().wrap());
    } else if let Some(Err(error)) = &slot.view {
        section = section.child(text(error.message()).key("bot-inbox-summary-error")
            .font(theme::SMALL).color(theme::danger()).w_full().wrap());
    } else {
        section = section.child(text("Loading summary…").key("bot-inbox-summary-loading")
            .font(theme::SMALL).color(theme::muted()));
    }
    if let Some(error) = &slot.generate_error {
        section = section.child(text(error.clone()).key("bot-inbox-summary-generate-error")
            .font(theme::SMALL).color(theme::danger()).w_full().wrap());
    }
    let id = bot.to_string();
    let label = if open { "Hide briefing" } else { "Full briefing" };
    let mut controls = row().key("bot-inbox-digest-controls").w_full().gap(12.0).flex_wrap()
        .child(home_card_quiet_button("bot-inbox-digest-toggle", label, move |s: &mut State| {
            if !s.bot_briefings_open.remove(&id) {
                s.bot_briefings_open.insert(id.clone());
            }
        }));
    if let Some(action) = digest_generate_action(bot, "bot-inbox-digest", slot) {
        controls = controls.child(action);
    }
    section = section.child(controls);
    if open {
        section = section.child(digest_card(s, bot, "bot-inbox-digest", slot));
    }
    Some(section)
}

fn digest_generate_action(
    bot: &str,
    prefix: &str,
    slot: &crate::state::BotDigestSlot,
) -> Option<El> {
    if slot.generating {
        return Some(
            text("Generating…")
                .key(format!("{prefix}-generating-label"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    }
    if slot.loading || !slot.available() {
        return None;
    }
    let label = if slot.view().is_some_and(|view| view.digest.is_some()) {
        "Refresh digest"
    } else {
        "Generate digest"
    };
    let bot = bot.to_string();
    Some(home_card_quiet_button(
        &format!("{prefix}-generate"),
        label,
        move |s: &mut State| s.generate_digest(&bot),
    ))
}

fn digest_card(
    s: &State,
    bot: &str,
    prefix: &str,
    slot: &crate::state::BotDigestSlot,
) -> El {
    let card = home_card_shell(&format!("{prefix}-card"));
    let mut body = col()
        .key(format!("{prefix}-body"))
        .w_full()
        .px(16.0)
        .py(14.0)
        .gap(12.0);
    if slot.generating {
        body = body.child(
            text("Generating digest…")
                .key(format!("{prefix}-generating"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    if let Some(error) = &slot.generate_error {
        body = body.child(
            text(error.clone())
                .key(format!("{prefix}-generate-error"))
                .font(theme::SMALL)
                .color(theme::danger())
                .w_full()
                .wrap(),
        );
    }
    if let Some(notice) = slot.generate_notice {
        body = body.child(
            text(notice.label())
                .key(format!("{prefix}-notice"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    match &slot.view {
        None => {
            body = body.child(
                text("Loading digest…")
                    .key(format!("{prefix}-loading"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            );
        }
        Some(Err(error)) => {
            body = body.child(
                text(error.message())
                    .key(format!("{prefix}-error"))
                    .font(theme::SMALL)
                    .color(theme::danger())
                    .w_full()
                    .wrap(),
            );
        }
        Some(Ok(view)) => {
            if slot.loading {
                body = body.child(
                    text("Refreshing digest…")
                        .key(format!("{prefix}-refreshing"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                );
            }
            body = digest_view_body(s, bot, prefix, view, body);
        }
    }
    card.child(body)
}

fn digest_view_body(
    s: &State,
    bot: &str,
    prefix: &str,
    view: &crate::state::BotDigestView,
    mut body: El,
) -> El {
    use crate::state::DigestLineKind;
    let stale = view.stale;
    let title = match view.digest.as_ref() {
        Some(record) if record.scope == "root" => "What needs you".to_string(),
        Some(_) => "At a glance".to_string(),
        None => "No digest yet".to_string(),
    };
    let mut head = row()
        .key(format!("{prefix}-head"))
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            text(title)
                .key(format!("{prefix}-title"))
                .font(theme::HEADING)
                .color(theme::text())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    if let Some(stale) = stale {
        let color = if stale == crate::state::DigestStaleness::Changed {
            theme::warning()
        } else {
            theme::muted()
        };
        head = head.child(
            row()
                .key(format!("{prefix}-stale-badge"))
                .shrink()
                .px(8.0)
                .py(2.0)
                .center_y()
                .radius(theme::RADIUS_PILL)
                .fill(theme::panel())
                .border(1.0, theme::line())
                .child(
                    text(stale.label())
                        .key(format!("{prefix}-stale"))
                        .font(theme::SMALL)
                        .color(color)
                        .shrink(),
                ),
        );
    }
    body = body.child(head);
    if let Some(record) = &view.digest {
        let mut meta = Vec::new();
        let mut meta_full = Vec::new();
        if !record.generated_at.trim().is_empty() {
            meta.push(format!(
                "Generated {}",
                crate::attention::short_time(&record.generated_at)
            ));
            meta_full.push(format!(
                "Generated {}",
                crate::attention::full_time(&record.generated_at)
                    .unwrap_or_else(|| record.generated_at.clone())
            ));
        }
        if !record.input_at.trim().is_empty() {
            meta.push(format!(
                "Snapshot {}",
                crate::attention::short_time(&record.input_at)
            ));
            meta_full.push(format!(
                "Snapshot {}",
                crate::attention::full_time(&record.input_at)
                    .unwrap_or_else(|| record.input_at.clone())
            ));
        }
        if !meta.is_empty() {
            let full = meta_full.join(" · ");
            body = body.child(
                text(meta.join(" · "))
                    .key(format!("{prefix}-meta"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap()
                    .label(full.clone())
                    .help(full),
            );
        }
        body = body.child(digest_stat_strip(prefix, record, stale));
        let model = record
            .coverage
            .model
            .as_ref()
            .filter(|model| !model.model.trim().is_empty());
        let pulls = record.coverage.github_pulls.as_ref();
        if model.is_some() || pulls.is_some() {
            let mut coverage = row()
                .key(format!("{prefix}-coverage"))
                .w_full()
                .gap(12.0)
                .flex_wrap()
                .items_center();
            if let Some(model) = model {
                coverage = coverage.child(
                    text(format!("Model {} · {} ms", model.model, model.generated_ms))
                        .key(format!("{prefix}-model"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .shrink(),
                );
            }
            if let Some(pulls) = pulls {
                coverage = coverage.child(
                    text(format!(
                        "Pull status: {} · {} cached · {} unknown",
                        pulls.read, pulls.cached_rows, pulls.unknown_refs
                    ))
                    .key(format!("{prefix}-pulls"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink(),
                );
            }
            body = body.child(coverage);
        }
    } else {
        body = body.child(
            text("Generate a short summary from the raw records below.")
                .key(format!("{prefix}-empty-hint"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    if !view.generated.available {
        let note = view
            .generated
            .note
            .clone()
            .unwrap_or_else(|| "Digest generation is unavailable on this install.".into());
        body = body.child(
            text(note)
                .key(format!("{prefix}-unavailable"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    let Some(record) = &view.digest else {
        return body;
    };
    if !record.lines.is_empty() {
        let mut lines = col()
            .key(format!("{prefix}-lines"))
            .w_full()
            .gap(12.0);
        let attention: Vec<(usize, &crate::state::DigestLine)> = record
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.kind == DigestLineKind::Attention
                && !line.refs.iter().any(|reference| reference.strip_prefix("ask:")
                    .is_some_and(|id| s.digest_ask(bot, id).is_some())))
            .collect();
        let facts: Vec<(usize, &crate::state::DigestLine)> = record
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.kind == DigestLineKind::Fact)
            .collect();
        if let Some(group) = digest_line_group(prefix, "attention", "Attention", attention) {
            lines = lines.child(group);
        }
        if let Some(group) = digest_line_group(prefix, "fact", "Facts", facts) {
            lines = lines.child(group);
        }
        body = body.child(lines);
    }
    if !record.suggestions.is_empty() {
        if s.digest_inbox_loading(bot) || s.digest_inbox_error(bot).is_some() {
            body = body.child(digest_raw_inbox_notice(s, bot, prefix));
        }
        let mut suggestions = col()
            .key(format!("{prefix}-suggestions"))
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .key(format!("{prefix}-suggestions-head"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("Next steps")
                            .key(format!("{prefix}-suggestions-title"))
                            .font(theme::CAPTION)
                            .color(theme::muted())
                            .shrink(),
                    )
                    .child(
                        text(record.suggestions.len().to_string())
                            .key(format!("{prefix}-suggestions-count"))
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink(),
                    ),
            );
        let mut list = col()
            .key(format!("{prefix}-suggestions-list"))
            .w_full()
            .fill(theme::raised())
            .border(1.0, theme::line())
            .radius(theme::RADIUS_CONTROL);
        for (index, suggestion) in record.suggestions.iter().enumerate() {
            list = list.child(digest_suggestion_row(s, bot, prefix, index, suggestion));
        }
        suggestions = suggestions.child(list);
        body = body.child(suggestions);
    }
    if record.lines.is_empty() && record.suggestions.is_empty() {
        body = body.child(
            text("This digest has no lines or suggestions.")
                .key(format!("{prefix}-record-empty"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    if record.coverage.dropped.any() {
        let dropped = &record.coverage.dropped;
        let mut line = format!(
            "Partial digest: {} lines, {} suggestions and {} unresolved refs were dropped.",
            dropped.lines, dropped.suggestions, dropped.unresolved_refs
        );
        if !dropped.kinds.is_empty() {
            line.push_str(&format!(" Kinds: {}.", dropped.kinds.join(", ")));
        }
        body = body.child(
            text(line)
                .key(format!("{prefix}-partial"))
                .font(theme::SMALL)
                .color(theme::warning())
                .w_full()
                .wrap(),
        );
    }
    for (index, limitation) in record.coverage.limitations.iter().enumerate() {
        body = body.child(
            text(limitation.clone())
                .key(format!("{prefix}-limitation-{index}"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    body
}

fn digest_stat_strip(
    prefix: &str,
    record: &crate::state::DigestRecord,
    stale: Option<crate::state::DigestStaleness>,
) -> El {
    use crate::state::{DigestLineKind, DigestStaleness};
    let attention = record
        .lines
        .iter()
        .filter(|line| line.kind == DigestLineKind::Attention)
        .count();
    let facts = record
        .lines
        .iter()
        .filter(|line| line.kind == DigestLineKind::Fact)
        .count();
    let steps = record.suggestions.len();
    let (input, input_color) = match stale {
        Some(DigestStaleness::Changed) => ("Changed", theme::warning()),
        Some(DigestStaleness::Unchanged) => ("Unchanged", theme::muted()),
        None => ("Unknown", theme::muted()),
    };
    let generated = if record.generated_at.trim().is_empty() {
        "Time not recorded".to_string()
    } else {
        format!(
            "Generated {}",
            crate::attention::short_time(&record.generated_at)
        )
    };
    let cells = [
        (
            "attention",
            "Attention",
            attention.to_string(),
            "Digest lines",
            if attention > 0 { theme::warning() } else { theme::text() },
        ),
        (
            "facts",
            "Facts",
            facts.to_string(),
            "Digest lines",
            theme::text(),
        ),
        (
            "steps",
            "Next steps",
            steps.to_string(),
            "Suggested actions",
            theme::text(),
        ),
        ("input", "Input", input.to_string(), generated.as_str(), input_color),
    ];
    let mut strip = row()
        .key(format!("{prefix}-stats"))
        .w_full()
        .fill(theme::panel())
        .border(1.0, theme::line())
        .radius(theme::RADIUS_CONTROL);
    for (index, (key, label, value, note, color)) in cells.into_iter().enumerate() {
        let mut cell = col()
            .key(format!("{prefix}-stat-{key}"))
            .grow(1.0)
            .min_w(0.0)
            .px(14.0)
            .py(10.0)
            .gap(2.0);
        if index > 0 {
            cell = cell.border_sides([0.0, 0.0, 0.0, 1.0], theme::line());
        }
        strip = strip.child(
            cell.child(
                text(label)
                    .key(format!("{prefix}-stat-{key}-label"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            )
            .child(
                text(value)
                    .key(format!("{prefix}-stat-{key}-value"))
                    .font(theme::TITLE)
                    .color(color)
                    .w_full()
                    .wrap(),
            )
            .child(
                text(note)
                    .key(format!("{prefix}-stat-{key}-note"))
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .w_full()
                    .wrap(),
            ),
        );
    }
    strip
}

fn digest_line_group(
    prefix: &str,
    group_key: &str,
    title: &str,
    lines: Vec<(usize, &crate::state::DigestLine)>,
) -> Option<El> {
    use crate::state::DigestLineKind;
    if lines.is_empty() {
        return None;
    }
    let count = lines.len();
    let mut rows = col()
        .key(format!("{prefix}-group-{group_key}-rows"))
        .w_full()
        .gap(2.0);
    for (index, line) in lines {
        let dot_color = match line.kind {
            DigestLineKind::Attention => theme::warning(),
            DigestLineKind::Fact => theme::info(),
        };
        rows = rows.child(
            row()
                .key(format!("{prefix}-line-{index}"))
                .w_full()
                .gap(10.0)
                .items_start()
                .py(3.0)
                .child(
                    row()
                        .key(format!("{prefix}-line-gutter-{index}"))
                        .w(12.0)
                        .shrink()
                        .pt(8.0)
                        .justify_center()
                        .child(
                            el().key(format!("{prefix}-line-dot-shape-{index}"))
                                .size(6.0, 6.0)
                                .radius(3.0)
                                .fill(dot_color),
                        ),
                )
                .child(
                    col()
                        .key(format!("{prefix}-line-body-{index}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(line.text.clone())
                                .key(format!("{prefix}-line-text-{index}"))
                                .font(theme::BODY)
                                .color(theme::text())
                                .w_full()
                                .wrap(),
                        )
                        .child(
                            text(format!("Sources: {}", line.refs.join(" · ")))
                                .key(format!("{prefix}-line-refs-{index}"))
                                .font(theme::SMALL)
                                .color(theme::muted())
                                .w_full()
                                .wrap(),
                        ),
                ),
        );
    }
    Some(
        col()
            .key(format!("{prefix}-group-{group_key}"))
            .w_full()
            .gap(6.0)
            .child(
                row()
                    .key(format!("{prefix}-group-{group_key}-head"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(title.to_string())
                            .key(format!("{prefix}-group-{group_key}-label"))
                            .font(theme::CAPTION)
                            .color(theme::muted())
                            .shrink(),
                    )
                    .child(
                        text(count.to_string())
                            .key(format!("{prefix}-group-{group_key}-count"))
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink(),
                    ),
            )
            .child(rows),
    )
}

fn digest_raw_inbox_notice(s: &State, bot: &str, prefix: &str) -> El {
    if s.digest_inbox_loading(bot) {
        return text("Checking raw items for suggested actions…")
            .key(format!("{prefix}-raw-loading"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .wrap();
    }
    let error = s.digest_inbox_error(bot).unwrap_or("").to_string();
    let retry_bot = bot.to_string();
    col()
        .key(format!("{prefix}-raw-notice"))
        .w_full()
        .gap(6.0)
        .child(
            text(format!("Raw items could not be loaded: {error}"))
                .key(format!("{prefix}-raw-error"))
                .font(theme::SMALL)
                .color(theme::warning())
                .w_full()
                .wrap(),
        )
        .child(home_card_quiet_button(
            &format!("{prefix}-raw-retry"),
            "Refresh raw items",
            move |s: &mut State| s.retry_digest_inbox(&retry_bot),
        ))
}

fn digest_suggestion_row(
    s: &State,
    bot: &str,
    prefix: &str,
    index: usize,
    suggestion: &crate::state::DigestSuggestion,
) -> El {
    use crate::state::DigestSuggestionKind;
    let key = format!("{prefix}-suggestion-{index}");
    let is_home = prefix == "home-digest";
    let inbox = s.bot_inbox.as_ref().filter(|(id, _)| id == bot)
        .and_then(|(_, result)| result.as_ref()).and_then(|result| result.as_ref().ok());
    let candidates: Vec<_> = if is_home {
        match &s.briefing {
            Some(Ok(briefing)) => briefing.completed.iter()
                .filter(|item| !inbox.is_some_and(|inbox| (item.dispatch.bot == bot
                    || s.acknowledged_results.contains(&(bot.to_string(), item.dispatch.id.clone())))
                    && !inbox.completions.iter().any(|row| row.dispatch.id == item.dispatch.id)))
                .map(|item| &item.dispatch)
                .chain(inbox.into_iter().flat_map(|inbox| inbox.completions.iter().map(|item| &item.dispatch))).collect(),
            _ => inbox.into_iter().flat_map(|inbox| inbox.completions.iter().map(|item| &item.dispatch)).collect(),
        }
    } else {
        inbox.into_iter().flat_map(|inbox| inbox.completions.iter().map(|item| &item.dispatch)).collect()
    };
    let result = candidates.into_iter().find(|dispatch| match &suggestion.target {
        crate::state::DigestSuggestionTarget::Dispatch(id) => &dispatch.id == id,
        crate::state::DigestSuggestionTarget::Pull(url) => dispatch.pull.as_ref().is_some_and(|pull| &pull.url == url),
        _ => false,
    });
    if let Some(dispatch) = result {
        let result_scope = if is_home { "home".to_string() } else { format!("bot-inbox:{bot}") };
        let identity = (result_scope.clone(), dispatch.id.clone());
        let press_identity = identity.clone();
        let key_identity = identity;
        let item_key = format!("{}-completion-{}", if is_home { "home-result" } else { "bot-inbox" }, dispatch.id);
        let key_item = item_key.clone();
        let scroll = if is_home { "mission-home-scroll" } else { "bot-inbox-scroll" };
        return row().key(key).w_full().px(12.0).py(10.0).gap(8.0)
            .role("button").label(format!("View result: {}", suggestion.title))
            .focusable(true).tab_always(true).focus_ring(1.0, 2.0, theme::accent())
            .on_press_tx(move |s: &mut State, tx| {
                s.results_show_all.insert(press_identity.0.clone());
                s.result_expanded.insert(press_identity.clone());
                tx.scroll_into_view_in(scroll, item_key.clone());
            })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, tx| {
                if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(value) if value == " ") {
                    s.results_show_all.insert(key_identity.0.clone());
                    s.result_expanded.insert(key_identity.clone());
                    tx.scroll_into_view_in(scroll, key_item.clone());
                    true
                } else { false }
            })
            .child(text(suggestion.title.clone()).font(theme::SMALL).color(theme::text())
                .grow(1.0).min_w(0.0).wrap())
            .child(text("View result").font(theme::SMALL).color(theme::link()).shrink());
    }
    if let crate::state::DigestSuggestionTarget::Ask(id) = &suggestion.target
        && s.digest_ask(bot, id).is_some()
    {
        let target = (bot.to_string(), id.clone());
        let press_target = target.clone();
        let key_target = target.clone();
        let is_home = prefix == "home-digest";
        let scope = if is_home { "mission-home-scroll" } else { "bot-inbox-scroll" };
        let item_key = format!("home-inbox-item-{id}");
        let key_item = item_key.clone();
        return row().key(key).w_full().px(12.0).py(10.0).gap(8.0)
            .role("button").label(format!("View decision: {}", suggestion.title))
            .focusable(true).tab_always(true).focus_ring(1.0, 2.0, theme::accent())
            .on_press_tx(move |s: &mut State, tx| {
                if is_home {
                    s.home_decision = Some(press_target.clone());
                } else {
                    s.bot_inbox_expanded.insert(press_target.0.clone(), Some(press_target.1.clone()));
                }
                tx.scroll_into_view_in(scope, item_key.clone());
            })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    if is_home {
                        s.home_decision = Some(key_target.clone());
                    } else {
                        s.bot_inbox_expanded.insert(key_target.0.clone(), Some(key_target.1.clone()));
                    }
                    tx.scroll_into_view_in(scope, key_item.clone());
                    true
                } else { false }
            })
            .child(text(suggestion.title.clone()).font(theme::SMALL).color(theme::text())
                .grow(1.0).min_w(0.0).wrap())
            .child(text("View decision").font(theme::SMALL).color(theme::link()).shrink());
    }
    let dot_color = match suggestion.kind {
        DigestSuggestionKind::AnswerAsk
        | DigestSuggestionKind::DeclineAsk
        | DigestSuggestionKind::AckCompletion => theme::warning(),
        DigestSuggestionKind::ReadResult
        | DigestSuggestionKind::CheckPull
        | DigestSuggestionKind::OpenThread => theme::info(),
    };
    let mut row_el = row()
        .key(key.clone())
        .w_full()
        .gap(10.0)
        .items_start()
        .px(12.0)
        .py(10.0);
    if index > 0 {
        row_el = row_el.border_sides([0.5, 0.0, 0.0, 0.0], theme::line());
    }
    let mut content = col()
        .key(format!("{key}-content"))
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(suggestion.title.clone())
                .key(format!("{key}-title"))
                .font(theme::LABEL_STRONG)
                .color(theme::text())
                .w_full()
                .wrap(),
        );
    if let Some(detail) = &suggestion.detail
        && !detail.trim().is_empty()
    {
        content = content.child(
            text(detail.clone())
                .key(format!("{key}-detail"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    content = content.child(
        text(format!("Sources: {}", suggestion.refs.join(" · ")))
            .key(format!("{key}-refs"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .wrap(),
    );
    content = content.child(digest_suggestion_actions(s, bot, &key, suggestion));
    row_el
        .child(
            row()
                .key(format!("{key}-gutter"))
                .w(12.0)
                .shrink()
                .pt(8.0)
                .justify_center()
                .child(
                    el().key(format!("{key}-dot"))
                        .size(6.0, 6.0)
                        .radius(3.0)
                        .fill(dot_color),
                ),
        )
        .child(content)
}

fn digest_suggestion_unavailable(key: &str) -> El {
    text("This item is not in the current raw view.")
        .key(format!("{key}-unavailable"))
        .font(theme::SMALL)
        .color(theme::muted())
        .w_full()
        .wrap()
}

fn digest_suggestion_missing(s: &State, bot: &str, key: &str) -> El {
    if s.digest_inbox_loading(bot) {
        return text("Checking fresh raw details…")
            .key(format!("{key}-loading"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .wrap();
    }
    if let Some(error) = s.digest_inbox_error(bot) {
        return text(format!("Raw items unavailable: {error}"))
            .key(format!("{key}-unavailable"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .wrap();
    }
    digest_suggestion_unavailable(key)
}

fn digest_suggestion_actions(
    s: &State,
    bot: &str,
    key: &str,
    suggestion: &crate::state::DigestSuggestion,
) -> El {
    use crate::state::{DigestSuggestionKind, DigestSuggestionTarget};
    match suggestion.kind {
        DigestSuggestionKind::AnswerAsk => {
            let DigestSuggestionTarget::Ask(id) = &suggestion.target else {
                return digest_suggestion_missing(s, bot, key);
            };
            let Some(ask) = s.digest_ask(bot, id) else {
                return digest_suggestion_missing(s, bot, key);
            };
            if s.pending_ask_answers.contains(id) {
                return text("Sending decision…")
                    .key(format!("{key}-pending"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap();
            }
            if ask.options.is_empty() {
                return text("Answer in the ask card below.")
                    .key(format!("{key}-freeform"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap();
            }
            let mut options = row()
                .key(format!("{key}-options"))
                .w_full()
                .gap(8.0)
                .flex_wrap()
                .items_center();
            for (index, option) in ask.options.iter().enumerate() {
                let ask_id = id.clone();
                let answer = option.clone();
                options = options.child(home_card_button(
                    &format!("{key}-opt-{index}"),
                    option,
                    index == 0,
                    move |s: &mut State| s.answer_ask(&ask_id, &answer),
                ));
            }
            options
        }
        DigestSuggestionKind::DeclineAsk => {
            let DigestSuggestionTarget::Ask(id) = &suggestion.target else {
                return digest_suggestion_missing(s, bot, key);
            };
            if s.digest_ask(bot, id).is_none() {
                return digest_suggestion_missing(s, bot, key);
            }
            if s.pending_ask_answers.contains(id) {
                return text("Sending decision…")
                    .key(format!("{key}-pending"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap();
            }
            let ask_id = id.clone();
            home_card_quiet_button(&format!("{key}-decline"), "Decline", move |s: &mut State| {
                s.answer_ask(&ask_id, "Decline")
            })
        }
        DigestSuggestionKind::AckCompletion => {
            let DigestSuggestionTarget::Dispatch(id) = &suggestion.target else {
                return digest_suggestion_missing(s, bot, key);
            };
            let Some(revision) = s.digest_completion_revision(bot, id) else {
                return digest_suggestion_missing(s, bot, key);
            };
            let pending_key = (bot.to_string(), id.clone(), revision);
            if s.pending_completions.contains(&pending_key) {
                return text("Acknowledging…")
                    .key(format!("{key}-pending"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap();
            }
            if let Some(error) = s.completion_errors.get(&pending_key) {
                let retry_bot = bot.to_string();
                return col()
                    .key(format!("{key}-ack-error-wrap"))
                    .w_full()
                    .gap(4.0)
                    .child(
                        text(error.clone())
                            .key(format!("{key}-ack-error"))
                            .font(theme::SMALL)
                            .color(theme::danger())
                            .w_full()
                            .wrap(),
                    )
                    .child(home_card_quiet_button(
                        &format!("{key}-ack-refresh"),
                        "Refresh completions",
                        move |s: &mut State| s.retry_digest_inbox(&retry_bot),
                    ));
            }
            let bot = bot.to_string();
            let dispatch = id.clone();
            home_card_quiet_button(
                &format!("{key}-ack"),
                "Acknowledge",
                move |s: &mut State| s.acknowledge_completion(&bot, &dispatch, revision),
            )
        }
        DigestSuggestionKind::ReadResult => {
            let DigestSuggestionTarget::Dispatch(id) = &suggestion.target else {
                return digest_suggestion_missing(s, bot, key);
            };
            let Some(dispatch) = s.digest_dispatch(id) else {
                return digest_suggestion_missing(s, bot, key);
            };
            if dispatch.result.is_none() {
                return digest_suggestion_unavailable(key);
            }
            let dispatch = id.clone();
            home_card_quiet_button(
                &format!("{key}-evidence"),
                "View evidence",
                move |s: &mut State| {
                    s.open_dispatch_evidence(&dispatch);
                },
            )
        }
        DigestSuggestionKind::CheckPull => {
            let DigestSuggestionTarget::Pull(url) = &suggestion.target else {
                return digest_suggestion_missing(s, bot, key);
            };
            if !s.digest_pull_recorded(url) {
                return digest_suggestion_missing(s, bot, key);
            }
            let url = url.clone();
            home_card_quiet_button(
                &format!("{key}-pull"),
                "Open pull request",
                move |s: &mut State| s.open_pull(&url),
            )
        }
        DigestSuggestionKind::OpenThread => {
            let DigestSuggestionTarget::Thread(thread) = &suggestion.target else {
                return digest_suggestion_unavailable(key);
            };
            if !s.digest_thread_belongs(bot, thread) {
                return digest_suggestion_unavailable(key);
            }
            let thread = thread.clone();
            home_card_quiet_button(
                &format!("{key}-thread"),
                "Open conversation",
                move |s: &mut State| s.open_thread(&thread),
            )
        }
    }
}

fn results_toggle(scope: &str, all: bool) -> El {
    let scope = scope.to_string();
    home_card_quiet_button("results-view-all", if all { "Show fewer" } else { "View all" }, move |s: &mut State| {
        if all { s.results_show_all.remove(&scope); } else { s.results_show_all.insert(scope.clone()); }
    })
}

fn completion_row(
    s: &State,
    scope: &str,
    prefix: &str,
    dispatch: &crate::state::ConversationDispatch,
    title: &str,
    evidence: &[crate::state::BriefingEvidence],
    ack: Option<(&str, u64)>,
) -> El {
    let identity = (scope.to_string(), dispatch.id.clone());
    let expanded = s.result_expanded.contains(&identity);
    let press = identity.clone();
    let keyboard = identity.clone();
    let title = if title.trim().is_empty() { "Completed dispatch" } else { title };
    let bot = s.bot(&dispatch.bot).map(|bot| bot.name.clone()).unwrap_or_else(|| "Bot unavailable".to_string());
    let meta = if dispatch.project.is_empty() { bot } else { format!("{bot} · {}", s.project_name(&dispatch.project)) };
    let key = format!("{prefix}-completion-{}", dispatch.id);
    let mut body = col().key(key.clone()).w_full()
        .child(row().key(format!("{key}-toggle")).w_full().px(16.0).pt(12.0).gap(8.0)
            .role("button").label(format!("{} result: {title}", if expanded { "Collapse" } else { "Expand" }))
            .focusable(true).tab_always(true).focus_ring(1.0, 2.0, theme::accent())
            .on_press(move |s: &mut State| {
                if !s.result_expanded.remove(&press) { s.result_expanded.insert(press.clone()); }
            })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(value) if value == " ") {
                    if !s.result_expanded.remove(&keyboard) { s.result_expanded.insert(keyboard.clone()); }
                    true
                } else { false }
            })
            .child(text(title.to_string()).font(theme::LABEL_STRONG).color(theme::text()).grow(1.0).min_w(0.0).wrap())
            .child(text(if expanded { "⌃" } else { "›" }).font(theme::SMALL).color(theme::muted()).shrink()))
        .child(text(meta).font(theme::SMALL).color(theme::muted()).w_full().px(16.0).wrap());
    if !dispatch.state.is_empty() && dispatch.state != "completed" && dispatch.state != "settled" {
        body = body.child(text(format!("Dispatch: {}", dispatch.state))
            .font(theme::SMALL).color(theme::danger()).w_full().px(16.0).wrap());
    }
    if let Some(pull) = &dispatch.pull {
        let check = match s.home_pull(&pull.url) {
            Some(status) if status.checks_error.is_some() || status.overview_error.is_some() => "Checks unavailable",
            Some(status) if status.checks.is_some() => match status.checks.as_ref().unwrap().verdict {
                PullVerdict::Passing => "Checks passed",
                PullVerdict::Failing => "Checks failed",
                PullVerdict::Pending => "Checks pending",
                PullVerdict::None => "No checks reported",
            },
            Some(status) if status.loading => "Checking checks…",
            _ => "Checks unknown",
        };
        let ink = s.home_pull(&pull.url).and_then(|status| status.checks.as_ref())
            .map(|checks| pull_verdict_ink(checks.verdict)).unwrap_or_else(theme::muted);
        body = body.child(text(format!("Recorded draft #{} · {check}", pull.number))
            .font(theme::SMALL).color(ink).w_full().px(16.0).wrap());
    } else {
        body = body.child(text("No draft recorded").font(theme::SMALL).color(theme::muted()).px(16.0));
    }
    if expanded {
        let summary = dispatch.result.as_ref().map(|result| result.summary.as_str()).unwrap_or("No typed result recorded.");
        body = body.child(text(summary.to_string()).font(theme::SMALL).color(theme::text()).w_full().px(16.0).wrap());
        body = body.child(text(format!("Dispatch ID: {}", dispatch.id)).font(theme::SMALL).color(theme::muted()).w_full().px(16.0).wrap());
        if let Some(reason) = &dispatch.reason {
            body = body.child(text(reason.clone()).font(theme::SMALL).color(theme::danger()).w_full().px(16.0).wrap());
        }
        if let Some(error) = dispatch.pull.as_ref().and_then(|pull| s.home_pull(&pull.url)).and_then(|status| status.checks_error.as_ref()) {
            body = body.child(text(error.clone()).font(theme::SMALL).color(theme::danger()).w_full().px(16.0).wrap());
        }
        for item in evidence {
            body = body.child(text(format!("Evidence: {} · {}", item.label, if item.available { "available" } else { "unavailable" }))
                .font(theme::SMALL).color(theme::muted()).w_full().px(16.0).wrap());
        }
        let mut actions = row().w_full().px(6.0).gap(4.0).flex_wrap();
        if dispatch.result.is_some() {
            let id = dispatch.id.clone();
            actions = actions.child(home_card_quiet_button(&format!("{prefix}-evidence-{}", dispatch.id), "View evidence", move |s: &mut State| { s.open_dispatch_evidence(&id); }));
        }
        if let Some(pull) = &dispatch.pull {
            let url = pull.url.clone();
            actions = actions.child(home_card_quiet_button(&format!("{prefix}-pull-{}", dispatch.id), &format!("Recorded draft #{}", pull.number), move |s: &mut State| s.open_pull(&url)));
        }
        if let Some(thread) = dispatch.thread.as_ref().filter(|thread| s.captain_of(thread).is_some()).cloned() {
            actions = actions.child(home_card_quiet_button(&format!("{prefix}-open-{}", dispatch.id), "Open conversation", move |s: &mut State| s.open_thread(&thread)));
        }
        if let Some((bot, revision)) = ack {
            let pending = (bot.to_string(), dispatch.id.clone(), revision);
            if s.pending_completions.contains(&pending) {
                actions = actions.child(text("Acknowledging…").font(theme::SMALL).color(theme::muted()));
            } else {
                let bot = bot.to_string();
                let id = dispatch.id.clone();
                actions = actions.child(home_card_quiet_button(&format!("{prefix}-ack-{}", dispatch.id), "Acknowledge", move |s: &mut State| s.acknowledge_completion(&bot, &id, revision)));
            }
            body = body.child(text("Acknowledging clears this item; it does not apply changes or resolve questions.")
                .font(theme::SMALL).color(theme::muted()).w_full().px(16.0).wrap());
            if let Some(error) = s.completion_errors.get(&pending) {
                body = body.child(text(error.clone()).key(format!("{prefix}-ack-error-{}", dispatch.id))
                    .font(theme::SMALL).color(theme::danger()).w_full().px(16.0).wrap());
            }
        }
        body = body.child(actions);
    }
    body.pb(12.0).border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
}

fn home_briefing(s: &State) -> El {
    let mut body = col().key("home-briefing").w_full().gap(10.0);
    let empty = crate::state::GroundedBriefing { generated_at: String::new(), active: Vec::new(), completed: Vec::new() };
    let briefing = match &s.briefing {
        None => {
            body = body.child(text("Loading work update…").key("briefing-loading").font(theme::SMALL).color(theme::muted()));
            &empty
        }
        Some(Err(error)) => {
            body = body.child(text(error.clone()).key("briefing-error").font(theme::SMALL).color(theme::danger()).w_full().wrap());
            &empty
        }
        Some(Ok(briefing)) => briefing,
    };
    if !briefing.generated_at.is_empty() {
        body = body.child(text(format!("Snapshot: {}", briefing.generated_at))
            .key("briefing-time").font(theme::SMALL).color(theme::muted()).w_full().wrap());
    }
    for dispatch in &briefing.active {
        let label = if dispatch.state == "queued" { "Queued" } else { "Running" };
        let mut card = home_card_shell(&format!("briefing-active-{}", dispatch.id))
            .child(col().w_full().px(16.0).py(14.0).gap(6.0)
                .child(text(label).font(theme::SMALL).color(theme::muted()))
                .child(text(dispatch.assignment.clone()).font(theme::HEADING).color(theme::text()).w_full().wrap()));
        if let Some(thread) = dispatch.thread.as_ref().filter(|thread| s.captain_of(thread).is_some()).cloned() {
            card = card.child(home_card_quiet_button(&format!("briefing-open-{}", dispatch.id), "Open conversation", move |s: &mut State| s.open_thread(&thread)));
        }
        body = body.child(card);
    }
    let root = home_root_bot_id(s);
    let inbox = s.bot_inbox.as_ref().filter(|(bot, _)| bot == &root)
        .and_then(|(_, result)| result.as_ref()).and_then(|result| result.as_ref().ok());
    let mut entries = Vec::new();
    if let Some(inbox) = inbox {
        for item in &inbox.completions {
            let title = briefing.completed.iter().find(|row| row.dispatch.id == item.dispatch.id)
                .and_then(|row| row.issue_title.as_deref()).unwrap_or(&item.dispatch.assignment);
            entries.push((&item.dispatch, title, item.evidence.as_slice(), Some((root.as_str(), item.revision))));
        }
    }
    for item in &briefing.completed {
        if inbox.is_some_and(|inbox| inbox.completions.iter().any(|row| row.dispatch.id == item.dispatch.id))
            || (inbox.is_some() && (item.dispatch.bot == root
                || s.acknowledged_results.contains(&(root.clone(), item.dispatch.id.clone())))) {
            continue;
        }
        entries.push((&item.dispatch, item.issue_title.as_deref().unwrap_or(&item.dispatch.assignment), item.evidence.as_slice(), None));
    }
    let completed = s.completed_issues();
    let issues: Vec<_> = completed.iter().filter(|issue| !entries.iter().any(|(dispatch, _, _, _)|
        dispatch.issue.as_deref() == Some(issue.id.as_str())
            && s.project_name(&dispatch.project) == issue.project)).collect();
    let total = entries.len() + issues.len();
    if total > 0 {
        let scope = "home";
        let all = s.results_show_all.contains(scope);
        let mut card = home_card_shell("home-results-card");
        for (dispatch, title, evidence, ack) in entries.iter().take(if all { usize::MAX } else { 3 }) {
            card = card.child(completion_row(s, scope, "home-result", dispatch, title, evidence, *ack));
        }
        for issue in issues.iter().take(if all { usize::MAX } else { 3usize.saturating_sub(entries.len()) }) {
            card = card.child(completed_issue_compact(s, issue));
        }
        if total > 3 { card = card.child(results_toggle(scope, all)); }
        body = body.child(card);
    }
    let history: Vec<_> = briefing.completed.iter().filter(|item| inbox.is_some_and(|inbox|
        (item.dispatch.bot == root || s.acknowledged_results.contains(&(root.clone(), item.dispatch.id.clone())))
            && !inbox.completions.iter().any(|row| row.dispatch.id == item.dispatch.id))).collect();
    if !history.is_empty() {
        body = body.child(home_card_quiet_button("result-history-toggle", if s.result_history_open { "Hide result history" } else { "Result history" }, |s: &mut State| s.result_history_open = !s.result_history_open));
        if s.result_history_open {
            let mut card = home_card_shell("result-history");
            for item in history {
                card = card.child(completion_row(s, "home-history", "home-history", &item.dispatch,
                    item.issue_title.as_deref().unwrap_or(&item.dispatch.assignment), &item.evidence, None));
            }
            body = body.child(card);
        }
    }
    if matches!(&s.briefing, Some(Ok(_))) && briefing.active.is_empty() && briefing.completed.is_empty() && total == 0 {
        body = body.child(text("No active or settled dispatches in this snapshot.")
            .key("briefing-empty").font(theme::SMALL).color(theme::muted()).w_full().wrap());
    }
    body
}

fn home_section(key: &str, caption: &str, action: Option<El>, body: El) -> El {
    let mut head = row()
        .key(format!("home-caption-{key}-row"))
        .w_full()
        .gap(8.0)
        .center_y();
    head = head.child(
        text(caption.to_string())
            .key(format!("home-caption-{key}"))
            .font(theme::CAPTION)
            .color(theme::muted())
            .shrink(),
    );
    if let Some(action) = action {
        head = head
            .child(el().grow(1.0).min_w(0.0))
            .child(action);
    }
    col()
        .key(format!("home-section-{key}"))
        .w_full()
        .pt(24.0)
        .gap(12.0)
        .child(head)
        .child(body)
}

/// The quiet expand control beside Landing's caption: opens the full-width global pull
/// request list, the same way the issues pane's expand opens its full page.
fn home_pulls_expand() -> El {
    row()
        .key("home-pulls-expand")
        .shrink()
        .size(26.0, 26.0)
        .justify_center()
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label("Open all pull requests")
        .help("Open all pull requests")
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| s.open_pulls(None))
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.open_pulls(None);
                true
            } else {
                false
            }
        })
        .child(issues_expand_glyph(false).key("home-pulls-expand-glyph"))
}

fn home_root_name(s: &State) -> String {
    let root = s.snapshot.home.root_bot.as_str();
    s.snapshot
        .bots
        .iter()
        .find(|bot| bot.id == root || (root.is_empty() && bot.kind == crate::state::BotKind::Root))
        .map(|bot| bot.name.clone())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            s.snapshot
                .captains
                .iter()
                .find(|captain| s.is_root(&captain.id))
                .map(|captain| captain.name.clone())
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_else(|| "monkey".to_string())
}

fn home_lead(s: &State) -> El {
    let name = home_root_name(s);
    let catch_up = s.snapshot.home.root_catch_up.trim();
    let subtitle = if catch_up.is_empty() {
        "Your space to review what needs you.".to_string()
    } else {
        catch_up.to_string()
    };
    let words = col().key("home-lead-words").grow(1.0).min_w(0.0).max_w(theme::MEASURE).gap(2.0)
        .child(text(name).key("home-title").font(theme::TITLE).color(theme::text()).w_full().wrap())
        .child(text(subtitle)
            .key("home-welcome")
            .font(theme::LEAD)
            .color(theme::muted())
            .w_full()
            .wrap());
    row()
        .key("home-lead")
        .w_full()
        .gap(16.0)
        .items_start()
        .child(crate::mark::compact(44.0, crate::mark::Surface::Ground).key("home-welcome-mark"))
        .child(words)
}

fn home_inbox(s: &State) -> El {
    let mut rows = col()
        .key("home-inbox-list")
        .w_full()
        .gap(8.0)
        .growth(GrowthSpec::default());
    let root = home_root_bot_id(s);
    let inbox = s.bot_inbox.as_ref().filter(|(bot, _)| bot == &root)
        .and_then(|(_, result)| result.as_ref()).and_then(|result| result.as_ref().ok());
    let mut count = 0;
    if let Some(inbox) = inbox {
        let actionable = inbox.asks.iter().filter(|item| item.actionable
            && matches!(item.ask.resolution, crate::state::AskResolution::Open));
        for item in actionable {
            let identity = (item.bot.clone(), item.ask.id.clone());
            if s.cleared_home_asks.contains(&item.ask.id) {
                rows = rows.child(home_inbox_row(&item.ask.id, el().h(0.0)));
                continue;
            }
            count += 1;
            let ask = s.snapshot.asks.iter().find(|ask| ask.id == item.ask.id
                && home_ask_bot_id(s, ask) == item.bot).unwrap_or(&item.ask);
            if s.home_decision.as_ref() == Some(&identity) {
                let card = match &ask.proposal {
                    Some(proposal) => home_proposal_card(s, ask, proposal),
                    None => match s.snapshot.home.proposals.iter().find(|proposal| proposal.ask == ask.id) {
                        Some(proposal) => home_proposal_only_card(s, proposal),
                        None => home_ask_card(s, ask),
                    },
                };
                rows = rows.child(home_inbox_row(&ask.id, card));
            } else {
                rows = rows.child(home_inbox_row(&ask.id, home_decision_row(&identity, &ask.question)));
            }
        }
        let parent: Vec<_> = inbox.asks.iter().filter(|item| !item.actionable
            && matches!(item.ask.resolution, crate::state::AskResolution::Open)
            && !s.cleared_home_asks.contains(&item.ask.id)).collect();
        if !parent.is_empty() {
            let mut group = col().key("home-with-bots").w_full().gap(8.0)
                .child(text(format!("With your bots · {}", parent.len()))
                    .font(theme::SMALL).color(theme::muted()));
            for item in parent {
                group = group.child(text(item.ask.question.clone())
                    .key(format!("home-parent-{}-{}", item.bot, item.ask.id))
                    .font(theme::SMALL).color(theme::text()).w_full().wrap());
            }
            rows = rows.child(group);
        }
    }
    let history: Vec<_> = s.asks_in_order().into_iter().filter(|ask|
        !matches!(ask.resolution, crate::state::AskResolution::Open)
            && !s.pending_ask_answers.contains(&ask.id)).collect();
    if !history.is_empty() {
        let label = if s.home_history_open { "Hide history" } else { "History" };
        rows = rows.child(home_card_quiet_button("home-history-toggle", label, |s: &mut State| {
            s.home_history_open = !s.home_history_open;
        }));
        if s.home_history_open {
            for ask in history {
                let card = match &ask.proposal {
                    Some(proposal) => home_proposal_card(s, ask, proposal),
                    None => home_ask_card(s, ask),
                };
                rows = rows.child(home_inbox_row(&ask.id, card));
            }
        }
    }
    if count == 0 {
        let label = if home_other_questions(s).is_some() {
            "No confirmed asks waiting."
        } else {
            "No asks waiting."
        };
        rows = rows.child(text(label)
            .key("home-inbox-empty").font(theme::SMALL).color(theme::muted()).w_full());
    }
    if let Some(error) = s.bot_inbox_refresh_errors.get(&root) {
        rows = rows.child(text(format!("Inbox refresh failed; showing the last reading: {error}"))
            .key("home-inbox-refresh-error").font(theme::SMALL)
            .color(theme::danger()).w_full().wrap());
    }
    rows
}

fn home_other_questions(s: &State) -> Option<El> {
    let root = home_root_bot_id(s);
    let inbox = s.bot_inbox.as_ref().filter(|(bot, _)| bot == &root)
        .and_then(|(_, result)| result.as_ref()).and_then(|result| result.as_ref().ok());
    let mut unknown = col().key("home-unknown-questions").w_full().gap(8.0);
    let mut count = 0;
    for ask in s.asks_in_order() {
        let bot = home_ask_bot_id(s, ask);
        if s.cleared_home_asks.contains(&ask.id)
            || !matches!(ask.resolution, crate::state::AskResolution::Open)
            || inbox.is_some_and(|inbox| inbox.asks.iter().any(|item|
                item.bot == bot && item.ask.id == ask.id))
        {
            continue;
        }
        count += 1;
        let thread = ask.thread.clone();
        unknown = unknown.child(col().key(format!("home-unverified-{}", ask.id)).w_full()
            .child(text(ask.question.clone()).font(theme::SMALL)
                .color(theme::text()).w_full().wrap())
            .children((!thread.is_empty()).then(|| home_card_quiet_button(
                &format!("home-unverified-open-{}", ask.id), "Open conversation",
                move |s: &mut State| s.open_thread(&thread),
            ))));
    }
    for proposal in &s.snapshot.home.proposals {
        if proposal.ask.is_empty() || s.cleared_home_asks.contains(&proposal.ask)
            || s.snapshot.asks.iter().any(|ask| ask.id == proposal.ask)
        {
            continue;
        }
        count += 1;
        unknown = unknown.child(text(proposal.name.clone())
            .key(format!("home-unverified-proposal-{}", proposal.ask))
            .font(theme::SMALL).color(theme::text()).w_full().wrap());
    }
    (count > 0).then(|| home_section("unknown", "Other questions · audience not available", None, unknown))
}

fn home_decision_row(identity: &(String, String), question: &str) -> El {
    let press = identity.clone();
    let key = identity.clone();
    row().key(format!("home-decision-{}-{}", identity.0, identity.1))
        .w_full().px(12.0).py(10.0).gap(8.0).center_y()
        .fill(theme::raised()).radius(theme::RADIUS_CONTROL)
        .role("button").label(format!("Expand decision: {question}"))
        .focusable(true).tab_always(true).focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.home_decision = Some(press.clone()))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.home_decision = Some(key.clone());
                true
            } else { false }
        })
        .child(text(question.to_string()).font(theme::SMALL).color(theme::text())
            .grow(1.0).min_w(0.0).wrap())
        .child(text("Expand").font(theme::SMALL).color(theme::muted()).shrink())
}

/// One Home inbox row in the growth stack: a decided card folds on the snap spring while the
/// cards and bands below glide with it, rather than jumping to the settled height in one frame.
fn home_inbox_row(id: &str, card: El) -> El {
    col()
        .key(format!("home-inbox-item-{id}"))
        .w_full()
        .fold_glide(theme::SPRING_BASE)
        .fold_feather(FOLD_FEATHER)
        .child(card)
}

fn home_ask_error(key: &str, error: &str) -> El {
    row()
        .key(format!("{key}-row"))
        .w_full()
        .gap(12.0)
        .items_start()
        .child(
            text(error.to_string())
                .key(format!("{key}-error"))
                .font(theme::SMALL)
                .color(theme::danger())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(
            row()
                .key(format!("{key}-dismiss"))
                .shrink()
                .role("button")
                .label("Dismiss")
                .focusable(true)
                .tab_always(true)
                .focus_ring(1.0, 2.0, theme::accent())
                .on_press(|s: &mut State| s.dismiss_error())
                .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.dismiss_error();
                        true
                    } else {
                        false
                    }
                })
                .child(text("Dismiss").font(theme::SMALL).color(theme::muted()).py(2.0).px(4.0)),
        )
}

fn home_root_bot_id(s: &State) -> String {
    s.snapshot
        .bots
        .iter()
        .find(|bot| bot.kind == crate::state::BotKind::Root)
        .map(|bot| bot.id.clone())
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            (!s.snapshot.home.root_bot.trim().is_empty()).then(|| s.snapshot.home.root_bot.clone())
        })
        .or_else(|| {
            s.snapshot
                .captains
                .iter()
                .find(|captain| s.is_root(&captain.id))
                .map(|captain| captain.id.clone())
        })
        .unwrap_or_else(|| "monkey".to_string())
}

fn home_bot_name(s: &State, id: &str) -> String {
    s.snapshot
        .bots
        .iter()
        .find(|bot| bot.id == id)
        .map(|bot| bot.name.clone())
        .or_else(|| {
            s.snapshot
                .captains
                .iter()
                .find(|captain| captain.id == id)
                .map(|captain| captain.name.clone())
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| {
            if id.trim().is_empty() {
                home_root_name(s)
            } else {
                id.to_string()
            }
        })
}

fn home_ask_bot_id(s: &State, ask: &AskView) -> String {
    if ask.captain.trim().is_empty() {
        home_root_bot_id(s)
    } else {
        ask.captain.clone()
    }
}

/// The who/when header of a card: the bot's own portrait, its name, and the ask's
/// clock reading at the right edge. Muted ink: the header says whose ask it is, the body says
/// what the ask is.
fn home_card_header(s: &State, base: &str, bot_id: &str, at: &str, at_full: Option<&str>) -> El {
    let mut head = row()
        .key(format!("{base}-head"))
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(10.0)
        .gap(8.0)
        .center_y()
        .child(bot_avatar(s, bot_id, 20.0).key(format!("{base}-sigil")))
        .child(
            text(home_bot_name(s, bot_id))
                .key(format!("{base}-bot"))
                .font(theme::LABEL)
                .color(theme::muted())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if !at.trim().is_empty() {
        let mut time = text(at.trim().to_string())
            .key(format!("{base}-time"))
            .font(theme::SMALL)
            .color(theme::muted())
            .shrink();
        if let Some(full) = at_full {
            time = time.label(full.to_string()).help(full.to_string());
        }
        head = head.child(time);
    }
    head
}

/// A card's body on the ground, bounded by the card outline and the card elevation.
fn home_card_shell(key: &str) -> El {
    let [ring, drop] = theme::card_shadow();
    col()
        .key(key.to_string())
        .w_full()
        .fill(theme::ground())
        .border(1.0, theme::border())
        .radius(theme::RADIUS_CARD)
        .box_shadow(ring)
        .box_shadow(drop)
}

fn home_card_footer(base: &str) -> El {
    col()
        .key(format!("{base}-footer"))
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
        .px(16.0)
        .pt(12.0)
        .pb(14.0)
        .gap(8.0)
}

fn home_card_error(key: &str, error: &str) -> El {
    col()
        .key(format!("{key}-section"))
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
        .px(16.0)
        .pt(10.0)
        .pb(12.0)
        .child(home_ask_error(key, error))
}

/// A card's option: the first option (or Accept) is the one accent-filled primary action with
/// a white label; the rest sit on the raised step with text ink. Both are real buttons,
/// keyboard-reachable with an accent focus ring.
fn home_card_button(
    key: &str,
    label: &str,
    primary: bool,
    action: impl Fn(&mut State) + Clone + 'static,
) -> El {
    let press = action.clone();
    let keys = action;
    let mut control = row()
        .key(key.to_string())
        .shrink()
        .max_w(520.0)
        .min_h(30.0)
        .px(if primary { 14.0 } else { 12.0 })
        .py(5.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .motion(theme::SPRING_FAST)
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else {
                false
            }
        });
    control = if primary {
        control
            .fill(theme::accent())
            .hover_brightness(1.06)
            .press_brightness(0.94)
    } else {
        control
            .fill(theme::raised())
            .hover_brightness(1.12)
            .press_brightness(0.92)
    };
    control.child(
        text(label.to_string())
            .key(format!("{key}-label"))
            .font(theme::LABEL)
            .color(if primary { theme::on_accent() } else { theme::text() })
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
    )
}

/// A quiet secondary action: muted words, no surface, hover and focus visible.
fn home_card_quiet_button(
    key: &str,
    label: &str,
    action: impl Fn(&mut State) + Clone + 'static,
) -> El {
    let press = action.clone();
    let keys = action;
    row()
        .key(key.to_string())
        .shrink()
        .min_h(30.0)
        .px(10.0)
        .py(5.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .tab_always(true)
        .hover_fill(theme::hover())
        .focus_ring(1.0, 2.0, theme::accent())
        .motion(theme::SPRING_FAST)
        .on_press(move |s: &mut State| press(s))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                keys(s);
                true
            } else {
                false
            }
        })
        .child(
            text(label.to_string())
                .key(format!("{key}-label"))
                .font(theme::LABEL)
                .color(theme::muted()),
        )
}

/// A proposal's charter and citations, shared by the ask-carried card and the proposal-only
/// fallback. The first three citations stay in the open; the rest wait behind one quiet count.
fn home_proposal_details(
    s: &State,
    proposal: &crate::state::ProposalView,
    base: &str,
    open: bool,
    mut body: El,
) -> El {
    if !open {
        return body;
    }
    if !proposal.charter.trim().is_empty() {
        body = body.child(
            text(proposal.charter.clone())
                .key(format!("{base}-charter"))
                .font(theme::BODY)
                .color(theme::muted())
                .pt(2.0)
                .w_full()
                .max_w(theme::MEASURE)
                .wrap(),
        );
    }
    let more_key = format!("{base}-more");
    let expanded = s.tool_expanded(&more_key);
    let folded = if expanded {
        proposal.evidence.len()
    } else {
        proposal.evidence.len().min(theme::EVIDENCE_FOLD)
    };
    if folded > 0 {
        let mut rows = col().key(format!("{base}-evidence")).w_full().gap(3.0).pt(8.0);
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
        body = body.child(rows);
    }
    body
}

/// One ordinary ask as a Home card: who/when header, the ask and its detail, then a footer of
/// option buttons or, for a free-text ask, an inline field and its Answer button. Decided asks
/// collapse to their muted title and record, with no controls left to press.
fn home_ask_card(s: &State, ask: &AskView) -> El {
    let open = ask.resolution == crate::state::AskResolution::Open
        && !s.pending_ask_answers.contains(&ask.id);
    let base = format!("ask-{}", ask.id);
    let bot_id = home_ask_bot_id(s, ask);
    let mut card = home_card_shell(&base)
        .child(home_card_header(s, &base, &bot_id, &ask.opened_at, None));
    let mut body = col()
        .key(format!("{base}-body"))
        .w_full()
        .px(16.0)
        .pb(14.0)
        .gap(4.0)
        .child(
            text(ask.question.clone())
                .key(format!("{base}-question"))
                .font(theme::HEADING)
                .color(if open { theme::text() } else { theme::muted() })
                .w_full()
                .max_w(theme::MEASURE)
                .wrap(),
        );
    if open {
        if let Some(detail) = &ask.detail {
            body = body.child(
                text(detail.clone())
                    .key(format!("{base}-detail"))
                    .font(theme::CODE)
                    .color(theme::muted())
                    .w_full()
                    .max_w(theme::MEASURE)
                    .wrap(),
            );
        }
        if s.snapshot
            .home
            .suggestions
            .iter()
            .any(|suggestion| suggestion.ask == ask.id && suggestion.kind == "failing_check")
        {
            body = body.child(
                text("From the last recorded poll.")
                    .key(format!("{base}-poll-note"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            );
        }
    }
    if s.pending_ask_answers.contains(&ask.id) {
        body = body.child(text("Sending decision…")
            .key(format!("{base}-pending"))
            .font(theme::SMALL)
            .color(theme::muted())
            .pt(4.0)
            .w_full());
    } else if let Some(line) = ask.resolution_line() {
        let mut record = text(line.clone())
            .key(format!("{base}-resolution"))
            .font(theme::SMALL)
            .color(theme::muted())
            .pt(4.0)
            .w_full()
            .wrap();
        if let Some(full) = ask.decision_full() {
            record = record
                .label(format!("{line}, decided {full}"))
                .help(format!("Decided {full}"));
        }
        body = body.child(record);
    }
    card = card.child(body);
    if open {
        card = card.child(home_ask_footer(s, ask, &base));
    }
    if let Some(error) = s.ask_failures.get(&ask.id) {
        card = card.child(home_card_error(&format!("home-ask-{}", ask.id), error));
    }
    card
}

fn home_ask_footer(s: &State, ask: &AskView, base: &str) -> El {
    let mut footer = home_card_footer(base);
    if ask.options.is_empty() {
        let empty = rune::TextEdit::default();
        let draft = s.home_ask_drafts.get(&ask.id).unwrap_or(&empty);
        let edit_id = ask.id.clone();
        let submit_enter = ask.id.clone();
        let submit_press = ask.id.clone();
        let decline_id = ask.id.clone();
        footer = footer.child(
            text_input(draft, theme::BODY)
                .key(format!("{base}-answer"))
                .label_static("Answer this ask")
                .placeholder("Type an answer", theme::muted())
                .color(theme::text())
                .single_line()
                .w_full()
                .h(36.0)
                .px(10.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(theme::raised())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border_strong())
                .focus_border(theme::accent())
                .on_edit_opt(move |s: &mut State| Some(s.home_ask_draft_mut(&edit_id)))
                .on_submit(move |s: &mut State, _: &mut rune::Tx| {
                    s.submit_home_ask_answer(&submit_enter);
                }),
        );
        return footer.child(
            row()
                .key(format!("{base}-actions"))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(home_card_button(
                    &format!("{base}-submit"),
                    "Answer",
                    true,
                    move |s: &mut State| s.submit_home_ask_answer(&submit_press),
                ))
                .child(home_card_quiet_button(
                    &format!("{base}-decline"),
                    "Decline",
                    move |s: &mut State| s.answer_ask(&decline_id, "Decline"),
                )),
        );
    }
    let mut options = row()
        .key(format!("{base}-options"))
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .items_center();
    for (index, option) in ask.options.iter().enumerate() {
        let id = ask.id.clone();
        let answer = option.clone();
        options = options.child(home_card_button(
            &format!("{base}-opt-{index}"),
            option,
            index == 0,
            move |s: &mut State| s.answer_ask(&id, &answer),
        ));
    }
    let has_decline_option = ask
        .options
        .iter()
        .any(|option| option.eq_ignore_ascii_case("Deny") || option.eq_ignore_ascii_case("Decline"));
    if !has_decline_option {
        let decline_id = ask.id.clone();
        options = options.child(home_card_quiet_button(
            &format!("{base}-decline"),
            "Decline",
            move |s: &mut State| s.answer_ask(&decline_id, "Decline"),
        ));
    }
    footer.child(options)
}

/// A proposal ask as a Home card: its name is the card's title, its charter the body, its
/// citations the evidence, and Accept / Decline its footer options. Accept is the one accent
/// primary; deciding collapses the card to its muted title and one-line record.
fn home_proposal_card(
    s: &State,
    ask: &AskView,
    proposal: &crate::state::ProposalView,
) -> El {
    let open = ask.resolution == crate::state::AskResolution::Open
        && !s.pending_ask_answers.contains(&ask.id);
    let base = format!("proposal-{}", proposal.id);
    let bot_id = proposal
        .bot
        .clone()
        .filter(|bot| !bot.trim().is_empty())
        .unwrap_or_else(|| home_ask_bot_id(s, ask));
    let at = if proposal.created_at.trim().is_empty() {
        ask.opened_at.clone()
    } else {
        crate::attention::short_time(&proposal.created_at)
    };
    let at_full = crate::attention::full_time(&proposal.created_at);
    let mut card = home_card_shell(&base)
        .child(home_card_header(s, &base, &bot_id, &at, at_full.as_deref()));
    let body = col()
        .key(format!("{base}-body"))
        .w_full()
        .px(16.0)
        .pb(14.0)
        .gap(4.0)
        .child(
            text(proposal.name.clone())
                .key(format!("{base}-name"))
                .font(theme::HEADING)
                .color(if open { theme::text() } else { theme::muted() })
                .w_full()
                .wrap(),
        );
    let mut body = home_proposal_details(s, proposal, &base, open, body);
    if s.pending_ask_answers.contains(&ask.id) {
        body = body.child(text("Sending decision…")
            .key(format!("{base}-pending"))
            .font(theme::SMALL)
            .color(theme::muted())
            .pt(6.0)
            .w_full());
    } else if let Some(line) = ask.resolution_line() {
        let mut record = text(line.clone())
            .key(format!("{base}-record"))
            .font(theme::SMALL)
            .color(theme::muted())
            .pt(6.0)
            .w_full()
            .wrap();
        if let Some(full) = ask.decision_full() {
            record = record
                .label(format!("{line}, decided {full}"))
                .help(format!("Decided {full}"));
        }
        body = body.child(record);
    } else if !open {
        body = body.child(
            text(proposal.state.label().to_string())
                .key(format!("{base}-record"))
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(6.0)
                .w_full()
                .wrap(),
        );
    }
    card = card.child(body);
    if open {
        let accept_id = ask.id.clone();
        let decline_id = ask.id.clone();
        card = card.child(home_card_footer(&base).child(
            row()
                .key(format!("{base}-verbs"))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(home_card_button(
                    &format!("{base}-accept"),
                    "Accept",
                    true,
                    move |s: &mut State| s.answer_ask(&accept_id, "Accept"),
                ))
                .child(home_card_quiet_button(
                    &format!("{base}-decline"),
                    "Decline",
                    move |s: &mut State| s.answer_ask(&decline_id, "Decline"),
                )),
        ));
    }
    if let Some(error) = s.ask_failures.get(&ask.id) {
        card = card.child(home_card_error(&format!("home-ask-{}", ask.id), error));
    }
    card
}

/// A proposal the route listed apart from the asks: the root bot's proposal, in the same card
/// grammar. The proposal payload carries no time, so the header says who without inventing one.
fn home_proposal_only_card(s: &State, proposal: &crate::state::ProposalView) -> El {
    let open = proposal.state == crate::state::ProposalState::Open;
    let base = format!("proposal-{}", proposal.id);
    let bot_id = proposal
        .bot
        .clone()
        .filter(|bot| !bot.trim().is_empty())
        .unwrap_or_else(|| home_root_bot_id(s));
    let at = if proposal.created_at.trim().is_empty() {
        String::new()
    } else {
        crate::attention::short_time(&proposal.created_at)
    };
    let at_full = crate::attention::full_time(&proposal.created_at);
    let mut card = home_card_shell(&base)
        .child(home_card_header(s, &base, &bot_id, &at, at_full.as_deref()));
    let body = col()
        .key(format!("{base}-body"))
        .w_full()
        .px(16.0)
        .pb(14.0)
        .gap(4.0)
        .child(
            text(proposal.name.clone())
                .key(format!("{base}-name"))
                .font(theme::HEADING)
                .color(if open { theme::text() } else { theme::muted() })
                .w_full()
                .wrap(),
        );
    let mut body = home_proposal_details(s, proposal, &base, open, body);
    if !open {
        body = body.child(
            text(proposal.state.label().to_string())
                .key(format!("{base}-record"))
                .font(theme::SMALL)
                .color(theme::muted())
                .pt(6.0)
                .w_full()
                .wrap(),
        );
    }
    card = card.child(body);
    if open && !proposal.ask.is_empty() {
        let accept_id = proposal.ask.clone();
        let decline_id = proposal.ask.clone();
        card = card.child(home_card_footer(&base).child(
            row()
                .key(format!("{base}-verbs"))
                .w_full()
                .gap(8.0)
                .center_y()
                .child(home_card_button(
                    &format!("{base}-accept"),
                    "Accept",
                    true,
                    move |s: &mut State| s.answer_ask(&accept_id, "Accept"),
                ))
                .child(home_card_quiet_button(
                    &format!("{base}-decline"),
                    "Decline",
                    move |s: &mut State| s.answer_ask(&decline_id, "Decline"),
                )),
        ));
    }
    if let Some(error) = s.ask_failures.get(&proposal.ask) {
        card = card.child(home_card_error(&format!("home-ask-{}", proposal.ask), error));
    }
    card
}

fn home_landing_history(s: &State) -> El {
    let mut details = col().key("home-landing-history").w_full()
        .child(home_card_quiet_button("home-landing-history-toggle",
            if s.landing_history_open { "Hide completed issue history" } else { "Completed issue history" },
            |s: &mut State| s.landing_history_open = !s.landing_history_open));
    if s.landing_history_open {
        details = details.child(home_section("landing", "Landing", Some(home_pulls_expand()), home_landing_section(s)));
    }
    details
}

fn completed_issue_compact(s: &State, issue: &CompletedIssue) -> El {
    let identity = ("home-issue".to_string(), issue.id.clone());
    let expanded = s.result_expanded.contains(&identity);
    let press = identity.clone();
    let keyboard = identity;
    let key = format!("home-issue-{}", issue.id);
    let bot = issue.assignee.as_deref().and_then(|id| s.bot(id)).map(|bot| bot.name.as_str()).unwrap_or("Unassigned");
    let mut body = col().key(key.clone()).w_full()
        .child(row().key(format!("{key}-toggle")).w_full().px(16.0).pt(12.0).gap(8.0)
            .role("button").label(format!("{} result: {}", if expanded { "Collapse" } else { "Expand" }, issue.title))
            .focusable(true).tab_always(true).focus_ring(1.0, 2.0, theme::accent())
            .on_press(move |s: &mut State| { if !s.result_expanded.remove(&press) { s.result_expanded.insert(press.clone()); } })
            .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(value) if value == " ") {
                    if !s.result_expanded.remove(&keyboard) { s.result_expanded.insert(keyboard.clone()); }
                    true
                } else { false }
            })
            .child(text(issue.title.clone()).font(theme::LABEL_STRONG).color(theme::text()).grow(1.0).min_w(0.0).wrap())
            .child(text(if expanded { "⌃" } else { "›" }).font(theme::SMALL).color(theme::muted()).shrink()))
        .child(text(format!("{} · {bot}", issue.project)).font(theme::SMALL).color(theme::muted()).w_full().px(16.0).wrap());
    if let Some(url) = issue.pull_request.as_deref().filter(|url| !url.trim().is_empty()) {
        let status = s.home_pull(url);
        let checks = match status {
            Some(status) if status.overview_error.is_some() || status.checks_error.is_some() => "Checks unavailable",
            Some(status) if status.checks.is_some() => match status.checks.as_ref().unwrap().verdict {
                PullVerdict::Passing => "Checks passed",
                PullVerdict::Failing => "Checks failed",
                PullVerdict::Pending => "Checks pending",
                PullVerdict::None => "No checks reported",
            },
            Some(status) if status.loading => "Checking checks…",
            _ => "Checks unknown",
        };
        let ink = status.and_then(|status| status.checks.as_ref())
            .map(|checks| pull_verdict_ink(checks.verdict)).unwrap_or_else(theme::muted);
        let state = status.and_then(|status| status.overview.as_ref()).map(|overview| overview.state_label());
        body = body.child(row().w_full().px(16.0).gap(8.0).flex_wrap()
            .child(home_pr_line(s, &key, url))
            .children(state.map(|state| text(state).font(theme::SMALL).color(theme::muted())))
            .child(text(checks).font(theme::SMALL).color(ink)));
        if expanded {
            body = body.child(home_pr_status(&key, status));
        }
    } else {
        body = body.child(text(if issue.applied { "Applied" } else { "Done" }).font(theme::SMALL).color(theme::muted()).px(16.0));
    }
    if expanded {
        body = body.child(text(format!("Issue ID: {}", issue.id)).font(theme::SMALL).color(theme::muted()).w_full().px(16.0).wrap());
    }
    body.pb(12.0).border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
}

/// Historical completed issues in the daemon's own order.
fn home_landing_section(s: &State) -> El {
    let completed = s.completed_issues();
    if completed.is_empty() {
        return text("No completed issues yet.")
            .key("home-landing-empty")
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full();
    }
    let mut rows = col().key("home-landing-list").w_full().gap(0.0);
    for issue in &completed {
        rows = rows.child(home_completed_row(s, issue));
    }
    rows
}

fn home_completed_row(s: &State, issue: &CompletedIssue) -> El {
    let key = format!("home-completed-{}", issue.id);
    let glyph_key = format!("{key}-glyph");
    let bot = issue
        .assignee
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .map(|id| {
            s.bot(id)
                .map(|bot| bot.name.clone())
                .unwrap_or_else(|| id.to_string())
        })
        .unwrap_or_else(|| "Unassigned".to_string());
    let meta = format!("{} · {}", issue.project, bot);
    let mut words = col()
        .key(format!("{key}-words"))
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .key(format!("{key}-title-row"))
                .w_full()
                .gap(10.0)
                .items_start()
                .child(
                    text(issue.short_id())
                        .key(format!("{key}-short"))
                        .font(theme::CODE)
                        .color(theme::muted())
                        .shrink()
                        .pt(2.0),
                )
                .child(
                    text(issue.title.clone())
                        .key(format!("{key}-title"))
                        .font(theme::HEADING)
                        .color(theme::text())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        )
        .child(
            text(meta)
                .key(format!("{key}-meta"))
                .font(theme::SMALL)
                .color(theme::muted())
                .w_full()
                .truncate(),
        );
    let mut right = col()
        .key(format!("{key}-status"))
        .w_full()
        .shrink()
        .items_start()
        .gap(2.0);
    match &issue.pull_request {
        Some(url) if !url.trim().is_empty() => {
            right = right.child(home_pr_line(s, &key, url));
            right = right.child(home_pr_status(&key, s.home_pull(url)));
        }
        _ => {
            let landed = if issue.applied { "Applied" } else { "Done" };
            right = right.child(
                text(landed.to_string())
                    .key(format!("{key}-landed"))
                    .font(theme::SMALL)
                    .color(theme::muted()),
            );
        }
    }
    words = words.child(right);
    row()
        .key(key)
        .w_full()
        .py(10.0)
        .gap(12.0)
        .items_start()
        .child(row().pt(4.0).shrink().child(home_done_glyph(&glyph_key)))
        .child(words)
}

fn home_pr_line(s: &State, key: &str, url: &str) -> El {
    let press = url.to_string();
    let keyboard = url.to_string();
    let label = s
        .home_pull(url)
        .and_then(|status| status.repo_number())
        .unwrap_or_else(|| match crate::state::pull_number_of_url(url) {
            Some(number) => format!("#{number}"),
            None => "Pull request".to_string(),
        });
    row()
        .key(format!("{key}-pr"))
        .shrink()
        .role("button")
        .label(format!("Open pull request {label}"))
        .help(format!("Open pull request {label}"))
        .focusable(true)
        .tab_always(true)
        .radius(theme::RADIUS_CONTROL)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut State| s.show_pull(&press))
        .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.show_pull(&keyboard);
                true
            } else {
                false
            }
        })
        .child(
            text(label)
                .key(format!("{key}-pr-number"))
                .font(theme::LABEL)
                .color(theme::text()),
        )
}

fn home_pr_status(key: &str, status: Option<&HomePullStatus>) -> El {
    let Some(status) = status else {
        return text("Checking pull request…")
            .key(format!("{key}-pr-loading"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .align(Align::End);
    };
    if let Some(error) = &status.overview_error {
        return text(error.clone())
            .key(format!("{key}-pr-error"))
            .font(theme::SMALL)
            .color(theme::danger())
            .w_full()
            .align(Align::End)
            .wrap();
    }
    let Some(overview) = &status.overview else {
        return text("Checking pull request…")
            .key(format!("{key}-pr-loading"))
            .font(theme::SMALL)
            .color(theme::muted())
            .w_full()
            .align(Align::End);
    };
    let state_word = overview.state_label();
    if let Some(error) = &status.checks_error {
        return col()
            .key(format!("{key}-pr-line"))
            .w_full()
            .gap(2.0)
            .items_end()
            .child(
                text(state_word)
                    .key(format!("{key}-pr-state"))
                    .font(theme::SMALL)
                    .color(theme::muted()),
            )
            .child(
                text(error.clone())
                    .key(format!("{key}-pr-checks-error"))
                    .font(theme::SMALL)
                    .color(theme::danger())
                    .w_full()
                    .align(Align::End)
                    .wrap(),
            );
    }
    let mut line = row()
        .key(format!("{key}-pr-line"))
        .gap(6.0)
        .center_y()
        .child(
            text(state_word)
                .key(format!("{key}-pr-state"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    if let Some(checks) = &status.checks {
        line = line
            .child(text("·").font(theme::SMALL).color(theme::muted()))
            .child(home_verdict_glyph(&format!("{key}-pr-glyph"), checks.verdict))
            .child(
                text(checks.verdict_line())
                    .key(format!("{key}-pr-verdict"))
                    .font(theme::SMALL)
                    .color(pull_verdict_ink(checks.verdict))
                    .shrink(),
            );
    } else if status.loading {
        line = line
            .child(text("·").font(theme::SMALL).color(theme::muted()))
            .child(
                text("Checking checks…")
                    .key(format!("{key}-pr-checks-loading"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .shrink(),
            );
    }
    line
}

fn pull_verdict_ink(verdict: PullVerdict) -> rune::Color {
    match verdict {
        PullVerdict::Failing => theme::danger(),
        PullVerdict::Pending => theme::warning(),
        PullVerdict::Passing => theme::success(),
        PullVerdict::None => theme::muted(),
    }
}

/// A completed issue's done mark: a solid muted disc, the same glyph the filing list uses.
fn home_done_glyph(key: &str) -> El {
    state_glyph(Status::Done, key.to_string())
}

/// A pull request verdict in the filing glyphs' own grammar: solid disc passing, half ring
/// pending, cross failing in danger, ring for no checks.
fn home_verdict_glyph(key: &str, verdict: PullVerdict) -> El {
    canvas_with(move |size, _scale| {
        let [width, height] = size;
        let (x, y) = (width * 0.5, height * 0.5);
        let radius = width.min(height) * 0.5 - 0.45;
        let ink = match verdict {
            PullVerdict::Failing => theme::danger(),
            PullVerdict::Pending => theme::warning(),
            PullVerdict::Passing => theme::success(),
            PullVerdict::None => theme::muted(),
        };
        match verdict {
            PullVerdict::Passing => Shape::new().fill(disc(x, y, radius), ink),
            PullVerdict::Pending => {
                let mut half = vec![[x, y]];
                for step in 0..=12 {
                    let angle =
                        -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * step as f32 / 12.0;
                    half.push([x + radius * angle.cos(), y + radius * angle.sin()]);
                }
                Shape::new().fill(ring(x, y, radius, 1.2), ink).fill(half, ink)
            }
            PullVerdict::Failing => Shape::new()
                .stroke(vec![[x - radius, y - radius], [x + radius, y + radius]], 1.2, ink)
                .stroke(vec![[x + radius, y - radius], [x - radius, y + radius]], 1.2, ink),
            PullVerdict::None => Shape::new().fill(ring(x, y, radius, 1.2), ink),
        }
    })
    .key(key.to_string())
    .w(10.0)
    .h(10.0)
    .shrink()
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
    let [ring, drop] = theme::overlay_shadow();
    let mut card = col().key("project-modal").w(520.0).shrink().padding(24.0).gap(0.0)
        .radius(theme::RADIUS_CARD).fill(theme::popover()).border(1.0, theme::border())
        .box_shadow(ring).box_shadow(drop)
        .child(text("Add a project").key("project-modal-title").font(theme::TITLE).color(theme::text()))
        .child(text("GitHub repository").font(theme::SMALL).color(theme::muted()).pt(20.0))
            .child(text_input(&s.project_repo, theme::BODY).key("project-repo").label_static("GitHub repository")
                .single_line().autofocus().w_full().h(36.0).color(theme::text()).placeholder("owner/repo", theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border_strong()).focus_border(theme::accent())
                .on_edit(|s: &mut State| &mut s.project_repo))
            .child(text("Or local folder").font(theme::SMALL).color(theme::muted()).pt(16.0))
            .child(text_input(&s.project_folder, theme::BODY).key("project-folder").label_static("Local folder")
                .single_line().w_full().h(36.0).color(theme::text()).placeholder("/absolute/path", theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border_strong()).focus_border(theme::accent())
                .on_edit(|s: &mut State| &mut s.project_folder));
    if let Some(error) = &s.error {
        card = card.child(row().key("project-add-error-row").w_full().pt(12.0).px(8.0).py(6.0)
            .radius(theme::RADIUS_SM).fill(theme::raised())
            .child(text(error.clone()).key("project-add-error").font(theme::SMALL)
                .color(theme::danger()).w_full().wrap()));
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
        .justify_center().center_y().fill(theme::overlay())
        .modal(true, |s: &mut State| s.add_project_open = false)
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Escape) {
                s.add_project_open = false;
                true
            } else { false }
        })
        .child(card)
}

/// The project's display name as the snapshot carries it; an id is shown only when no name
/// was read, never invented.
fn project_display(s: &State, id: &str) -> Option<String> {
    if id.trim().is_empty() {
        return None;
    }
    s.snapshot.project_names.iter().find(|(known, _)| known == id).map(|(_, name)| name.clone())
        .or_else(|| s.snapshot.home.projects.iter().find(|project| project.id == id).map(|project| project.name.clone()))
        .or_else(|| s.snapshot.project.as_ref().filter(|project| project.id == id).map(|project| project.name.clone()))
        .or_else(|| Some(id.to_string()))
}

/// A session row's second muted line, only from fields the real thread brief carries: the
/// project it belongs to and the last message stamp. No model, lock or age is invented.
fn session_meta_line(s: &State, brief: &crate::state::ThreadBrief) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(project) = brief.project.as_deref().and_then(|id| project_display(s, id)) {
        parts.push(project);
    }
    if !brief.last_at.trim().is_empty() {
        parts.push(brief.last_at.clone());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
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
            let qualified = issue.qualified();
            let press = qualified.clone();
            let keyboard = qualified.clone();
            let label = format!("Open issue {} · {}", issue.short_id(), issue.title);
            let mut issue_row = row().key(format!("work-issue-{}", issue.id)).w_full().shrink()
                .pt(16.0).gap(12.0).center_y()
                .role("button").label(label)
                .focusable(true).tab_always(true).radius(theme::RADIUS_CONTROL)
                .hover_fill(theme::hover()).focus_ring(1.0, 2.0, theme::accent())
                .on_press(move |s: &mut State| s.open_issue_from_home(&press))
                .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(event.key, rune::Key::Enter)
                        || matches!(&event.key, rune::Key::Text(value) if value == " ")
                    {
                        s.open_issue_from_home(&keyboard);
                        true
                    } else {
                        false
                    }
                })
                .child(text(issue.title.clone()).key(format!("work-issue-{}-title", issue.id))
                    .font(theme::BODY).color(theme::text()).grow(1.0).min_w(0.0).wrap());
            if let Some(priority) = issue.priority {
                issue_row = issue_row.child(text(priority.label().to_string())
                    .key(format!("work-issue-{}-priority", issue.id))
                    .font(theme::SMALL).color(theme::muted()).shrink());
            }
            let state = Status::parse(&issue.status);
            let style = state.style();
            issue_row = issue_row.child(row().key(format!("work-issue-{}-status-row", issue.id))
                    .w(100.0).gap(5.0).center_y().shrink()
                    .child(state_glyph(state, format!("work-issue-{}-status-glyph", issue.id)))
                    .child(text(style.label.to_string()).key(format!("work-issue-{}-status", issue.id))
                        .font(theme::SMALL).color(style.color).shrink()))
                .child(text(issue.assignee.as_deref().map(|id| {
                    s.bot(id).map(|bot| bot.name.as_str()).unwrap_or(id)
                }).unwrap_or("Unassigned").to_string()).font(theme::SMALL).color(theme::muted()).w(140.0).truncate())
                .child(text(if issue.dispatch_running { "Working" } else { "Not running" })
                    .font(theme::SMALL).color(theme::muted()).w(85.0));
            body = body.child(issue_row);
            if !issue.labels.is_empty() {
                body = body.child(row().key(format!("work-issue-{}-labels", issue.id))
                    .w_full().pt(4.0).gap(4.0)
                    .child(el().w(24.0).shrink())
                    .children(issue.labels.iter().enumerate().map(|(index, label)| {
                        row().key(format!("work-issue-{}-label-{index}", issue.id))
                            .shrink().px(6.0).py(2.0).radius(theme::RADIUS_CONTROL)
                            .fill(theme::raised())
                            .child(text(label.clone()).font(theme::SMALL).color(theme::muted()).shrink())
                    })));
            }
            if let Some(pull) = &issue.pull_request {
                body = body.child(text(pull.clone()).font(theme::SMALL).color(theme::muted()).pt(4.0).w_full().wrap());
            }

        }
    }
    if let Some(id) = s.root_conversation() {
        let keyboard_id = id.clone();
        body = body.child(row().key("home-root-conversation").w_fit().mt(32.0)
            .px(12.0).py(8.0).gap(10.0).center_y()
            .role("button").label("Open root conversation").help("Open root conversation")
            .focusable(true).tab_always(true).radius(theme::RADIUS_CONTROL)
            .hover_fill(theme::raised()).focus_ring(1.0, 2.0, theme::accent())
            .on_press(move |s: &mut State| s.open_thread(&id))
            .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.open_thread(&keyboard_id);
                    true
                } else { false }
            })
            .child(house_icon(false))
            .child(text("Open root conversation").font(theme::BODY).color(theme::text())));
    }
    body = body.child(text("Sessions").font(theme::HEADING).color(theme::text()).pt(32.0));
    let sessions: Vec<_> = s.snapshot.home.threads.iter().filter(|brief|
        brief.bot_kind != crate::state::BotKind::Root
            && !s.is_root(&brief.bot)
    ).collect();
    if sessions.is_empty() {
        body = body.child(text("No sessions yet.").font(theme::SMALL).color(theme::muted()).pt(16.0));
    } else {
        for brief in sessions {
            let id = brief.id.clone();
            let keyboard_id = id.clone();
            let name = s.bot(&brief.bot).map(|bot| bot.name.clone()).unwrap_or_else(|| brief.bot.clone());
            let unread = s.thread_unread(&brief.id);
            let label = crate::attention::with_unread(&name, unread);
            let avatar = bot_avatar(s, &brief.bot, 20.0);
            let font = if unread.is_unread() { theme::BODY_STRONG } else { theme::BODY };
            let color = if unread.is_unread() { theme::text() } else { theme::muted() };
            let mut text_col = col()
                .key(format!("work-thread-{}-text", brief.id))
                .grow(1.0)
                .min_w(0.0)
                .gap(0.0)
                .child(
                    text(name)
                        .key(format!("work-thread-{}-name", brief.id))
                        .font(font)
                        .color(color)
                        .group_color(theme::text())
                        .w_full()
                        .truncate(),
                )
                .child(
                    el()
                        .key(format!("work-thread-{}-underline", brief.id))
                        .w_full()
                        .h(1.0)
                        .fill(theme::muted())
                        .group_opacity(0.0, 1.0),
                );
            if let Some(meta) = session_meta_line(s, brief) {
                text_col = text_col.child(
                    text(meta)
                        .key(format!("work-thread-{}-meta", brief.id))
                        .font(theme::SMALL)
                        .color(theme::muted_2())
                        .w_full()
                        .truncate(),
                );
            }
            let mut item = row().key(format!("work-thread-{}", brief.id)).w_full().px(12.0).py(8.0).gap(10.0).center_y()
                .hover_group()
                .role("button").label(label).focusable(true).tab_always(true)
                .hover_fill(theme::raised()).focus_fill(theme::raised())
                .focus_ring(1.0, 2.0, theme::accent()).radius(theme::RADIUS_CONTROL)
                .on_press(move |s: &mut State| s.open_thread(&id))
                .on_key(move |s: &mut State, e: &rune::KeyEvent, _: &mut rune::Tx| {
                    if matches!(e.key, rune::Key::Enter) || matches!(&e.key, rune::Key::Text(v) if v == " ") {
                        s.open_thread(&keyboard_id); true
                    } else { false }
                })
                .child(avatar);
            item = item.child(text_col);
            if let Some(slot) = unread_slot(&format!("work-thread-{}-unread", brief.id), unread) {
                item = item.child(slot);
            }
            body = body.child(item);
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

/// A proposal, in the ask's own grammar: the name the bot would carry as the headline, in
/// text ink; the charter it would hold as body prose under it; and the citations that make it
/// worth believing, muted, the first three in the open and the rest behind one quiet count.
/// The verbs sit where an ask's answers sit — Accept on the raised step with text ink,
/// Decline as quiet text. Accent is nowhere here: it belongs to send, the open item's mark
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
                .truncate(),
        );
    }
    line
}

/// A verb in an ask's row: Accept on the raised step with text ink, Decline as quiet text.
/// Both are focusable controls carrying the one accent as a focus ring — the same ring the
/// window's other text actions have, and the only accent either of them wears.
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
    if s.snapshot.home.suggestions.iter().any(|suggestion|
        suggestion.ask == ask.id && suggestion.kind == "failing_check")
    {
        block = block.child(text("From the last recorded poll.")
            .key(format!("ask-{}-poll-note", ask.id))
            .font(theme::SMALL).color(theme::muted()).w_full().wrap());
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
        let mut options = col()
            .key(format!("ask-{}-options", ask.id))
            .w_full()
            .pt(4.0);
        for (index, option) in ask.options.iter().enumerate() {
            let id = ask.id.clone();
            let answer = option.clone();
            let key_id = id.clone();
            let key_answer = answer.clone();
            options = options.child(
                row()
                    .key(format!("ask-{}-opt-{index}", ask.id))
                    .w_full()
                    .min_h(26.0)
                    .py(2.0)
                    .role("button").label(option.clone()).focusable(true).tab_always(true)
                    .focus_ring(1.0, 2.0, theme::accent())
                    .on_press(move |s: &mut State| s.answer_ask(&id, &answer))
                    .on_key(move |s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                        if matches!(event.key, rune::Key::Enter)
                            || matches!(&event.key, rune::Key::Text(value) if value == " ")
                        {
                            s.answer_ask(&key_id, &key_answer);
                            true
                        } else { false }
                    })
                    .child(text(option.clone())
                        .key(format!("ask-{}-opt-{index}-label", ask.id))
                        .font(theme::LABEL).color(theme::text())
                        .grow(1.0).min_w(0.0).wrap()),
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

/// The command palette: a 720-point centred modal on the dimmed backdrop, with a padded
/// query row, quiet section labels over real groups, the selected row's accent mark and
/// Enter keycap, and a footer of the keys the palette actually answers to.
fn palette(s: &State) -> El {
    let Some(palette) = &s.palette else {
        return col();
    };
    let projects = s.palette_projects();
    let items = palette.items(&s.snapshot.captains, &projects, s.places());
    let selected_index = (!items.is_empty()).then(|| palette.selected.min(items.len() - 1));
    let selected_key = selected_index.map(|index| format!("palette-item-{index}"));
    let mut query = text_input(&palette.query, theme::BODY)
        .key("palette-query")
        .label_static("Command palette")
        .placeholder("Search commands, bots and projects", theme::muted())
        .color(theme::text())
        .single_line()
        .autofocus()
        .w_full()
        .px(18.0)
        .py(14.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .role("combobox")
        .has_popup(HasPopup::Listbox)
        .auto_complete(AutoComplete::List)
        .on_edit_opt(|s: &mut State| s.palette_query_edit())
        .on_input_change(|s: &mut State, tx: &mut rune::Tx| {
            if let Some(palette) = &mut s.palette {
                palette.selected = 0;
            }
            crate::shortcuts::reveal_palette(s, tx);
        });
    if let Some(key) = selected_key.clone() {
        query = query
            .controls("palette-list")
            .expanded(true)
            .active_descendant(key);
    }
    let [ring, drop] = theme::overlay_shadow();
    let mut card = col()
        .key("palette")
        .w(PALETTE_W)
        .h_fit()
        .shrink()
        .gap(0.0)
        .radius(theme::RADIUS_COMPOSER)
        .fill(theme::popover())
        .border(1.0, theme::border())
        .box_shadow(ring)
        .box_shadow(drop)
        .role("dialog")
        .label("Command palette")
        .modal(true, |s: &mut State| s.close_palette())
        .chain_on_key_preview(|s: &mut State, event: &rune::KeyEvent, tx: &mut rune::Tx| {
            crate::shortcuts::palette(s, event, tx)
        })
        .instant_entrances()
        .transition(Transition::opacity())
        .transition_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .child(query);

    if items.is_empty() {
        card = card.child(
            text("No command like that.")
                .key("palette-empty")
                .font(theme::SMALL)
                .color(theme::muted())
                .px(18.0)
                .py(14.0),
        );
    } else {
        let mut groups: Vec<(&'static str, Vec<usize>)> = Vec::new();
        for (index, command) in items.iter().enumerate() {
            let group = command.group();
            if let Some(last) = groups.last_mut().filter(|last| last.0 == group) {
                last.1.push(index);
            } else {
                groups.push((group, vec![index]));
            }
        }
        let mut content_h = PALETTE_PAD_BOTTOM;
        for (_, indices) in &groups {
            let count = indices.len() as f32;
            content_h += PALETTE_SECTION_H + count * PALETTE_ROW_H + count * PALETTE_GAP;
        }
        content_h += groups.len().saturating_sub(1) as f32 * PALETTE_GROUP_GAP;
        let mut list = col()
            .key("palette-list")
            .w_full()
            .h(content_h.min(PALETTE_MAX_H))
            .px(8.0)
            .pb(PALETTE_PAD_BOTTOM)
            .gap(PALETTE_GROUP_GAP)
            .role("listbox")
            .label("Commands")
            .scroll(ScrollSpec { stick_bottom: false })
            .on_mount(|s: &mut State, tx: &mut rune::Tx| {
                crate::shortcuts::reveal_palette(s, tx);
            });
        for (group, indices) in &groups {
            let mut section = col()
                .key(format!("palette-group-{}", group.to_ascii_lowercase()))
                .w_full()
                .gap(PALETTE_GAP)
                .child(
                    row()
                        .key(format!("palette-group-{}-label-row", group.to_ascii_lowercase()))
                        .w_full()
                        .h(PALETTE_SECTION_H)
                        .px(4.0)
                        .center_y()
                        .child(
                            text((*group).to_string())
                                .key(format!("palette-group-{}-label", group.to_ascii_lowercase()))
                                .font(theme::CAPTION)
                                .color(theme::muted()),
                        ),
                );
            for &index in indices {
                let command = &items[index];
                let selected = selected_index == Some(index);
                let mut item = row()
                    .key(format!("palette-item-{index}"))
                    .w_full()
                    .h(PALETTE_ROW_H)
                    .px(10.0)
                    .gap(8.0)
                    .center_y()
                    .radius(theme::RADIUS_CONTROL)
                    .role("option")
                    .label(command.label.clone())
                    .checked(selected)
                    .focus_selected(selected)
                    .position_in_set(index + 1, items.len())
                    .fill(if selected { theme::selected() } else { theme::clear() })
                    .hover_fill(theme::raised())
                    .on_press_tx(move |s: &mut State, tx: &mut rune::Tx| {
                        if let Some(palette) = &mut s.palette {
                            palette.selected = index;
                        }
                        if let Some(focus) = s.run_palette() {
                            tx.focus_when_shown(focus, true);
                        }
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
                item = item
                    .child(
                        text(command.label.clone())
                            .key(format!("palette-item-{index}-label"))
                            .font(theme::BODY)
                            .color(theme::text())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(
                        text(command.description())
                            .key(format!("palette-item-{index}-description"))
                            .font(theme::SMALL)
                            .color(theme::muted_2())
                            .shrink()
                            .max_w(280.0)
                            .truncate(),
                    );
                if selected {
                    item = item.child(crate::shortcuts::keycap(
                        format!("palette-item-{index}-hint"),
                        "Enter",
                    ));
                }
                section = section.child(item);
            }
            list = list.child(section);
        }
        card = card.child(list);
    }
    card = card.child(palette_footer());

    row()
        .key("palette-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .justify_center()
        .center_y()
        .fill(theme::overlay())
        .instant_entrances()
        .transition(Transition::opacity())
        .transition_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .child(card)
}

/// One footer hint: the keycap badges for a real palette key and its short word.
fn palette_hint(id: &str, keys: &[&str], label: &str) -> El {
    let mut caps = row()
        .key(format!("palette-footer-{id}-keys"))
        .shrink()
        .gap(theme::KEYCAP_GAP)
        .center_y();
    for (index, key) in keys.iter().enumerate() {
        caps = caps.child(crate::shortcuts::keycap(format!("palette-footer-{id}-key-{index}"), key));
    }
    row()
        .key(format!("palette-footer-{id}"))
        .shrink()
        .gap(theme::KEYCAP_LEAD)
        .center_y()
        .child(caps)
        .child(
            text(label.to_string())
                .key(format!("palette-footer-{id}-label"))
                .font(theme::SMALL)
                .color(theme::muted_2())
                .shrink(),
        )
}

/// The palette footer: only the keys the palette handles — arrows move, Enter runs, Escape
/// closes. Everything else the window binds lives in Settings → Shortcuts.
fn palette_footer() -> El {
    row()
        .key("palette-footer")
        .w_full()
        .shrink()
        .px(14.0)
        .py(8.0)
        .gap(16.0)
        .center_y()
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(palette_hint("nav", &["↑", "↓"], "Navigate"))
        .child(palette_hint("run", &["Enter"], "Run"))
        .child(palette_hint("close", &["Esc"], "Close"))
}
