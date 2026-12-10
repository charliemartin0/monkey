//! The window's palette, type and spacing: near-black surfaces, one accent, tight body.
//!
//! Every colour is authored as the sRGB hex a designer would name, and the tests prove each
//! entry reads back as the same hex.

use rune::Color;
use rune::tok::TextStyle;

fn ink(value: &str) -> Color {
    rune::color::hex(value).expect("a palette entry is #rrggbb")
}

/// The window itself.
pub fn bg() -> Color {
    ink("#101012")
}

/// The left rail, a shade under the window.
pub fn rail() -> Color {
    ink("#0c0c0e")
}

/// A raised surface: a selected row, a field, a table header.
pub fn surface() -> Color {
    ink("#18181b")
}

/// Hover on a raised surface.
pub fn raised() -> Color {
    ink("#202024")
}

/// A hairline: borders and row rules.
pub fn line() -> Color {
    ink("#26262a")
}

/// Primary ink.
pub fn text() -> Color {
    ink("#ececee")
}

/// Secondary ink: ids, labels, hints.
pub fn muted() -> Color {
    ink("#8b8b90")
}

/// The one accent.
pub fn accent() -> Color {
    ink("#5e6ad2")
}

/// An error the daemon reported.
pub fn danger() -> Color {
    ink("#e5484d")
}

/// Body text: about 13 points, the size everything else is measured against.
pub const BODY: TextStyle = TextStyle::new(13.0, 400.0);
/// A heading in the flow: a page title, an entry's role, a report's title.
pub const STRONG: TextStyle = TextStyle::new(13.0, 600.0);
/// A label: a button, a table header, a status.
pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
/// A caption: an id, a folder, an axis tick.
pub const SMALL: TextStyle = TextStyle::new(11.5, 500.0);
/// A large heading, used once per page.
pub const TITLE: TextStyle = TextStyle::new(15.0, 600.0);

/// The rail is this wide, always.
pub const RAIL_W: f32 = 208.0;
/// A list row is this tall.
pub const ROW_H: f32 = 30.0;
/// A small surface: rows and fields.
pub const RADIUS: f32 = 6.0;
/// The largest surface: a panel.
pub const RADIUS_LG: f32 = 8.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_palette_entry_is_the_hex_it_names() {
        for (colour, named) in [
            (bg(), "#101012"),
            (rail(), "#0c0c0e"),
            (surface(), "#18181b"),
            (raised(), "#202024"),
            (line(), "#26262a"),
            (text(), "#ececee"),
            (muted(), "#8b8b90"),
            (accent(), "#5e6ad2"),
            (danger(), "#e5484d"),
        ] {
            assert!(
                colour.hex().starts_with(named),
                "{named} reads back as {}",
                colour.hex()
            );
        }
    }

    #[test]
    fn the_body_is_about_thirteen_points_and_no_surface_rounds_past_eight() {
        const _: () = assert!(RADIUS <= RADIUS_LG && RADIUS_LG <= 8.0);
        assert_eq!(BODY.size, 13.0);
    }
}
