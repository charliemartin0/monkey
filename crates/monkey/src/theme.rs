//! The window's paint: Capy's surfaces and type, and Linear's structure.
//!
//! Elevation is lightness, nothing else: the ground under the chrome, the panel that holds the
//! content, the raised step for a field or a hovered row. One accent, used by the send control
//! and the mark beside the open item, and nowhere else.

use rune::Color;
use rune::tok::{Family, TextStyle};

fn ink(hex: &str) -> Color {
    rune::color::hex(hex).expect("a palette entry is #rrggbb")
}

/// The window and the chrome: rail and header.
pub fn ground() -> Color {
    ink("#09090a")
}

/// The page the content sits on.
pub fn panel() -> Color {
    ink("#121213")
}

/// A hovered row, a chosen item, a field.
pub fn raised() -> Color {
    ink("#1a1a1b")
}

/// The fill under the open item in the rail: the ground, one shade up.
pub fn selected() -> Color {
    Color::WHITE.alpha(0.06)
}

/// The fill under a row the pointer is on: half of a selection.
pub fn hover() -> Color {
    Color::WHITE.alpha(0.03)
}

/// Nothing at all, for a mark that is not drawn.
pub fn clear() -> Color {
    Color::WHITE.alpha(0.0)
}

/// Primary ink.
pub fn text() -> Color {
    ink("#ebebec")
}

/// Secondary ink: meta, ids, statuses, the project's name.
pub fn muted() -> Color {
    ink("#a3a3a6")
}

/// The one hairline: white at eight percent.
pub fn line() -> Color {
    Color::WHITE.alpha(0.08)
}

/// The one accent: the send control, and the mark beside the open item.
pub fn accent() -> Color {
    ink("#456af6")
}

/// An error the daemon reported.
pub fn danger() -> Color {
    ink("#e5484d")
}

// ---- the type --------------------------------------------------------------------------

const SANS: Family = Family::Named("Noto Sans");

/// Body text: 14 points of Noto Sans.
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0).family(SANS);
/// A step above body: a title, a report's heading.
pub const TITLE: TextStyle = TextStyle::new(18.0, 600.0).family(SANS);
/// A heading inside prose.
pub const HEADING: TextStyle = TextStyle::new(15.0, 600.0).family(SANS);
/// A control or a rail item.
pub const LABEL: TextStyle = TextStyle::new(13.0, 500.0).family(SANS);
/// Meta: an id, a status, a hint.
pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0).family(SANS);

// ---- the measure -----------------------------------------------------------------------

/// The rail is this wide, always.
pub const RAIL_W: f32 = 208.0;
/// A list row is this tall, every row.
pub const ROW_H: f32 = 32.0;
/// The one header, on every view.
pub const HEADER_H: f32 = 40.0;
/// A side panel — an issue's properties, a stored plan — is this wide.
pub const SIDE_W: f32 = 240.0;
/// The id column on the issue list, and the gap under it.
pub const ID_W: f32 = 36.0;
pub const ID_GAP: f32 = 12.0;
/// How far in the content's text sits, and how far in a list row starts.
pub const INSET: f32 = 16.0;
/// The measure a body of prose keeps to: 72 characters.
pub const MEASURE: f32 = 600.0;
/// The composer field's corners.
pub const RADIUS_FIELD: f32 = 12.0;
/// The corners of a message the person wrote: a step on the panel, never a card.
pub const RADIUS_MESSAGE: f32 = 10.0;
/// The send control's corners, and the palette's.
pub const RADIUS_CONTROL: f32 = 8.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_is_the_hex_it_names() {
        for (colour, named) in [
            (ground(), "#09090a"),
            (panel(), "#121213"),
            (raised(), "#1a1a1b"),
            (text(), "#ebebec"),
            (muted(), "#a3a3a6"),
            (accent(), "#456af6"),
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
    fn elevation_is_lightness_and_a_hairline_is_almost_nothing() {
        assert!(ground().luminance() < panel().luminance());
        assert!(panel().luminance() < raised().luminance());
        assert!(hover().a < selected().a, "hover is quieter than selection");
        assert!(selected().a < 0.1, "a selection is a fill, not a block");
        assert!(line().a < 0.1, "a hairline is white at eight percent");
    }

    #[test]
    fn the_type_is_one_sans_at_capys_sizes() {
        assert_eq!(BODY.size, 14.0);
        assert_eq!(BODY.weight, 400.0);
        assert_eq!(SMALL.size, 12.0);
        assert!(matches!(BODY.family, Family::Named("Noto Sans")));
        assert!(matches!(TITLE.family, Family::Named("Noto Sans")));
    }
}
