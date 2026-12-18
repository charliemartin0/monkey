//! The window's keys: Ctrl+K anywhere, and what the palette answers to.

use rune::{Key, KeyEvent, Tx};

use crate::state::State;

/// Handles a key the window owns. True when it consumed the key.
pub fn handle(state: &mut State, event: &KeyEvent) -> bool {
    if event.mods.primary() && matches!(event.key, Key::Command('k')) {
        state.toggle_palette();
        return true;
    }
    if state.status_menu && matches!(event.key, Key::Escape) {
        state.status_menu = false;
        return true;
    }
    if matches!(event.key, Key::Escape) && state.setup.as_ref().is_some_and(|flow| flow.rerun) {
        state.cancel_setup_rerun();
        return true;
    }
    false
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
            true
        }
        Key::Up => {
            state.move_palette(-1);
            true
        }
        Key::Command('k') if event.mods.primary() => {
            state.close_palette();
            true
        }
        _ => false,
    }
}
