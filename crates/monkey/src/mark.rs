//! The mark: the monkey over its terminal, and the wordmark, drawn as paths.
//!
//! Nothing here is a bitmap and nothing here needs a font: the source of truth is the
//! approved reference board, and every curve below is a polygon or a stroke in a 100-unit
//! box that scales to whatever size the caller asks for. The window uses the compact mark at
//! the top of the rail; the larger mark is the empty state's; the wordmark is paths too, so a
//! machine with a different sans installed still draws the product's name.
//!
//! Two inks are fixed by the brand: banana is the terminal's outline and the prompt, and the
//! monkey is the surface's own text ink (cream on the graphite ground, graphite on cream).

use rune::{Color, El, Shape, canvas_with};

use crate::theme;

/// A point in the mark's own 100-unit box.
type P = [f32; 2];

/// One circle as a closed polygon: the primitive almost everything here is made of.
fn disc(centre: P, radius: f32, steps: usize) -> Vec<P> {
    (0..steps)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / steps as f32;
            [
                centre[0] + radius * angle.cos(),
                centre[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// An ellipse as a closed polygon: the muzzle is wider than it is tall.
fn ellipse(centre: P, rx: f32, ry: f32, steps: usize) -> Vec<P> {
    (0..steps)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / steps as f32;
            [centre[0] + rx * angle.cos(), centre[1] + ry * angle.sin()]
        })
        .collect()
}

/// An arc walked from one angle to another: a closed eye, a smile.
fn arc(centre: P, radius: f32, from: f32, to: f32, steps: usize) -> Vec<P> {
    (0..=steps)
        .map(|step| {
            let angle = from + (to - from) * step as f32 / steps as f32;
            [
                centre[0] + radius * angle.cos(),
                centre[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// A rounded rectangle as a polygon: the four corners turned with `steps` points each.
fn rounded_rect(x: f32, y: f32, w: f32, h: f32, radius: f32, steps: usize) -> Vec<P> {
    let r = radius.min(w * 0.5).min(h * 0.5);
    let corners = [
        (x + w - r, y + r, -std::f32::consts::FRAC_PI_2),
        (x + w - r, y + h - r, 0.0),
        (x + r, y + h - r, std::f32::consts::FRAC_PI_2),
        (x + r, y + r, std::f32::consts::PI),
    ];
    let mut points = Vec::new();
    for (cx, cy, start) in corners {
        for step in 0..=steps {
            let angle = start + std::f32::consts::FRAC_PI_2 * step as f32 / steps as f32;
            points.push([cx + r * angle.cos(), cy + r * angle.sin()]);
        }
    }
    points
}

/// Which side of the exchange the mark is drawn on. The brand fixes both: cream monkey on
/// graphite, graphite monkey on cream, banana outline either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Ground,
    Cream,
}

impl Surface {
    /// The monkey: the surface's own text ink, so the head reads as a hole in a silhouette on
    /// one side and as a print on the other.
    fn ink(self) -> Color {
        match self {
            Surface::Ground => theme::text(),
            Surface::Cream => theme::ground(),
        }
    }

    /// The eyes and the smile: the ink the face's own surface carries, so the features are cut
    /// out of the monkey on the ground and printed on it on cream.
    fn features(self) -> Color {
        match self {
            Surface::Ground => theme::ground(),
            Surface::Cream => theme::text(),
        }
    }

    /// The terminal's inside: always the ground, so the box reads as a cut-out on both
    /// surfaces — a console, not a panel.
    fn inside(self) -> Color {
        theme::ground()
    }
}

/// The compact mark: the monkey over its terminal, in a square. This is the window's mark —
/// the top of the rail — and the same geometry serves the empty state larger.
pub fn compact(size: f32, surface: Surface) -> El {
    let ink = surface.ink();
    let box_fill = surface.inside();
    let feature = surface.features();
    let accent = theme::accent();
    canvas_with(move |live, _scale| {
        let unit = live[0].min(live[1]) / 100.0;
        let at = |p: P| [p[0] * unit, p[1] * unit];
        let scaled = |points: Vec<P>| points.into_iter().map(at).collect::<Vec<P>>();
        let mut shape = Shape::new();

        // The ears first, so the head covers their inner edge: rings as wide as the terminal's
        // outline, standing clear of the face on both sides.
        for ear in [[21.0, 40.0], [79.0, 40.0]] {
            shape = shape.fill(scaled(disc(ear, 14.5, 44)), ink);
        }
        for ear in [[21.0, 40.0], [79.0, 40.0]] {
            shape = shape.fill(scaled(disc(ear, 7.0, 34)), box_fill);
        }

        // The head: round, and the tuft that keeps it a monkey rather than a bear — soft
        // points leaning right, never a spike.
        shape = shape.fill(scaled(disc([50.0, 35.0], 23.0, 72)), ink);
        shape = shape.fill(
            scaled(vec![
                [44.0, 15.0],
                [44.5, 7.5],
                [49.0, 11.0],
                [52.5, 5.5],
                [55.0, 12.0],
                [59.0, 10.0],
                [58.0, 16.0],
            ]),
            ink,
        );

        // Two closed, happy eyes: arcs of the surface's own ink, bulging up.
        for centre in [[41.0, 33.0], [59.0, 33.0]] {
            shape = shape.stroke(
                scaled(arc(
                    centre,
                    6.8,
                    std::f32::consts::PI * 1.08,
                    std::f32::consts::PI * 1.92,
                    16,
                )),
                3.4 * unit,
                feature,
            );
        }
        // The muzzle: a rounded snout in the face's ink with the smile printed on it.
        shape = shape.fill(scaled(ellipse([50.0, 41.0], 12.5, 9.5, 48)), ink);
        shape = shape.stroke(
            scaled(arc(
                [50.0, 39.5],
                7.6,
                std::f32::consts::PI * 1.10,
                std::f32::consts::PI * 1.90,
                18,
            )),
            3.2 * unit,
            feature,
        );

        // The terminal: a banana outline with the ground inside, so the box reads as a frame
        // rather than a filled panel.
        shape = shape.fill(scaled(rounded_rect(18.0, 55.0, 64.0, 35.0, 10.0, 6)), accent);
        shape = shape.fill(scaled(rounded_rect(24.0, 61.0, 52.0, 23.0, 6.0, 6)), box_fill);

        // The prompt: a banana chevron and the underscore beside it.
        shape = shape.stroke(
            scaled(vec![[35.0, 66.0], [42.0, 72.0], [35.0, 78.0]]),
            4.6 * unit,
            accent,
        );
        shape = shape.fill(scaled(rounded_rect(47.0, 75.0, 13.0, 4.6, 2.3, 5)), accent);

        // The paws last: two rounded hands resting over the terminal's lid, cut in the
        // surface's own ink so they read as hands on the case rather than part of the face.
        for x in [24.5, 55.5] {
            shape = shape.fill(scaled(rounded_rect(x, 48.5, 20.0, 14.0, 6.0, 6)), ink);
        }
        shape
    })
    .key("mark")
    .w(size)
    .h(size)
    .shrink()
}

/// The wordmark, `monkey`, as paths: a heavy rounded sans built from strokes with round caps
/// and joins, at the weight the pack draws. No font is asked for, so the product's name is the
/// same on every machine.
pub fn wordmark(height: f32, ink: Color) -> El {
    // Each glyph is a stroke path in a 100-unit-tall box at the pack's weight: a stem is 24
    // units, which is what makes it read as a heavy rounded face rather than a line. The
    // advances are set by hand so the letters sit as close as the pack's do.
    let stem = 24.0;
    canvas_with(move |live, _scale| {
        let unit = live[1] / 100.0;
        let width = stem * unit;
        let mut shape = Shape::new();
        let pen = |points: &[(f32, f32)], shape: Shape| -> Shape {
            let scaled: Vec<P> = points.iter().map(|p| [p.0 * unit, p.1 * unit]).collect();
            shape.stroke(scaled, width, ink)
        };
        // m — three stems and two shoulders of one shape, both springing from the same height:
        // the evenness is what reads as the pack's heavier, rounder arch.
        shape = pen(
            &[
                (12.0, 78.0),
                (12.0, 30.0),
                (24.0, 21.0),
                (36.0, 21.0),
                (42.0, 30.0),
                (42.0, 78.0),
            ],
            shape,
        );
        shape = pen(
            &[
                (42.0, 30.0),
                (54.0, 21.0),
                (66.0, 21.0),
                (72.0, 30.0),
                (72.0, 78.0),
            ],
            shape,
        );
        // o — a circle with its counter punched out.
        shape = shape.fill(
            (0..56)
                .map(|step| {
                    let angle = std::f32::consts::TAU * step as f32 / 56.0;
                    [
                        (106.0 + 26.0 * angle.cos()) * unit,
                        (50.0 + 28.0 * angle.sin()) * unit,
                    ]
                })
                .collect::<Vec<P>>(),
            ink,
        );
        shape = shape.fill(
            (0..56)
                .map(|step| {
                    let angle = std::f32::consts::TAU * step as f32 / 56.0;
                    [
                        (106.0 + 10.0 * angle.cos()) * unit,
                        (50.0 + 11.0 * angle.sin()) * unit,
                    ]
                })
                .collect::<Vec<P>>(),
            theme::ground(),
        );
        // n — a stem and one shoulder.
        shape = pen(&[(146.0, 78.0), (146.0, 22.0)], shape);
        shape = pen(&[(146.0, 30.0), (163.0, 18.0), (180.0, 30.0), (180.0, 78.0)], shape);
        // k — one stem, the arm and the leg leaving it from the same point at mid-height, so
        // the joint is a round meeting rather than a mitre.
        shape = pen(&[(204.0, 8.0), (204.0, 78.0)], shape);
        shape = pen(&[(207.0, 46.0), (232.0, 20.0)], shape);
        shape = pen(&[(207.0, 46.0), (234.0, 78.0)], shape);
        // e — a crossbar and an open bowl.
        shape = pen(&[(252.0, 46.0), (296.0, 46.0)], shape);
        shape = pen(
            &[
                (296.0, 46.0),
                (292.0, 30.0),
                (280.0, 18.0),
                (264.0, 24.0),
                (253.0, 46.0),
                (258.0, 68.0),
                (272.0, 79.0),
                (292.0, 74.0),
            ],
            shape,
        );
        // y — two arms into one straight descender with a flat foot, the way the reference
        // draws it: no curl.
        shape = pen(&[(312.0, 20.0), (334.0, 54.0)], shape);
        shape = pen(&[(356.0, 20.0), (324.0, 92.0)], shape);
        shape
    })
    .key("wordmark")
    .w(height * 3.92)
    .h(height)
    .shrink()
}
