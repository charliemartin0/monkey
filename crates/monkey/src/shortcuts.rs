//! The window's keys: Ctrl+K anywhere, the issue detail's property shortcuts, what the
//! palette answers to, and the composer's suggestion rows while the draft field has focus.
//! The inventory below is the one source for the Settings → Shortcuts section and its
//! keycaps: a row exists only for a key the window actually handles.

use rune::{El, Key, KeyEvent, Tx, col, row, text};

use crate::state::{PropertyKind, State};
use crate::theme;

/// One genuinely bound shortcut, as Settings → Shortcuts lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutRow {
    /// Stable key for the rendered row and the focused tests.
    pub id: &'static str,
    /// One of [`GROUPS`].
    pub group: &'static str,
    /// The action's name.
    pub action: &'static str,
    /// What it does, including any context that gates it.
    pub detail: &'static str,
    /// The keys of the chord, one label per keycap.
    pub keys: &'static [&'static str],
}

/// The Settings groups, in the order the section shows them.
pub const GROUPS: &[&str] = &[
    "Global",
    "Issue detail",
    "Command palette",
    "Composer",
    "Dialogs",
];

/// Every shortcut the window handles, wire-free and real: each row is tested against the
/// handler that owns it. Nothing from Capy's shortcut sheet that Monkey does not wire appears
/// here.
pub const SHORTCUTS: &[ShortcutRow] = &[
    ShortcutRow {
        id: "palette-toggle",
        group: "Global",
        action: "Open or close the command palette",
        detail: "Works anywhere except the new-project dialog and setup; closes the palette when it is already open",
        keys: &["Ctrl", "K"],
    },
    ShortcutRow {
        id: "issue-status",
        group: "Issue detail",
        action: "Change status",
        detail: "Opens the status menu when the issues pane is open on an issue, no text field has focus and no dialog is open",
        keys: &["S"],
    },
    ShortcutRow {
        id: "issue-priority",
        group: "Issue detail",
        action: "Change priority",
        detail: "Opens the priority menu in the same issue-detail context",
        keys: &["P"],
    },
    ShortcutRow {
        id: "issue-assignee",
        group: "Issue detail",
        action: "Change assignee",
        detail: "Opens the assignee menu in the same issue-detail context",
        keys: &["A"],
    },
    ShortcutRow {
        id: "issue-labels",
        group: "Issue detail",
        action: "Change labels",
        detail: "Opens the labels menu in the same issue-detail context",
        keys: &["L"],
    },
    ShortcutRow {
        id: "issue-close-menu",
        group: "Issue detail",
        action: "Close a property menu",
        detail: "Dismisses an open status, priority, assignee, labels or add-property menu",
        keys: &["Esc"],
    },
    ShortcutRow {
        id: "palette-up",
        group: "Command palette",
        action: "Move the selection up",
        detail: "Moves to the previous command or bot and stops at the first row",
        keys: &["↑"],
    },
    ShortcutRow {
        id: "palette-down",
        group: "Command palette",
        action: "Move the selection down",
        detail: "Moves to the next command or bot and stops at the last row",
        keys: &["↓"],
    },
    ShortcutRow {
        id: "palette-run",
        group: "Command palette",
        action: "Run the selected command",
        detail: "Runs the highlighted row, or the first match after typing a query",
        keys: &["Enter"],
    },
    ShortcutRow {
        id: "palette-close",
        group: "Command palette",
        action: "Close the palette",
        detail: "Closes the palette without changing the page",
        keys: &["Esc"],
    },
    ShortcutRow {
        id: "composer-send",
        group: "Composer",
        action: "Send the message",
        detail: "Sends the draft while the message field is focused and there is something to send",
        keys: &["Enter"],
    },
    ShortcutRow {
        id: "suggestion-up",
        group: "Composer",
        action: "Move the suggestion up",
        detail: "Moves the highlight through the slash or mention list above the composer",
        keys: &["↑"],
    },
    ShortcutRow {
        id: "suggestion-down",
        group: "Composer",
        action: "Move the suggestion down",
        detail: "Moves the highlight through the slash or mention list above the composer",
        keys: &["↓"],
    },
    ShortcutRow {
        id: "suggestion-accept",
        group: "Composer",
        action: "Accept the highlighted suggestion",
        detail: "Completes the command or picks the mentioned bot instead of sending the draft",
        keys: &["Enter"],
    },
    ShortcutRow {
        id: "suggestion-dismiss",
        group: "Composer",
        action: "Dismiss the suggestions",
        detail: "Hides the suggestion list without changing what was typed",
        keys: &["Esc"],
    },
    ShortcutRow {
        id: "new-issue-close",
        group: "Dialogs",
        action: "Close the new issue dialog",
        detail: "Closes an empty dialog at once; after typing, the first press arms discard and the second closes",
        keys: &["Esc"],
    },
    ShortcutRow {
        id: "setup-cancel",
        group: "Dialogs",
        action: "Cancel setup",
        detail: "Leaves a setup rerun and keeps the saved configuration",
        keys: &["Esc"],
    },
];

/// One keycap badge: a small raised rounded rect on the hairline border with the mono key
/// label. Callers pass the key for the badge itself; the label child is `<key>-label`.
pub fn keycap(key: impl Into<String>, label: &str) -> El {
    let key = key.into();
    row()
        .key(key.clone())
        .h(theme::KEYCAP_HEIGHT)
        .min_w(theme::KEYCAP_HEIGHT)
        .shrink()
        .px(theme::KEYCAP_PAD_X)
        .center_y()
        .justify_center()
        .radius(theme::KEYCAP_RADIUS)
        .fill(theme::keycap_fill())
        .border(1.0, theme::border())
        .child(
            text(label.to_string())
                .key(format!("{key}-label"))
                .font(theme::KEYCAP)
                .color(theme::text())
                .shrink(),
        )
}

/// The quiet Settings → Shortcuts section: only the rows in [`SHORTCUTS`], grouped.
pub fn settings_section() -> El {
    let mut section = col()
        .key("settings-shortcuts")
        .w_full()
        .gap(14.0)
        .pt(16.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(
            text("Shortcuts")
                .key("settings-shortcuts-title")
                .font(theme::CAPTION)
                .color(theme::muted()),
        );
    for group in GROUPS {
        let rows: Vec<&ShortcutRow> = SHORTCUTS.iter().filter(|row| row.group == *group).collect();
        if rows.is_empty() {
            continue;
        }
        let slug = group.to_ascii_lowercase().replace(' ', "-");
        let mut block = col()
            .key(format!("settings-shortcuts-group-{slug}"))
            .w_full()
            .gap(0.0)
            .child(
                text(group.to_string())
                    .key(format!("settings-shortcuts-group-{slug}-label"))
                    .font(theme::SMALL)
                    .color(theme::muted_2())
                    .pb(4.0),
            );
        for binding in rows {
            block = block.child(settings_row(binding));
        }
        section = section.child(block);
    }
    section
}

fn settings_row(binding: &ShortcutRow) -> El {
    let key = |suffix: &str| format!("settings-shortcuts-{}-{suffix}", binding.id);
    let mut keys = row()
        .key(key("keys"))
        .shrink()
        .gap(theme::KEYCAP_GAP)
        .center_y();
    for (index, label) in binding.keys.iter().enumerate() {
        keys = keys.child(keycap(format!("settings-shortcuts-{}-key-{index}", binding.id), label));
    }
    row()
        .key(format!("settings-shortcuts-{}", binding.id))
        .w_full()
        .gap(12.0)
        .py(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], theme::line())
        .child(
            col()
                .key(key("text"))
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(binding.action)
                        .key(key("action"))
                        .font(theme::LABEL)
                        .color(theme::text()),
                )
                .child(
                    text(binding.detail)
                        .key(key("detail"))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        )
        .child(keys)
}

/// Handles a key the window owns. True when it consumed the key.
pub fn handle(state: &mut State, event: &KeyEvent) -> bool {
    if event.mods.primary() && matches!(event.key, Key::Command('k')) {
        state.toggle_palette();
        return true;
    }
    if matches!(event.key, Key::Escape) {
        if state.issue_popover.is_some() || state.issue_add_property.is_some() {
            state.close_issue_popover();
            return true;
        }
        if state.issue_compose.is_some() {
            return state.escape_issue_compose();
        }
    }
    if matches!(event.key, Key::Escape) && state.setup.as_ref().is_some_and(|flow| flow.rerun) {
        state.cancel_setup_rerun();
        return true;
    }
    if matches!(event.key, Key::Escape) && state.dismiss_toast() {
        return true;
    }
    if !event.mods.primary() && !event.mods.alt && !event.mods.ctrl && !event.mods.logo {
        let kind = match &event.key {
            Key::Text(value) if value.len() == 1 => match value.to_ascii_lowercase().as_str() {
                "s" => Some(PropertyKind::Status),
                "p" => Some(PropertyKind::Priority),
                "a" => Some(PropertyKind::Assignee),
                "l" => Some(PropertyKind::Labels),
                _ => None,
            },
            _ => None,
        };
        if let Some(kind) = kind
            && state.open_property_shortcut(kind)
        {
            return true;
        }
    }
    false
}

/// The composer's suggestion keys while the draft field holds focus: arrows move the
/// highlight through the visible rows, Enter accepts the highlighted row instead of sending,
/// and Escape puts the list away without changing the typed text. Tab is left alone so focus
/// moves normally and is never trapped.
pub fn composer_suggestions(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if state.palette.is_some() || state.suggestion_rows().is_empty() {
        return false;
    }
    match event.key {
        Key::Down => {
            state.move_suggestion(1);
            reveal_suggestion(state, tx);
            true
        }
        Key::Up => {
            state.move_suggestion(-1);
            reveal_suggestion(state, tx);
            true
        }
        Key::Enter => {
            if !state.accept_suggestion() {
                return false;
            }
            tx.instant();
            tx.focus_when_shown("draft", true);
            true
        }
        Key::Escape => {
            state.dismiss_suggestions();
            tx.instant();
            true
        }
        _ => false,
    }
}

/// Scrolls the composer's highlighted suggestion row into its list viewport. Keyboard moves
/// land at once rather than gliding.
pub fn reveal_suggestion(state: &State, tx: &mut Tx) {
    if let Some(key) = state.highlighted_suggestion_key() {
        tx.instant();
        tx.scroll_into_view_in("composer-suggestions", key);
    }
}

/// Scrolls the palette's selected row into its list viewport.
pub fn reveal_palette(state: &State, tx: &mut Tx) {
    if let Some(key) = state.palette_selected_key() {
        tx.instant();
        tx.scroll_into_view_in("palette-list", key);
    }
}

/// The palette's own keys. The palette is a modal, so it answers for itself: nothing behind it
/// sees a keystroke.
pub fn palette(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape => {
            state.close_palette();
            true
        }
        Key::Enter => {
            if let Some(focus) = state.run_palette() {
                tx.focus_when_shown(focus, true);
            }
            true
        }
        Key::Down => {
            state.move_palette(1);
            reveal_palette(state, tx);
            true
        }
        Key::Up => {
            state.move_palette(-1);
            reveal_palette(state, tx);
            true
        }
        Key::Command('k') if event.mods.primary() => {
            state.close_palette();
            true
        }
        _ => false,
    }
}
