//! The mark: the monkey over its terminal, and the wordmark, drawn as paths.
//!
//! Nothing here is a bitmap and nothing here needs a font: the source of truth is the
//! approved reference board, and every curve below is a polygon or a stroke in a 100-unit
//! box that scales to whatever size the caller asks for. The window uses the compact mark at
//! the top of the rail; the larger mark is the empty state's; the wordmark is paths too, so a
//! machine with a different sans installed still draws the product's name.
//!
//! Two inks are fixed by the brand: the accent draws the terminal's outline and the prompt, and
//! the monkey is the surface's own text ink (text on the ground, ground on the light surface).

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

/// Which side of the exchange the mark is drawn on. The brand fixes both: text monkey on the
/// ground, ground monkey on the light surface, accent outline either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Ground,
    Light,
}

impl Surface {
    /// The monkey: the surface's own text ink, so the head reads as a hole in a silhouette on
    /// one side and as a print on the other.
    fn ink(self) -> Color {
        match self {
            Surface::Ground => theme::text(),
            Surface::Light => theme::ground(),
        }
    }

    /// The eyes and the smile: the ink the face's own surface carries, so the features are cut
    /// out of the monkey on the ground and printed on it on the light surface.
    fn features(self) -> Color {
        match self {
            Surface::Ground => theme::ground(),
            Surface::Light => theme::text(),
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

        // The terminal: an accent outline with the ground inside, so the box reads as a frame
        // rather than a filled panel.
        shape = shape.fill(scaled(rounded_rect(18.0, 55.0, 64.0, 35.0, 10.0, 6)), accent);
        shape = shape.fill(scaled(rounded_rect(24.0, 61.0, 52.0, 23.0, 6.0, 6)), box_fill);

        // The prompt: an accent chevron and the underscore beside it.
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

/// The approved wordmark, traced from the reference board as filled paths.
pub fn wordmark(height: f32, ink: Color) -> El {
    canvas_with(move |live, _scale| {
        let unit = live[1] / 151.0;
        let mut shape = Shape::new();
        shape = shape.fill(
            vec![
                [565.0 * unit, 39.0 * unit],
                [563.0 * unit, 42.0 * unit],
                [563.0 * unit, 46.0 * unit],
                [564.0 * unit, 47.0 * unit],
                [564.0 * unit, 49.0 * unit],
                [566.0 * unit, 53.0 * unit],
                [568.0 * unit, 55.0 * unit],
                [573.0 * unit, 66.0 * unit],
                [575.0 * unit, 68.0 * unit],
                [593.0 * unit, 105.0 * unit],
                [595.0 * unit, 107.0 * unit],
                [600.0 * unit, 117.0 * unit],
                [600.0 * unit, 121.0 * unit],
                [589.0 * unit, 142.0 * unit],
                [589.0 * unit, 146.0 * unit],
                [591.0 * unit, 149.0 * unit],
                [593.0 * unit, 149.0 * unit],
                [594.0 * unit, 150.0 * unit],
                [596.0 * unit, 149.0 * unit],
                [600.0 * unit, 149.0 * unit],
                [601.0 * unit, 150.0 * unit],
                [614.0 * unit, 150.0 * unit],
                [615.0 * unit, 149.0 * unit],
                [618.0 * unit, 149.0 * unit],
                [622.0 * unit, 145.0 * unit],
                [635.0 * unit, 119.0 * unit],
                [635.0 * unit, 117.0 * unit],
                [655.0 * unit, 78.0 * unit],
                [655.0 * unit, 76.0 * unit],
                [658.0 * unit, 72.0 * unit],
                [658.0 * unit, 70.0 * unit],
                [670.0 * unit, 46.0 * unit],
                [670.0 * unit, 42.0 * unit],
                [666.0 * unit, 38.0 * unit],
                [641.0 * unit, 38.0 * unit],
                [637.0 * unit, 40.0 * unit],
                [631.0 * unit, 52.0 * unit],
                [631.0 * unit, 54.0 * unit],
                [627.0 * unit, 61.0 * unit],
                [627.0 * unit, 63.0 * unit],
                [623.0 * unit, 70.0 * unit],
                [623.0 * unit, 72.0 * unit],
                [619.0 * unit, 80.0 * unit],
                [617.0 * unit, 82.0 * unit],
                [597.0 * unit, 42.0 * unit],
                [595.0 * unit, 40.0 * unit],
                [591.0 * unit, 39.0 * unit],
                [590.0 * unit, 38.0 * unit],
                [568.0 * unit, 38.0 * unit],
                [567.0 * unit, 39.0 * unit],
            ],
            ink,
        );
        shape = shape.fill(
            vec![
                [2.0 * unit, 41.0 * unit],
                [1.0 * unit, 45.0 * unit],
                [0.0 * unit, 46.0 * unit],
                [0.0 * unit, 49.0 * unit],
                [1.0 * unit, 50.0 * unit],
                [1.0 * unit, 123.0 * unit],
                [2.0 * unit, 124.0 * unit],
                [2.0 * unit, 126.0 * unit],
                [5.0 * unit, 129.0 * unit],
                [7.0 * unit, 129.0 * unit],
                [8.0 * unit, 130.0 * unit],
                [26.0 * unit, 130.0 * unit],
                [27.0 * unit, 129.0 * unit],
                [30.0 * unit, 129.0 * unit],
                [33.0 * unit, 126.0 * unit],
                [33.0 * unit, 79.0 * unit],
                [34.0 * unit, 78.0 * unit],
                [34.0 * unit, 76.0 * unit],
                [36.0 * unit, 72.0 * unit],
                [40.0 * unit, 68.0 * unit],
                [42.0 * unit, 68.0 * unit],
                [43.0 * unit, 67.0 * unit],
                [48.0 * unit, 67.0 * unit],
                [50.0 * unit, 68.0 * unit],
                [55.0 * unit, 73.0 * unit],
                [56.0 * unit, 75.0 * unit],
                [56.0 * unit, 78.0 * unit],
                [57.0 * unit, 79.0 * unit],
                [57.0 * unit, 125.0 * unit],
                [60.0 * unit, 129.0 * unit],
                [62.0 * unit, 129.0 * unit],
                [63.0 * unit, 130.0 * unit],
                [82.0 * unit, 130.0 * unit],
                [83.0 * unit, 129.0 * unit],
                [87.0 * unit, 128.0 * unit],
                [88.0 * unit, 126.0 * unit],
                [88.0 * unit, 79.0 * unit],
                [89.0 * unit, 78.0 * unit],
                [89.0 * unit, 75.0 * unit],
                [90.0 * unit, 73.0 * unit],
                [94.0 * unit, 69.0 * unit],
                [96.0 * unit, 68.0 * unit],
                [104.0 * unit, 68.0 * unit],
                [106.0 * unit, 69.0 * unit],
                [110.0 * unit, 73.0 * unit],
                [111.0 * unit, 77.0 * unit],
                [112.0 * unit, 78.0 * unit],
                [112.0 * unit, 124.0 * unit],
                [113.0 * unit, 125.0 * unit],
                [113.0 * unit, 127.0 * unit],
                [115.0 * unit, 129.0 * unit],
                [117.0 * unit, 129.0 * unit],
                [118.0 * unit, 130.0 * unit],
                [139.0 * unit, 130.0 * unit],
                [143.0 * unit, 127.0 * unit],
                [144.0 * unit, 125.0 * unit],
                [144.0 * unit, 69.0 * unit],
                [143.0 * unit, 68.0 * unit],
                [143.0 * unit, 63.0 * unit],
                [142.0 * unit, 62.0 * unit],
                [141.0 * unit, 57.0 * unit],
                [138.0 * unit, 51.0 * unit],
                [131.0 * unit, 44.0 * unit],
                [123.0 * unit, 40.0 * unit],
                [120.0 * unit, 40.0 * unit],
                [119.0 * unit, 39.0 * unit],
                [115.0 * unit, 39.0 * unit],
                [114.0 * unit, 38.0 * unit],
                [106.0 * unit, 38.0 * unit],
                [105.0 * unit, 39.0 * unit],
                [100.0 * unit, 39.0 * unit],
                [94.0 * unit, 42.0 * unit],
                [92.0 * unit, 42.0 * unit],
                [83.0 * unit, 50.0 * unit],
                [82.0 * unit, 50.0 * unit],
                [73.0 * unit, 42.0 * unit],
                [69.0 * unit, 40.0 * unit],
                [67.0 * unit, 40.0 * unit],
                [66.0 * unit, 39.0 * unit],
                [63.0 * unit, 39.0 * unit],
                [62.0 * unit, 38.0 * unit],
                [47.0 * unit, 38.0 * unit],
                [46.0 * unit, 39.0 * unit],
                [44.0 * unit, 39.0 * unit],
                [43.0 * unit, 40.0 * unit],
                [39.0 * unit, 41.0 * unit],
                [32.0 * unit, 47.0 * unit],
                [31.0 * unit, 46.0 * unit],
                [30.0 * unit, 42.0 * unit],
                [26.0 * unit, 39.0 * unit],
                [5.0 * unit, 39.0 * unit],
                [3.0 * unit, 41.0 * unit],
            ],
            ink,
        );
        shape = shape.fill(
            vec![
                [345.0 * unit, 46.0 * unit],
                [344.0 * unit, 46.0 * unit],
                [341.0 * unit, 43.0 * unit],
                [333.0 * unit, 39.0 * unit],
                [331.0 * unit, 39.0 * unit],
                [330.0 * unit, 38.0 * unit],
                [326.0 * unit, 38.0 * unit],
                [325.0 * unit, 37.0 * unit],
                [312.0 * unit, 37.0 * unit],
                [311.0 * unit, 38.0 * unit],
                [308.0 * unit, 38.0 * unit],
                [307.0 * unit, 39.0 * unit],
                [305.0 * unit, 39.0 * unit],
                [304.0 * unit, 40.0 * unit],
                [300.0 * unit, 41.0 * unit],
                [293.0 * unit, 47.0 * unit],
                [291.0 * unit, 44.0 * unit],
                [291.0 * unit, 42.0 * unit],
                [287.0 * unit, 39.0 * unit],
                [265.0 * unit, 39.0 * unit],
                [263.0 * unit, 40.0 * unit],
                [261.0 * unit, 43.0 * unit],
                [261.0 * unit, 125.0 * unit],
                [262.0 * unit, 127.0 * unit],
                [266.0 * unit, 130.0 * unit],
                [288.0 * unit, 130.0 * unit],
                [293.0 * unit, 126.0 * unit],
                [293.0 * unit, 80.0 * unit],
                [294.0 * unit, 79.0 * unit],
                [294.0 * unit, 76.0 * unit],
                [295.0 * unit, 74.0 * unit],
                [301.0 * unit, 68.0 * unit],
                [309.0 * unit, 66.0 * unit],
                [310.0 * unit, 67.0 * unit],
                [313.0 * unit, 67.0 * unit],
                [317.0 * unit, 69.0 * unit],
                [321.0 * unit, 74.0 * unit],
                [321.0 * unit, 76.0 * unit],
                [322.0 * unit, 77.0 * unit],
                [322.0 * unit, 122.0 * unit],
                [323.0 * unit, 123.0 * unit],
                [323.0 * unit, 126.0 * unit],
                [324.0 * unit, 128.0 * unit],
                [327.0 * unit, 130.0 * unit],
                [352.0 * unit, 130.0 * unit],
                [355.0 * unit, 127.0 * unit],
                [355.0 * unit, 125.0 * unit],
                [356.0 * unit, 124.0 * unit],
                [356.0 * unit, 91.0 * unit],
                [355.0 * unit, 90.0 * unit],
                [355.0 * unit, 65.0 * unit],
                [354.0 * unit, 64.0 * unit],
                [353.0 * unit, 58.0 * unit],
                [350.0 * unit, 52.0 * unit],
                [346.0 * unit, 48.0 * unit],
            ],
            ink,
        );
        shape = shape.fill(
            vec![
                [182.0 * unit, 40.0 * unit],
                [174.0 * unit, 44.0 * unit],
                [168.0 * unit, 49.0 * unit],
                [167.0 * unit, 49.0 * unit],
                [160.0 * unit, 57.0 * unit],
                [159.0 * unit, 60.0 * unit],
                [156.0 * unit, 64.0 * unit],
                [156.0 * unit, 66.0 * unit],
                [154.0 * unit, 70.0 * unit],
                [154.0 * unit, 73.0 * unit],
                [153.0 * unit, 74.0 * unit],
                [153.0 * unit, 78.0 * unit],
                [152.0 * unit, 79.0 * unit],
                [152.0 * unit, 88.0 * unit],
                [153.0 * unit, 89.0 * unit],
                [153.0 * unit, 94.0 * unit],
                [154.0 * unit, 95.0 * unit],
                [154.0 * unit, 98.0 * unit],
                [155.0 * unit, 99.0 * unit],
                [155.0 * unit, 101.0 * unit],
                [156.0 * unit, 102.0 * unit],
                [157.0 * unit, 106.0 * unit],
                [159.0 * unit, 108.0 * unit],
                [160.0 * unit, 111.0 * unit],
                [163.0 * unit, 114.0 * unit],
                [163.0 * unit, 115.0 * unit],
                [168.0 * unit, 120.0 * unit],
                [169.0 * unit, 120.0 * unit],
                [172.0 * unit, 123.0 * unit],
                [175.0 * unit, 124.0 * unit],
                [177.0 * unit, 126.0 * unit],
                [179.0 * unit, 126.0 * unit],
                [182.0 * unit, 128.0 * unit],
                [184.0 * unit, 128.0 * unit],
                [188.0 * unit, 130.0 * unit],
                [192.0 * unit, 130.0 * unit],
                [193.0 * unit, 131.0 * unit],
                [212.0 * unit, 131.0 * unit],
                [213.0 * unit, 130.0 * unit],
                [217.0 * unit, 130.0 * unit],
                [218.0 * unit, 129.0 * unit],
                [223.0 * unit, 128.0 * unit],
                [231.0 * unit, 124.0 * unit],
                [233.0 * unit, 122.0 * unit],
                [234.0 * unit, 122.0 * unit],
                [244.0 * unit, 112.0 * unit],
                [250.0 * unit, 100.0 * unit],
                [251.0 * unit, 92.0 * unit],
                [252.0 * unit, 91.0 * unit],
                [252.0 * unit, 76.0 * unit],
                [251.0 * unit, 75.0 * unit],
                [251.0 * unit, 71.0 * unit],
                [248.0 * unit, 65.0 * unit],
                [248.0 * unit, 63.0 * unit],
                [246.0 * unit, 61.0 * unit],
                [245.0 * unit, 58.0 * unit],
                [242.0 * unit, 55.0 * unit],
                [242.0 * unit, 54.0 * unit],
                [236.0 * unit, 48.0 * unit],
                [235.0 * unit, 48.0 * unit],
                [232.0 * unit, 45.0 * unit],
                [222.0 * unit, 40.0 * unit],
                [216.0 * unit, 39.0 * unit],
                [215.0 * unit, 38.0 * unit],
                [211.0 * unit, 38.0 * unit],
                [210.0 * unit, 37.0 * unit],
                [194.0 * unit, 37.0 * unit],
                [193.0 * unit, 38.0 * unit],
                [189.0 * unit, 38.0 * unit],
                [188.0 * unit, 39.0 * unit],
            ],
            ink,
        );
        shape = shape.fill(
            vec![
                [487.0 * unit, 43.0 * unit],
                [481.0 * unit, 48.0 * unit],
                [480.0 * unit, 48.0 * unit],
                [473.0 * unit, 56.0 * unit],
                [468.0 * unit, 66.0 * unit],
                [468.0 * unit, 68.0 * unit],
                [467.0 * unit, 69.0 * unit],
                [467.0 * unit, 73.0 * unit],
                [466.0 * unit, 74.0 * unit],
                [466.0 * unit, 80.0 * unit],
                [465.0 * unit, 81.0 * unit],
                [466.0 * unit, 95.0 * unit],
                [467.0 * unit, 96.0 * unit],
                [467.0 * unit, 99.0 * unit],
                [468.0 * unit, 100.0 * unit],
                [469.0 * unit, 105.0 * unit],
                [471.0 * unit, 109.0 * unit],
                [475.0 * unit, 114.0 * unit],
                [475.0 * unit, 115.0 * unit],
                [480.0 * unit, 120.0 * unit],
                [481.0 * unit, 120.0 * unit],
                [487.0 * unit, 125.0 * unit],
                [493.0 * unit, 128.0 * unit],
                [498.0 * unit, 129.0 * unit],
                [499.0 * unit, 130.0 * unit],
                [502.0 * unit, 130.0 * unit],
                [503.0 * unit, 131.0 * unit],
                [508.0 * unit, 131.0 * unit],
                [509.0 * unit, 132.0 * unit],
                [525.0 * unit, 132.0 * unit],
                [526.0 * unit, 131.0 * unit],
                [532.0 * unit, 131.0 * unit],
                [533.0 * unit, 130.0 * unit],
                [539.0 * unit, 129.0 * unit],
                [552.0 * unit, 122.0 * unit],
                [557.0 * unit, 117.0 * unit],
                [561.0 * unit, 110.0 * unit],
                [561.0 * unit, 106.0 * unit],
                [560.0 * unit, 105.0 * unit],
                [560.0 * unit, 103.0 * unit],
                [558.0 * unit, 101.0 * unit],
                [556.0 * unit, 100.0 * unit],
                [553.0 * unit, 100.0 * unit],
                [552.0 * unit, 99.0 * unit],
                [535.0 * unit, 99.0 * unit],
                [530.0 * unit, 104.0 * unit],
                [529.0 * unit, 104.0 * unit],
                [525.0 * unit, 107.0 * unit],
                [523.0 * unit, 107.0 * unit],
                [522.0 * unit, 108.0 * unit],
                [512.0 * unit, 108.0 * unit],
                [511.0 * unit, 107.0 * unit],
                [509.0 * unit, 107.0 * unit],
                [505.0 * unit, 105.0 * unit],
                [499.0 * unit, 99.0 * unit],
                [498.0 * unit, 95.0 * unit],
                [497.0 * unit, 94.0 * unit],
                [498.0 * unit, 92.0 * unit],
                [505.0 * unit, 92.0 * unit],
                [506.0 * unit, 91.0 * unit],
                [531.0 * unit, 91.0 * unit],
                [532.0 * unit, 90.0 * unit],
                [558.0 * unit, 90.0 * unit],
                [560.0 * unit, 89.0 * unit],
                [563.0 * unit, 85.0 * unit],
                [563.0 * unit, 74.0 * unit],
                [562.0 * unit, 73.0 * unit],
                [562.0 * unit, 69.0 * unit],
                [561.0 * unit, 68.0 * unit],
                [561.0 * unit, 65.0 * unit],
                [559.0 * unit, 62.0 * unit],
                [559.0 * unit, 60.0 * unit],
                [557.0 * unit, 58.0 * unit],
                [556.0 * unit, 55.0 * unit],
                [552.0 * unit, 51.0 * unit],
                [552.0 * unit, 50.0 * unit],
                [545.0 * unit, 44.0 * unit],
                [535.0 * unit, 39.0 * unit],
                [529.0 * unit, 38.0 * unit],
                [528.0 * unit, 37.0 * unit],
                [522.0 * unit, 37.0 * unit],
                [521.0 * unit, 36.0 * unit],
                [508.0 * unit, 36.0 * unit],
                [507.0 * unit, 37.0 * unit],
                [503.0 * unit, 37.0 * unit],
                [502.0 * unit, 38.0 * unit],
                [499.0 * unit, 38.0 * unit],
                [498.0 * unit, 39.0 * unit],
                [493.0 * unit, 40.0 * unit],
            ],
            ink,
        );
        shape = shape.fill(
            vec![
                [373.0 * unit, 1.0 * unit],
                [370.0 * unit, 4.0 * unit],
                [370.0 * unit, 125.0 * unit],
                [372.0 * unit, 129.0 * unit],
                [376.0 * unit, 131.0 * unit],
                [397.0 * unit, 131.0 * unit],
                [398.0 * unit, 130.0 * unit],
                [400.0 * unit, 130.0 * unit],
                [402.0 * unit, 128.0 * unit],
                [402.0 * unit, 126.0 * unit],
                [403.0 * unit, 125.0 * unit],
                [403.0 * unit, 101.0 * unit],
                [405.0 * unit, 99.0 * unit],
                [412.0 * unit, 106.0 * unit],
                [412.0 * unit, 107.0 * unit],
                [417.0 * unit, 112.0 * unit],
                [417.0 * unit, 113.0 * unit],
                [423.0 * unit, 119.0 * unit],
                [423.0 * unit, 120.0 * unit],
                [431.0 * unit, 129.0 * unit],
                [435.0 * unit, 130.0 * unit],
                [436.0 * unit, 131.0 * unit],
                [463.0 * unit, 131.0 * unit],
                [464.0 * unit, 130.0 * unit],
                [466.0 * unit, 130.0 * unit],
                [468.0 * unit, 127.0 * unit],
                [468.0 * unit, 124.0 * unit],
                [467.0 * unit, 122.0 * unit],
                [453.0 * unit, 106.0 * unit],
                [453.0 * unit, 105.0 * unit],
                [449.0 * unit, 101.0 * unit],
                [449.0 * unit, 100.0 * unit],
                [438.0 * unit, 88.0 * unit],
                [438.0 * unit, 87.0 * unit],
                [432.0 * unit, 81.0 * unit],
                [432.0 * unit, 80.0 * unit],
                [464.0 * unit, 48.0 * unit],
                [466.0 * unit, 44.0 * unit],
                [465.0 * unit, 41.0 * unit],
                [463.0 * unit, 39.0 * unit],
                [461.0 * unit, 39.0 * unit],
                [460.0 * unit, 38.0 * unit],
                [433.0 * unit, 38.0 * unit],
                [432.0 * unit, 39.0 * unit],
                [430.0 * unit, 39.0 * unit],
                [425.0 * unit, 43.0 * unit],
                [425.0 * unit, 44.0 * unit],
                [406.0 * unit, 64.0 * unit],
                [406.0 * unit, 65.0 * unit],
                [404.0 * unit, 67.0 * unit],
                [403.0 * unit, 67.0 * unit],
                [402.0 * unit, 66.0 * unit],
                [402.0 * unit, 5.0 * unit],
                [401.0 * unit, 3.0 * unit],
                [397.0 * unit, 0.0 * unit],
                [375.0 * unit, 0.0 * unit],
            ],
            ink,
        );
        shape = shape.fill(
            vec![
                [195.0 * unit, 66.0 * unit],
                [198.0 * unit, 66.0 * unit],
                [199.0 * unit, 65.0 * unit],
                [206.0 * unit, 65.0 * unit],
                [207.0 * unit, 66.0 * unit],
                [209.0 * unit, 66.0 * unit],
                [213.0 * unit, 68.0 * unit],
                [220.0 * unit, 76.0 * unit],
                [220.0 * unit, 78.0 * unit],
                [221.0 * unit, 79.0 * unit],
                [221.0 * unit, 89.0 * unit],
                [220.0 * unit, 90.0 * unit],
                [220.0 * unit, 92.0 * unit],
                [219.0 * unit, 94.0 * unit],
                [212.0 * unit, 101.0 * unit],
                [208.0 * unit, 103.0 * unit],
                [197.0 * unit, 103.0 * unit],
                [193.0 * unit, 101.0 * unit],
                [188.0 * unit, 97.0 * unit],
                [184.0 * unit, 90.0 * unit],
                [184.0 * unit, 86.0 * unit],
                [183.0 * unit, 85.0 * unit],
                [184.0 * unit, 78.0 * unit],
                [186.0 * unit, 74.0 * unit],
                [193.0 * unit, 67.0 * unit],
            ],
            theme::ground(),
        );
        shape = shape.fill(
            vec![
                [498.0 * unit, 73.0 * unit],
                [498.0 * unit, 71.0 * unit],
                [500.0 * unit, 67.0 * unit],
                [506.0 * unit, 61.0 * unit],
                [510.0 * unit, 60.0 * unit],
                [511.0 * unit, 59.0 * unit],
                [519.0 * unit, 59.0 * unit],
                [520.0 * unit, 60.0 * unit],
                [522.0 * unit, 60.0 * unit],
                [526.0 * unit, 62.0 * unit],
                [529.0 * unit, 65.0 * unit],
                [532.0 * unit, 71.0 * unit],
                [532.0 * unit, 72.0 * unit],
                [530.0 * unit, 74.0 * unit],
                [501.0 * unit, 74.0 * unit],
                [500.0 * unit, 75.0 * unit],
            ],
            theme::ground(),
        );
        shape
    })
    .key("wordmark")
    .w(height * (671.0 / 151.0))
    .h(height)
    .shrink()
}
