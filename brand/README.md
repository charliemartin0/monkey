# Brand assets

The approved Monkey brand, committed here as the source of truth for anything
that draws the mark. Supplied by Charlie on 2026-12-14 as
`monkey-terminal-brand-pack.zip` and copied in unchanged.

The approved direction: a smiling monkey peeking over a graphite terminal with a
banana-yellow outline and a `>_` prompt. No hat, no uniform — this pack voids the
earlier captain-hat artwork. The wordmark is lowercase `monkey`. The tagline is
"Your project. Your captain. Your machine."

## What is here

```text
assets/logos/     primary light and dark, wordmarks, compact marks, tagline lockup
assets/mascot/    the monkey and its terminal on transparent ground
assets/icons/     app icons at 16, 24, 32, 48, 64, 128, 256 and 512 px in four
                  treatments — graphite, transparent, cream, banana — plus
                  graphite-native.png, the largest unresampled crop
assets/banners/   readme-banner.png (1523×346) and the 1280×640 GitHub social card
reference/        approved-no-hat-concept.png, the approved direction board
tokens/           the palette as CSS custom properties and as JSON
asset-manifest.json   every file above with its dimensions
```

The pack's artwork palette is graphite `#17191C` (ground), cream `#FFF5DC` (text)
and banana `#F7CA45` (the terminal outline and the only accent in the artwork).
It is never body text, and never type on cream. The window's surface theme is the
measured Capy dark token ladder
(`project-monkey/design/capy-reference/web-capture/CATALOG.md`; Charlie's
2026-12-18 call); the Monkey mascot, wordmark, tagline and icons here remain the
brand source of truth.

## The raster caveat

The original artwork is raster. Every PNG here is cropped or adapted from it, and
**the larger sizes are resampled, not native high-resolution artwork**: the
unresampled source crop is `assets/icons/graphite-native.png` at 227×225, so the
256 and 512 px icons are upsamples. Some transparency edges in the mascot and
transparent icons may need cleanup at large display sizes.

Production should therefore draw the mascot and wordmark as **vector paths
redrawn from `reference/approved-no-hat-concept.png`**, not scale these PNGs up.
The PNGs are the reference, the README and packaging assets, and the fallback if a
vector is not available.

Do not re-encode the files in this directory. Git stores them as binaries; a
resize or a "lighter" re-export loses the approved edge quality. A new size is
produced from `graphite-native.png` (or the 512) with a tool whose dependency is
justified where it is used.

## Where it is used

- `README.md` — `assets/banners/readme-banner.png` as the banner. The GitHub
  social card is a manual repository-settings upload; see `packaging/README.md`.
- `packaging/linux/icons/hicolor/*/apps/monkey.png` — verbatim copies of the
  graphite app icon at each size, installed through the hicolor theme. The
  `.desktop` entry references the icon as `monkey`.
- The window draws its own vector redraw of the mark; nothing in `crates/monkey`
  loads these files at runtime.

## Typefaces

`tokens/brand.css` names Nunito Sans and JetBrains Mono in CSS custom properties.
Those are suggestions for whoever writes the CSS, not files shipped in this
repository, and the pack notes the type is not an exact identification of the
lettering. No font is bundled and no font licence applies here; a bundled font
would bring its own licence and would need its own entry in `NOTICES`.

## Licence

The brand is Charlie's: © 2026 Charlie Martin, supplied as this repository's
approved brand asset. `GPL-3.0-or-later` covers the code, not these images or the
reference. See [`NOTICES`](../NOTICES).
