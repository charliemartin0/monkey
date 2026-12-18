//! The window's paint: the approved brand's surfaces and type — the quietest window of the
//! three directions.
//!
//! Elevation is lightness, nothing else: the ground under the chrome, the panel that holds
//! a floating layer, the raised step for a field. One accent, used by the send control and
//! the mark beside the open item, and nowhere else.
//!
//! The inks are the brand pack's, exactly: graphite `#17191C` ground, cream `#FFF5DC` text,
//! banana `#F7CA45` accent, danger `#E5484D`. Panel and raised are graphite stepped up one
//! visible notch each; muted is cream at 60% over the ground. Every pair the window draws is
//! measured in the tests below, because a palette is a claim about contrast and a claim is
//! worth nothing unmeasured.
//!
//! Banana is an accent, never a fill behind cream: cream on banana is 1.43:1. A control
//! filled with banana carries graphite ink (11.31:1).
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
    ink("#17191C")
}

/// The page a floating layer sits on: the palette, a plan kept beside the thread.
pub fn panel() -> Color {
    ink("#1D2024")
}

/// A field, and a block of code.
pub fn raised() -> Color {
    ink("#24272C")
}

/// The fill under the open item in the rail: the ground, one shade up.
pub fn selected() -> Color {
    ink("#FFF5DC").alpha(0.06)
}

/// The fill under a row the pointer is on: half of a selection.
pub fn hover() -> Color {
    ink("#FFF5DC").alpha(0.03)
}

/// Nothing at all, for a mark that is not drawn.
pub fn clear() -> Color {
    Color::WHITE.alpha(0.0)
}

/// Primary ink.
pub fn text() -> Color {
    ink("#FFF5DC")
}

/// Secondary ink: meta, ids, statuses, the project's name, a reply's author.
pub fn muted() -> Color {
    ink("#A29D8F")
}

/// The one hairline: white at eight percent.
pub fn line() -> Color {
    Color::WHITE.alpha(0.08)
}

/// The one accent: the send control, and the mark beside the open item.
pub fn accent() -> Color {
    ink("#F7CA45")
}

/// An error the daemon reported.
pub fn danger() -> Color {
    ink("#E5484D")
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
/// The person's attribution: the same size as a name, the heavier weight, so "You" reads
/// as who is speaking and not as a caption.
pub const YOU: TextStyle = TextStyle::new(12.0, 600.0).family(SANS).lh(17.0);
/// Code, whether fenced or degraded from a diagram: 12 on 18, the mono family the app carries.
pub const CODE: TextStyle = TextStyle::new(12.0, 400.0).family(MONO).lh(18.0);
/// A section word: 12/500 with a tracking step, so a caption reads apart from a body line.
pub const CAPTION: TextStyle = TextStyle::new(12.0, 500.0).family(SANS).lh(17.0).tracking(0.6);
/// The unread count in a badge: 12/600 on an 18-point pill, set to fit a fixed slot.
pub const BADGE: TextStyle = TextStyle::new(12.0, 600.0).family(SANS).lh(16.0);
/// Home's lead line: the catch-up is 15/400 on 23 — a paragraph with presence, not a heading.
pub const LEAD: TextStyle = TextStyle::new(15.0, 400.0).family(SANS).lh(23.0);

// ---- the measure -----------------------------------------------------------------------

/// The rail is this wide, always.
pub const RAIL_W: f32 = 208.0;
/// A list row is this tall, every row.
pub const ROW_H: f32 = 32.0;
/// The slim bar above the page: tall enough for one line of a control, no taller. It is
/// chrome, not a header — it carries the sidebar controls and nothing else.
pub const BAR_H: f32 = 34.0;
/// A side panel — a stored plan — is this wide: narrow enough that the reading column
/// keeps real margins beside it.
pub const SIDE_W: f32 = 216.0;
/// The measure a body of prose keeps to: 600 points on which a 14pt line stays readable.
pub const MEASURE: f32 = 600.0;
/// The air the reading column keeps on either side, at the least.
pub const MARGIN: f32 = 28.0;
/// The gap before a turn's attribution: what a scan finds. Exactly double the breath
/// inside a turn, and a line and a half of body leading, so the boundary is air.
pub const TURN_GAP: f32 = 32.0;
/// The gap between the parts of one turn: one breath, half the air between turns.
/// Less than a body line, so two parts still read as one thought.
pub const PART_GAP: f32 = 16.0;
/// The attribution sits in its body's own margin. Smaller than the leading inside a
/// 12-on-17 name, so the name reads as the turn's first line, not a label in the gap.
pub const ATTR_GAP: f32 = 4.0;
/// How many running rows home shows before its rest is said in one line.
pub const HOME_ROWS: usize = 5;
/// How many waiting rows home holds on the first fold. The waiting rows are taller than
/// the running ones, and the engine's asks have joined them, so the first fold carries
/// five: one ask reading in the company of the plan and the filings.
pub const HOME_WAITING: usize = 5;
/// How many lines of a tool's output stay visible before the rest is said in one count.
pub const TOOL_TAIL: usize = 3;
/// How many citations a proposal shows before the rest waits behind one quiet count. Three
/// is the fold: enough to see the pattern, short enough to keep the ask's rhythm.
pub const EVIDENCE_FOLD: usize = 3;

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
            (ground(), "#17191C"),
            (panel(), "#1D2024"),
            (raised(), "#24272C"),
            (text(), "#FFF5DC"),
            (muted(), "#A29D8F"),
            (accent(), "#F7CA45"),
            (danger(), "#E5484D"),
        ] {
            assert!(
                colour.hex().to_lowercase().starts_with(&named.to_lowercase()),
                "{named} reads back as {}",
                colour.hex()
            );
        }
    }

    /// WCAG relative luminance of an `#rrggbb` string.
    fn luminance(hex: &str) -> f32 {
        let hex = hex.trim_start_matches('#');
        let channel = |at: usize| {
            let value = u8::from_str_radix(&hex[at..at + 2], 16).expect("hex") as f32 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
    }

    /// The contrast ratio between two `#rrggbb` strings, 1:1 up to 21:1.
    fn contrast(a: &str, b: &str) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Every pair the window actually draws, measured. This is the palette's contract: text
    /// and meta ink clear WCAG AA (4.5:1) on every surface they sit on, the accent clears it
    /// on the ground it is drawn against, and nothing puts cream on banana.
    #[test]
    fn every_pair_the_window_draws_clears_contrast() {
        let surfaces = [
            ("ground", "#17191C"),
            ("panel", "#1D2024"),
            ("raised", "#24272C"),
        ];
        for (name, surface) in surfaces {
            let text = contrast("#FFF5DC", surface);
            assert!(text >= 4.5, "text on {name}: {text:.2}");
            let muted = contrast("#A29D8F", surface);
            assert!(muted >= 4.5, "muted on {name}: {muted:.2}");
            let accent = contrast("#F7CA45", surface);
            assert!(accent >= 4.5, "accent on {name}: {accent:.2}");
        }
        // Danger is drawn on the ground and nowhere else: the error strip sits on the page,
        // not on a layer. It clears AA there by a hair (4.50) and fails on a step up, so the
        // measurement stays here as the reason a floating layer never carries error ink.
        assert!(contrast("#E5484D", "#17191C") >= 4.5);
        assert!(
            contrast("#E5484D", "#1D2024") < 4.5,
            "if danger ever clears AA on the panel, this rule can go"
        );
        // A banana fill carries graphite, never cream: cream on banana is the one pair the
        // pack forbids and the measurement says why.
        let on_banana = contrast("#17191C", "#F7CA45");
        assert!(on_banana >= 4.5, "graphite on banana: {on_banana:.2}");
        assert!(
            contrast("#FFF5DC", "#F7CA45") < 4.5,
            "cream on banana must stay below AA, or this rule is stale"
        );
        // The three pack inks against the ground, as the brand states them.
        assert!(contrast("#FFF5DC", "#17191C") > 15.0);
        assert!(contrast("#F7CA45", "#17191C") > 10.0);
        // Elevation is one visible step, and never a jump.
        assert!(contrast("#1D2024", "#17191C") > 1.05);
        assert!(contrast("#24272C", "#1D2024") > 1.05);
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
