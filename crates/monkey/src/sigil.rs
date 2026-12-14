use rune::{El, Shape, canvas_with};

use crate::theme;

fn parameters(id: &str) -> (usize, usize) {
    let hash = id.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    ((hash % 8) as usize, 3 + ((hash >> 8) % 5) as usize)
}

pub fn sigil(id: &str) -> El {
    let (start, sweep) = parameters(id);
    canvas_with(move |size, _| {
        let center = [size[0] / 2.0, size[1] / 2.0];
        let radius = size[0].min(size[1]) / 2.0 - 1.0;
        let circle: Vec<[f32; 2]> = (0..=64)
            .map(|step| {
                let angle = std::f32::consts::TAU * step as f32 / 64.0;
                [center[0] + radius * angle.cos(), center[1] + radius * angle.sin()]
            })
            .collect();
        let mut arc = vec![center];
        arc.extend((0..=sweep * 8).map(|step| {
            let angle = std::f32::consts::TAU * (start * 8 + step) as f32 / 64.0;
            [center[0] + radius * angle.cos(), center[1] + radius * angle.sin()]
        }));
        Shape::new().stroke(circle, 1.0, theme::muted()).fill(arc, theme::text())
    })
    .size(20.0, 20.0)
    .shrink()
}

#[cfg(test)]
mod tests {
    use super::parameters;

    #[test]
    fn parameters_are_stable_and_bounded() {
        for id in ["root", "project", "specialist", "Вероника", ""] {
            let (start, sweep) = parameters(id);
            assert!(start < 8);
            assert!((3..=7).contains(&sweep));
            assert_eq!((start, sweep), parameters(id));
        }
        assert_ne!(parameters("root"), parameters("project"));
    }
}
