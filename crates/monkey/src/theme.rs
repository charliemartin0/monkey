//! The window's paint: Capy's measured dark token ladder — surfaces, text tiers, borders,
//! accents, states, radii, motion and type.
//!
//! Elevation is lightness, nothing else: the app/sidebar ground, the panel that holds the
//! page, the raised step for a field or a card, and the popover that floats above both. One
//! accent, used by the send control, focus rings, active marks and selected rows.
//!
//! The inks are the measured ladder's, exactly: ground `#09090a`, panel `#121213`, raised
//! `#1a1a1b`, popover `#222223`, text `#ebebec`, muted `#a3a3a6`/`#8e8e93`/`#5d5d60`,
//! accent `#456af6`, link ink `#7699fb`, success `#3fb950`, warning `#e8c547`, danger
//! `#e5534b`, info `#4aa3f5`. Every pair the window draws is measured in the tests below,
//! because a palette is a claim about contrast and a claim is worth nothing unmeasured.
//!
//! An accent fill carries white (`#ffffff`, 4.52:1), never `#ebebec` (3.79:1). Links on the
//! dark surfaces use the link ink, not the fill accent (which clears the 3:1 UI bar but not
//! the 4.5:1 text bar on the main surfaces).
//!
//! The type is one family on a set ramp. Every size has a reason and every line height is
//! set, so prose reads at arm's length instead of whatever the glyph box defaults to. UI
//! copy uses Rune's bundled Inter; code keeps the window's mono slot.

use rune::{Color, HelpLook, Shadow};
use rune::tok::Family;
use rune::tok::TextStyle;
use rune::{Curve, Easing, Spring};

fn ink(hex: &str) -> Color {
    rune::color::hex(hex).expect("a palette entry is #rrggbb")
}

// ---- surfaces --------------------------------------------------------------------------

/// The app and sidebar ground: the window itself, and the recessed card surface on the page.
pub fn ground() -> Color {
    ink("#09090a")
}

/// The main pane and content panel.
pub fn panel() -> Color {
    ink("#121213")
}

/// The raised step: fields, the composer, code blocks, raised cards and hover fills.
pub fn raised() -> Color {
    ink("#1a1a1b")
}

/// The floating layer: palette, modal inner and toasts.
pub fn popover() -> Color {
    ink("#222223")
}

/// The fill under a selected row or active tab: the accent at a light step, so the row reads
/// as chosen while text and muted ink stay above AA on it.
pub fn selected() -> Color {
    accent().alpha(0.18)
}

/// The fill under a row the pointer is on: the raised step.
pub fn hover() -> Color {
    raised()
}

/// The text selection highlight behind selected prose: a light accent wash.
pub fn selection() -> Color {
    accent().alpha(0.28)
}

/// Nothing at all, for a mark that is not drawn.
pub fn clear() -> Color {
    Color::TRANSPARENT
}

// ---- text ------------------------------------------------------------------------------

/// Primary ink.
pub fn text() -> Color {
    ink("#ebebec")
}

/// Secondary ink: meta, ids, statuses, the project's name, a reply's author.
pub fn muted() -> Color {
    ink("#a3a3a6")
}

/// The second muted step: quieter metadata, still above AA on the dark surfaces except the
/// popover where it only clears AA for UI marks.
pub fn muted_2() -> Color {
    ink("#8e8e93")
}

/// The third muted step: placeholders and non-essential marks; below AA for small text.
pub fn muted_3() -> Color {
    ink("#5d5d60")
}

/// The label that sits on an accent fill. White clears AA (4.52:1) on `#456af6`; `#ebebec`
/// does not (3.79:1), so an accent fill never carries primary text ink.
pub fn on_accent() -> Color {
    ink("#ffffff")
}

/// Link ink on the dark surfaces: lighter than the fill accent so it clears AA for text.
pub fn link() -> Color {
    ink("#7699fb")
}

// ---- borders ---------------------------------------------------------------------------

/// The hairline: white at nine percent.
pub fn line() -> Color {
    Color::WHITE.alpha(0.09)
}

/// The outline of cards, pills and the floating popover: white at fourteen percent.
pub fn border() -> Color {
    Color::WHITE.alpha(0.14)
}

/// The input outline: white at twenty percent.
pub fn border_strong() -> Color {
    Color::WHITE.alpha(0.20)
}

// ---- accent and states -----------------------------------------------------------------

/// The one accent: send, focus rings, active marks, selected rows and primary buttons.
pub fn accent() -> Color {
    ink("#456af6")
}

/// A passing or added state's ink and edge.
pub fn success() -> Color {
    ink("#3fb950")
}

/// A warning state's ink.
pub fn warning() -> Color {
    ink("#e8c547")
}

/// An error or destructive ink.
pub fn danger() -> Color {
    ink("#e5534b")
}

/// An informational state's ink.
pub fn info() -> Color {
    ink("#4aa3f5")
}

/// The catalogued done purple: the Done state's check ink, the same measured violet the
/// diff syntax sample uses.
pub fn purple() -> Color {
    ink("#b392f0")
}

/// The modal backdrop: black at sixty-five percent.
pub fn overlay() -> Color {
    Color::BLACK.alpha(0.65)
}

// ---- keycaps ---------------------------------------------------------------------------

/// A keycap badge's height: one compact line, tall enough to read as a key and short enough
/// to sit inside a row without pushing it.
pub const KEYCAP_HEIGHT: f32 = 20.0;
/// A keycap's inner horizontal padding.
pub const KEYCAP_PAD_X: f32 = 5.0;
/// A keycap's corner radius: the small step.
pub const KEYCAP_RADIUS: f32 = RADIUS_SM;
/// Points between two keycaps in one chord.
pub const KEYCAP_GAP: f32 = 3.0;
/// Points between a tooltip's words and its first keycap.
pub const KEYCAP_LEAD: f32 = 6.0;

/// The fill under a keycap badge: the raised step over whatever surface carries it.
pub fn keycap_fill() -> Color {
    raised()
}

/// The tooltip look: popover surface, hairline outline, small type, and keycaps drawn on the
/// same raised fill, mono step and small radius as the window's own keycap widget.
pub fn help_look() -> HelpLook {
    HelpLook::system(true)
        .fill(popover())
        .ink(text())
        .ring(1.0, border())
        .radius(RADIUS_CONTROL)
        .padding(8.0, 5.0)
        .font(SMALL)
        .gap(6.0)
        .keycaps(keycap_fill(), text(), KEYCAP, false)
        .keycap_shape(KEYCAP_HEIGHT, KEYCAP_PAD_X, KEYCAP_RADIUS, KEYCAP_GAP, KEYCAP_LEAD)
        .shadows(overlay_shadow())
}

// ---- diff viewer -----------------------------------------------------------------------

/// Added-line surface: the green-tinted dark step.
pub fn diff_added() -> Color {
    ink("#212721")
}

/// The edge beside an added line, and the added sign ink.
pub fn diff_added_edge() -> Color {
    success()
}

/// Removed-line surface: danger at a quiet step over the dark ground.
pub fn diff_removed() -> Color {
    danger().alpha(0.16)
}

/// The edge beside a removed line, and the removed sign ink.
pub fn diff_removed_edge() -> Color {
    danger()
}

/// Diff line numbers: the catalogued muted ink.
pub fn diff_number() -> Color {
    ink("#6a737d")
}

/// Code syntax from the measured diff sample: teal.
pub fn syntax_teal() -> Color {
    ink("#5ab7ae")
}

/// Code syntax from the measured diff sample: violet.
pub fn syntax_violet() -> Color {
    ink("#b392f0")
}

/// Code syntax from the measured diff sample: pink.
pub fn syntax_pink() -> Color {
    ink("#f97583")
}

/// Code syntax from the measured diff sample: muted comments.
pub fn syntax_muted() -> Color {
    ink("#6a737d")
}

// ---- shadows ---------------------------------------------------------------------------

/// The card elevation: a light half-pixel ring and a short soft drop.
pub fn card_shadow() -> [Shadow; 2] {
    [
        Shadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: 0.5,
            color: Color::WHITE.alpha(0.07),
            inset: false,
        },
        Shadow {
            x: 0.0,
            y: 1.0,
            blur: 2.0,
            spread: 0.0,
            color: Color::BLACK.alpha(0.3),
            inset: false,
        },
    ]
}

/// The overlay elevation: a border-2 half-pixel ring and a deep soft drop.
pub fn overlay_shadow() -> [Shadow; 2] {
    [
        Shadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: 0.5,
            color: border(),
            inset: false,
        },
        Shadow {
            x: 0.0,
            y: 8.0,
            blur: 24.0,
            spread: 0.0,
            color: Color::BLACK.alpha(0.5),
            inset: false,
        },
    ]
}

// ---- motion ----------------------------------------------------------------------------

/// Fast motion: 150 ms.
pub const FAST_MS: f32 = 150.0;
/// Base motion: 200 ms.
pub const BASE_MS: f32 = 200.0;
/// Fast motion in seconds, the unit Rune's curves take.
pub const DURATION_FAST: f32 = FAST_MS / 1000.0;
/// Base motion in seconds, the unit Rune's curves take.
pub const DURATION_BASE: f32 = BASE_MS / 1000.0;
/// The ladder's ease-out quint: `cubic-bezier(.23,1,.32,1)`.
pub const EASE_OUT_QUINT: Easing = Easing::cubic(0.23, 1.0, 0.32, 1.0);
/// A timed fast move on the ladder's curve.
pub const MOTION_FAST: Curve = Curve::tween(DURATION_FAST, EASE_OUT_QUINT);
/// A timed base move on the ladder's curve.
pub const MOTION_BASE: Curve = Curve::tween(DURATION_BASE, EASE_OUT_QUINT);
/// Rune's `El::motion` and `fold_glide` take a spring, not a timed curve: the fast duration
/// with no bounce is the closest match.
pub const SPRING_FAST: Spring = Spring::new(DURATION_FAST, 0.0);
/// The base-duration spring for disclosures and folds.
pub const SPRING_BASE: Spring = Spring::new(DURATION_BASE, 0.0);

// ---- the type --------------------------------------------------------------------------

const SANS: Family = Family::Named("Inter");
const MONO: Family = Family::Mono;

/// Body text: 14 on 22 — a line and a half of leading, set rather than inherited.
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0).family(SANS).lh(22.0);
/// The step above every other line: one page's title, the issue's title. 22/560 on 30.
pub const TITLE: TextStyle = TextStyle::new(22.0, 560.0).family(SANS).lh(30.0);
/// A heading inside prose and a card/section title: 15/560 on 22.
pub const HEADING: TextStyle = TextStyle::new(15.0, 560.0).family(SANS).lh(22.0);
/// An active question on a Home decision card: 15/600 on 22 — the one line that asks.
pub const QUESTION: TextStyle = TextStyle::new(15.0, 600.0).family(SANS).lh(22.0);
/// A Home section heading: 18/600 on 24 — the band above the decisions or results it names.
pub const SECTION: TextStyle = TextStyle::new(18.0, 600.0).family(SANS).lh(24.0);
/// A control, a composer's placeholder, a row title: 13/500 on 18.
pub const LABEL: TextStyle = TextStyle::new(13.0, 500.0).family(SANS).lh(18.0);
/// Meta: an author's name, a section word, a hint: 12/400 on 17.
pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0).family(SANS).lh(17.0);
/// The person's attribution: the same size as a name, the heavier weight, so "You" reads
/// as who is speaking and not as a caption.
pub const YOU: TextStyle = TextStyle::new(12.0, 600.0).family(SANS).lh(17.0);
/// Code, whether fenced or degraded from a diagram: 12 on 18, the mono family the app carries.
pub const CODE: TextStyle = TextStyle::new(12.0, 400.0).family(MONO).lh(18.0);
/// A section word: 12/500 with a small tracking step, so a caption reads apart from a body line.
pub const CAPTION: TextStyle = TextStyle::new(12.0, 500.0).family(SANS).lh(17.0).tracking(0.4);
/// A keycap's label: 11/500 mono with tight tracking, the small key step.
pub const KEYCAP: TextStyle = TextStyle::new(11.0, 500.0).family(MONO).lh(14.0).tracking(0.2);
/// A trace row's label: 13/500 on 20, the catalogue's trace-row step.
pub const TRACE: TextStyle = TextStyle::new(13.0, 500.0).family(SANS).lh(20.0);
/// Expanded thought prose: 13/400 on 21, muted and comfortable under its row.
pub const THOUGHT: TextStyle = TextStyle::new(13.0, 400.0).family(SANS).lh(21.0);
/// A body line with unread emphasis: 14/600 on 22, so an unread title reads louder.
pub const BODY_STRONG: TextStyle = TextStyle::new(14.0, 600.0).family(SANS).lh(22.0);
/// A control label with unread emphasis: 13/600 on 18, used where a listed thread is unread.
pub const LABEL_STRONG: TextStyle = TextStyle::new(13.0, 600.0).family(SANS).lh(18.0);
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

// ---- the radii -------------------------------------------------------------------------

/// The small radius: inline chips and compact rows.
pub const RADIUS_SM: f32 = 4.0;
/// A control's corners: buttons and pickers sit on the 6 step.
pub const RADIUS_CONTROL: f32 = 6.0;
/// A card, floating popover or modal's corners: the 10 step.
pub const RADIUS_CARD: f32 = 10.0;
/// The composer field's corners: the 10 step.
pub const RADIUS_FIELD: f32 = 10.0;
/// The composer box's outer corners: the catalog's 12 step.
pub const RADIUS_COMPOSER: f32 = 12.0;
/// A pill or icon chip: fully rounded.
pub const RADIUS_PILL: f32 = 999.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_is_the_hex_it_names() {
        for (colour, named) in [
            (ground(), "#09090a"),
            (panel(), "#121213"),
            (raised(), "#1a1a1b"),
            (popover(), "#222223"),
            (text(), "#ebebec"),
            (muted(), "#a3a3a6"),
            (muted_2(), "#8e8e93"),
            (muted_3(), "#5d5d60"),
            (on_accent(), "#ffffff"),
            (link(), "#7699fb"),
            (accent(), "#456af6"),
            (success(), "#3fb950"),
            (warning(), "#e8c547"),
            (danger(), "#e5534b"),
            (info(), "#4aa3f5"),
            (purple(), "#b392f0"),
            (diff_added(), "#212721"),
            (diff_number(), "#6a737d"),
            (syntax_teal(), "#5ab7ae"),
            (syntax_violet(), "#b392f0"),
            (syntax_pink(), "#f97583"),
            (syntax_muted(), "#6a737d"),
        ] {
            let hex = colour.hex().to_lowercase();
            assert!(
                hex.starts_with(named),
                "{named} reads back as {hex}"
            );
            assert_eq!(colour.a, 1.0, "{named} is opaque");
        }
        assert_eq!(line().a, 0.09);
        assert_eq!(border().a, 0.14);
        assert_eq!(border_strong().a, 0.20);
        assert_eq!(selected().a, 0.18);
        assert_eq!(overlay().a, 0.65);
        assert_eq!(diff_removed().a, 0.16);
        assert_eq!(hover().hex(), raised().hex());
        assert_eq!(clear(), Color::TRANSPARENT);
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

    fn channels(hex: &str) -> [u8; 3] {
        let hex = hex.trim_start_matches('#');
        [
            u8::from_str_radix(&hex[0..2], 16).expect("hex"),
            u8::from_str_radix(&hex[2..4], 16).expect("hex"),
            u8::from_str_radix(&hex[4..6], 16).expect("hex"),
        ]
    }

    fn blend(fg: &str, bg: &str, alpha: f32) -> String {
        let (fg, bg) = (channels(fg), channels(bg));
        let out: Vec<u8> = (0..3)
            .map(|i| (fg[i] as f32 * alpha + bg[i] as f32 * (1.0 - alpha)).round() as u8)
            .collect();
        format!("#{:02x}{:02x}{:02x}", out[0], out[1], out[2])
    }

    /// Every pair the window actually draws, measured. Text and meta ink clear WCAG AA
    /// (4.5:1) on every surface they sit on; the accent clears the 3:1 UI bar on every
    /// surface; white on the accent fill clears AA and primary text on it does not.
    #[test]
    fn every_pair_the_window_draws_clears_contrast() {
        let surfaces = [
            ("ground", "#09090a"),
            ("panel", "#121213"),
            ("raised", "#1a1a1b"),
            ("popover", "#222223"),
        ];
        for (name, surface) in surfaces {
            let text = contrast("#ebebec", surface);
            assert!(text >= 4.5, "text on {name}: {text:.2}");
            let muted = contrast("#a3a3a6", surface);
            assert!(muted >= 4.5, "muted on {name}: {muted:.2}");
            let second = contrast("#8e8e93", surface);
            assert!(second >= 4.5, "muted 2 on {name}: {second:.2}");
            let link = contrast("#7699fb", surface);
            assert!(link >= 4.5, "link on {name}: {link:.2}");
            let success = contrast("#3fb950", surface);
            assert!(success >= 4.5, "success on {name}: {success:.2}");
            let warning = contrast("#e8c547", surface);
            assert!(warning >= 4.5, "warning on {name}: {warning:.2}");
            let info = contrast("#4aa3f5", surface);
            assert!(info >= 4.5, "info on {name}: {info:.2}");
            let purple = contrast("#b392f0", surface);
            assert!(purple >= 4.5, "purple on {name}: {purple:.2}");
            let accent = contrast("#456af6", surface);
            assert!(accent >= 3.0, "accent UI mark on {name}: {accent:.2}");
            let accent_text = contrast("#456af6", surface);
            assert!(
                accent_text < 4.5,
                "if accent ink clears AA as text on {name}, links may use it"
            );
            let danger = contrast("#e5534b", surface);
            if name == "popover" {
                assert!(danger < 4.5, "danger on popover must stay below AA, or this rule is stale");
            } else {
                assert!(danger >= 4.5, "danger on {name}: {danger:.2}");
            }
        }
        // The third muted step is for non-essential marks, not readable text.
        assert!(contrast("#5d5d60", "#121213") < 4.5);
        // A white label on an accent fill clears AA; primary text ink does not.
        let on_accent = contrast("#ffffff", "#456af6");
        assert!(on_accent >= 4.5, "white on accent: {on_accent:.2}");
        assert!(
            contrast("#ebebec", "#456af6") < 4.5,
            "primary ink on accent must stay below AA, or this rule is stale"
        );
        // A selected row carries the accent wash; text and muted ink still clear AA on it.
        for (name, surface) in surfaces {
            let selected = blend("#456af6", surface, 0.18);
            let text = contrast("#ebebec", &selected);
            assert!(text >= 4.5, "text on selected {name}: {text:.2}");
            let muted = contrast("#a3a3a6", &selected);
            assert!(muted >= 4.5, "muted on selected {name}: {muted:.2}");
            let selection = blend("#456af6", surface, 0.28);
            let text = contrast("#ebebec", &selection);
            assert!(text >= 4.5, "text on selection {name}: {text:.2}");
        }
        // Diff surfaces: added text and the syntax sample clear AA; line numbers follow the
        // catalogued muted ink and sit below AA, so they stay supplementary metadata.
        assert!(contrast("#ebebec", "#212721") >= 4.5);
        assert!(contrast("#a3a3a6", "#212721") >= 4.5);
        for syntax in ["#5ab7ae", "#b392f0", "#f97583"] {
            let ratio = contrast(syntax, "#212721");
            assert!(ratio >= 4.5, "syntax {syntax} on added: {ratio:.2}");
        }
        assert!(contrast("#6a737d", "#212721") < 4.5, "line numbers are supplementary");
        // Elevation is one visible step, and never a jump.
        assert!(contrast("#121213", "#09090a") > 1.05);
        assert!(contrast("#1a1a1b", "#121213") > 1.05);
        assert!(contrast("#222223", "#1a1a1b") > 1.05);
    }

    #[test]
    fn elevation_is_lightness_and_the_borders_step_up() {
        assert!(ground().luminance() < panel().luminance());
        assert!(panel().luminance() < raised().luminance());
        assert!(raised().luminance() < popover().luminance());
        assert_eq!(hover().hex(), raised().hex(), "hover is the raised step");
        assert!(line().a < border().a, "hairline is quieter than a card border");
        assert!(border().a < border_strong().a, "card border is quieter than an input outline");
        assert_eq!(RADIUS_SM, 4.0);
        assert_eq!(RADIUS_CONTROL, 6.0);
        assert_eq!(RADIUS_CARD, 10.0);
        assert_eq!(RADIUS_FIELD, 10.0);
        assert_eq!(RADIUS_COMPOSER, 12.0);
        const { assert!(RADIUS_PILL > RADIUS_CARD, "pills are fully rounded") };
    }

    #[test]
    fn motion_is_the_ladder_durations_and_curve() {
        assert_eq!(FAST_MS, 150.0);
        assert_eq!(BASE_MS, 200.0);
        assert_eq!(DURATION_FAST, 0.15);
        assert_eq!(DURATION_BASE, 0.20);
        assert_eq!(EASE_OUT_QUINT, Easing::cubic(0.23, 1.0, 0.32, 1.0));
        assert_eq!(MOTION_FAST, Curve::tween(0.15, EASE_OUT_QUINT));
        assert_eq!(MOTION_BASE, Curve::tween(0.20, EASE_OUT_QUINT));
        assert_eq!(SPRING_FAST, Spring::new(0.15, 0.0));
        assert_eq!(SPRING_BASE, Spring::new(0.20, 0.0));
    }

    #[test]
    fn the_type_is_inter_with_its_line_heights_set() {
        assert_eq!(BODY.size, 14.0);
        assert_eq!(BODY.weight, 400.0);
        assert_eq!(SMALL.size, 12.0);
        assert_eq!(TITLE.size, 22.0);
        assert_eq!(TITLE.weight, 560.0);
        assert_eq!(HEADING.size, 15.0);
        assert_eq!(HEADING.weight, 560.0);
        assert_eq!(QUESTION.size, 15.0);
        assert_eq!(QUESTION.weight, 600.0);
        assert_eq!(SECTION.size, 18.0);
        assert_eq!(SECTION.weight, 600.0);
        assert_eq!(LABEL.size, 13.0);
        assert_eq!(BODY.line_height, 22.0, "body prose is led, not defaulted");
        assert_eq!(TITLE.line_height, 30.0);
        assert_eq!(CODE.line_height, 18.0);
        assert!(matches!(BODY.family, Family::Named("Inter")));
        assert!(matches!(TITLE.family, Family::Named("Inter")));
        assert!(matches!(CODE.family, Family::Mono));
    }

    #[test]
    fn shadows_are_the_measured_elevations() {
        let [ring, drop] = card_shadow();
        assert_eq!((ring.y, ring.blur, ring.spread), (0.0, 0.0, 0.5));
        assert_eq!(ring.color.a, 0.07);
        assert_eq!((drop.y, drop.blur, drop.spread), (1.0, 2.0, 0.0));
        assert_eq!(drop.color.a, 0.3);
        let [ring, drop] = overlay_shadow();
        assert_eq!((ring.y, ring.blur, ring.spread), (0.0, 0.0, 0.5));
        assert_eq!(ring.color.a, 0.14);
        assert_eq!((drop.y, drop.blur, drop.spread), (8.0, 24.0, 0.0));
        assert_eq!(drop.color.a, 0.5);
    }

    #[test]
    fn keycaps_sit_on_the_raised_step_with_the_mono_small_step() {
        assert_eq!(KEYCAP_HEIGHT, 20.0);
        assert_eq!(KEYCAP_PAD_X, 5.0);
        assert_eq!(KEYCAP_RADIUS, RADIUS_SM);
        assert_eq!(KEYCAP_GAP, 3.0);
        assert_eq!(KEYCAP_LEAD, 6.0);
        assert_eq!(keycap_fill().hex(), raised().hex(), "a keycap is the raised step");
        assert_eq!(KEYCAP.size, 11.0);
        assert_eq!(KEYCAP.weight, 500.0);
        assert!(matches!(KEYCAP.family, Family::Mono));
        assert_eq!(KEYCAP.tracking, 0.2);
        assert!(contrast("#ebebec", "#1a1a1b") >= 4.5, "a keycap label clears AA on its fill");
    }
}
