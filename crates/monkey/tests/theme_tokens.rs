//! The token switch's contract: the theme exposes the measured Capy dark ladder and no
//! legacy palette hex survives anywhere in the window's sources.

use std::fs;
use std::path::Path;

use monkey::theme;
use rune::tok::Family;

fn hex(color: rune::Color) -> String {
    color.hex().to_lowercase()
}

fn starts_with(color: rune::Color, prefix: &str) -> bool {
    hex(color).starts_with(prefix)
}

#[test]
fn theme_exposes_the_capy_dark_ladder() {
    assert!(starts_with(theme::ground(), "#09090a"));
    assert!(starts_with(theme::panel(), "#121213"));
    assert!(starts_with(theme::raised(), "#1a1a1b"));
    assert!(starts_with(theme::popover(), "#222223"));
    assert!(starts_with(theme::text(), "#ebebec"));
    assert!(starts_with(theme::muted(), "#a3a3a6"));
    assert!(starts_with(theme::muted_2(), "#8e8e93"));
    assert!(starts_with(theme::muted_3(), "#5d5d60"));
    assert!(starts_with(theme::accent(), "#456af6"));
    assert!(starts_with(theme::on_accent(), "#ffffff"));
    assert!(starts_with(theme::link(), "#7699fb"));
    assert!(starts_with(theme::success(), "#3fb950"));
    assert!(starts_with(theme::warning(), "#e8c547"));
    assert!(starts_with(theme::danger(), "#e5534b"));
    assert!(starts_with(theme::info(), "#4aa3f5"));
    assert!(starts_with(theme::purple(), "#b392f0"));
    assert!(starts_with(theme::diff_added(), "#212721"));
    assert!(starts_with(theme::diff_number(), "#6a737d"));
    assert!(starts_with(theme::syntax_teal(), "#5ab7ae"));
    assert!(starts_with(theme::syntax_violet(), "#b392f0"));
    assert!(starts_with(theme::syntax_pink(), "#f97583"));
    assert!(starts_with(theme::syntax_muted(), "#6a737d"));

    assert_eq!(theme::line().a, 0.09);
    assert_eq!(theme::border().a, 0.14);
    assert_eq!(theme::border_strong().a, 0.20);
    assert_eq!(theme::overlay().a, 0.65);
    assert_eq!(theme::selected().a, 0.18);
    assert_eq!(theme::diff_removed().a, 0.16);

    assert_eq!(theme::RADIUS_SM, 4.0);
    assert_eq!(theme::RADIUS_CONTROL, 6.0);
    assert_eq!(theme::RADIUS_CARD, 10.0);
    assert_eq!(theme::RADIUS_COMPOSER, 12.0);
    const { assert!(theme::RADIUS_PILL >= 100.0) };
    assert_eq!(theme::FAST_MS, 150.0);
    assert_eq!(theme::BASE_MS, 200.0);
    assert_eq!(theme::EASE_OUT_QUINT, rune::Easing::cubic(0.23, 1.0, 0.32, 1.0));
    assert!(matches!(theme::BODY.family, Family::Named("Inter")));
    assert!(matches!(theme::CODE.family, Family::Mono));
}

#[test]
fn no_legacy_palette_hexes_remain_in_window_sources() {
    const LEGACY: &[&str] = &[
        "#17191c", "#1d2024", "#24272c", "#fff5dc", "#a29d8f", "#f7ca45", "#e5484d",
    ];
    fn scan(dir: &Path, legacy: &[&str]) {
        for entry in fs::read_dir(dir).expect("window source directory") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                scan(&path, legacy);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let lower = fs::read_to_string(&path).expect("source file").to_lowercase();
                for old in legacy {
                    assert!(
                        !lower.contains(old),
                        "legacy palette hex {old} remains in {}",
                        path.display()
                    );
                }
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    scan(&src, LEGACY);
}
