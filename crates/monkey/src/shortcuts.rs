//! The window's keys: Ctrl+K anywhere, the issue detail's property shortcuts, what the
//! palette answers to, and the composer's suggestion rows while the draft field has focus.

use rune::{Key, KeyEvent, Tx};

use crate::state::{PropertyKind, State};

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
