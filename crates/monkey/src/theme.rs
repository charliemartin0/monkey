//! The window's paint: Capy's surfaces and type — the quietest window of the three
//! directions.
//!
//! Elevation is lightness, nothing else: the ground under the chrome, the panel that holds
//! a floating layer, the raised step for a field. One accent, used by the send control and
//! the mark beside the open item, and nowhere else.
//!
//! The type is one family on a set ramp. Every size has a reason and every line height is
//! set, so prose reads at arm's length instead of Whatever the glyph box defaults to.

use rune::Color;
use rune::tok::{Family, TextStyle};

fn ink(hex: &str) -> Color {
    rune::color::hex(hex).expect("a palette entry is #rrggbb")
}

/// The window and the chrome: rail and ground, and the ground under the page too — the page
/// is not a panel you sit on, it is the window itself.
pub fn ground() -> Color {
    ink("#09090a")
}

/// The page a floating layer sits on: the palette, a plan kept beside the thread.
pub fn panel() -> Color {
    ink("#121213")
}

/// A field, and a block of code.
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

/// Secondary ink: meta, ids, statuses, the project's name, a reply's author.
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
const MONO: Family = Family::Mono;

/// Body text: 14 on 22 — a line and a half of leading, set rather than inherited.
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0).family(SANS).lh(22.0);
/// The step above every other line: one page's title, the issue's title. 18/600 on 26.
pub const TITLE: TextStyle = TextStyle::new(18.0, 600.0).family(SANS).lh(26.0);
/// A heading inside prose: 15/600 on 22.
pub const HEADING: TextStyle = TextStyle::new(15.0, 600.0).family(SANS).lh(22.0);
/// A control, a composer's placeholder: 13/500 on 18.
pub const LABEL: TextStyle = TextStyle::new(13.0, 500.0).family(SANS).lh(18.0);
/// Meta: an author's name, a section word, a hint: 12/400 on 17.
pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0).family(SANS).lh(17.0);
/// Code, whether fenced or degraded from a diagram: 12 on 18, the mono family the app carries.
pub const CODE: TextStyle = TextStyle::new(12.0, 400.0).family(MONO).lh(18.0);
/// A section word: 12/500 with a tracking step, so a caption reads apart from a body line.
pub const CAPTION: TextStyle = TextStyle::new(12.0, 500.0).family(SANS).lh(17.0).tracking(0.6);
/// Home's lead line: the catch-up is 15/400 on 23 — a paragraph with presence, not a heading.
pub const LEAD: TextStyle = TextStyle::new(15.0, 400.0).family(SANS).lh(23.0);

// ---- the measure -----------------------------------------------------------------------

/// The rail is this wide, always.
pub const RAIL_W: f32 = 208.0;
/// A list row is this tall, every row.
pub const ROW_H: f32 = 32.0;
/// A side panel — a stored plan — is this wide: narrow enough that the reading column
/// keeps real margins beside it.
pub const SIDE_W: f32 = 216.0;
/// The measure a body of prose keeps to: 600 points on which a 14pt line stays readable.
pub const MEASURE: f32 = 600.0;
/// The air the reading column keeps on either side, at the least.
pub const MARGIN: f32 = 28.0;
/// The gap between one entry and the next: what separates speakers is air, not lines.
pub const ENTRY_GAP: f32 = 24.0;
/// The gap between the parts of one entry: one breath, tighter than the one above.
pub const PART_GAP: f32 = 10.0;
/// How many running rows home shows before its rest is said in one line.
pub const HOME_ROWS: usize = 5;
/// How many waiting rows home holds on the first fold. The waiting rows are taller than
/// the running ones, and the engine's asks have joined them, so the first fold carries
/// five: one ask reading in the company of the plan and the filings.
pub const HOME_WAITING: usize = 5;
/// How many lines of a tool's output stay visible before the rest is said in one count.
pub const TOOL_TAIL: usize = 3;

/// The composer field's corners.
pub const RADIUS_FIELD: f32 = 12.0;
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
    fn the_type_is_one_sans_with_its_line_heights_set() {
        assert_eq!(BODY.size, 14.0);
        assert_eq!(BODY.weight, 400.0);
        assert_eq!(SMALL.size, 12.0);
        assert_eq!(BODY.line_height, 22.0, "body prose is led, not defaulted");
        assert_eq!(TITLE.line_height, 26.0);
        assert_eq!(CODE.line_height, 18.0);
        assert!(matches!(BODY.family, Family::Named("Noto Sans")));
        assert!(matches!(TITLE.family, Family::Named("Noto Sans")));
        assert!(matches!(CODE.family, Family::Mono));
    }
}
