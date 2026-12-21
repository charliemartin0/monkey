# Render regression

A fixed set of real window scenes is rendered to PNG and compared against committed
goldens, so a change that visually drifts somewhere else fails with the scene names,
pixel counts and diff images instead of needing eyeballs. The goldens are Monkey's own
current accepted look (`crates/monkey/tests/goldens/`), not the private Capy reference
images.

## How it works

The gate renders through Rune's headless `--snap` driver (`monkey --scene NAME --size
1440x900 --scale 1 --prefer reduce-motion --snap OUT.png`), the same scene fixtures the
`visual_fidelity` tests exercise, on an offscreen software Vulkan device. No
Xvfb, window manager or `monkeyd` is involved: the window never opens, fixtures carry
fixed timestamps, `MONKEY_NOW_MS` pins the wall clock the pull rows' relative ages read
(the harness sets it to `1797696120000`, 2026-12-19T16:02:00Z, so the fixture stamps in
`tests/fixtures/pulls-list.json` keep stable ages), the virtual clock fixes any
animation, and the pointer starts at the origin. Every `--scene` is built into the
window from current main (`--list-scenes`).

The binary must have Rune's tooling compiled in (`cargo build -p monkey --features
rune/tooling`; debug builds always have it, release builds only with the feature).
The renderer is a software Vulkan ICD:

- **SwiftShader** from Playwright's Chromium headless shell (`libvulkan.so.1`,
  `libvk_swiftshader.so`, `vk_swiftshader_icd.json`). This is what the committed
  goldens were rendered with and what CI downloads, pinned by sha256.
- or **lavapipe** (`mesa-vulkan-drivers`, `/usr/share/vulkan/icd.d/lvp_icd.x86_64.json`).
  A different rasterizer can differ by a pixel or two on antialiased edges; the
  comparison tolerates tiny noise and reports exact numbers either way.

The scene set covers the wave 1/2 surfaces:

| scene | `--scene` | what it pins |
| --- | --- | --- |
| `home-attention` | `attention-rail-fixture` | Home asks, proposal, decided ask and the bots rail with working/unread marks and portraits |
| `home-landing` | `attention-rail-fixture` + `scroll-home.json` | the same Home scrolled to the Landing rows and the proposal/decided asks |
| `conversation-tools` | `busy-tools-open-fixture` | person text, bot attribution, tool trace rows and one expanded terminal block |
| `conversation-worked` | `trace-worked-fixture` | person text, bot attribution, settled `Worked for` line and route line |
| `composer-pending` | `composer-pending-fixture` | attachment chips, reply bar, composer and metadata row |
| `palette-keyboard` | `palette-keyboard` | command palette open with the highlighted row and keycaps |
| `settings-shortcuts-credits` | `settings-shortcuts-fixture` + `scroll-settings.json` | Settings at Credits and the Shortcuts inventory |
| `issues-full` | `issues-full-fixture` | full-page issues list, grouped by status with filters |
| `issue-detail-popover` | `issue-detail-status-fixture` | issue detail property chips with the status popover open |
| `issue-compose` | `issue-compose-enriched-fixture` | new-issue dialog over the issues pane |
| `pulls-list` | `pulls-list-fixture` | global pull request list across groups and repos |
| `pr-detail-checks` | `pr-detail-fixture` | PR pane beside the conversation with its Checks section |
| `diff-unified` | `diff-unified-fixture` | unified diff viewer with added, removed and folded rows |
| `toast-home` | `toast-home-fixture` | the quiet toast above Home's composer |
| `live-chip-running` | `live-chip-running-fixture` | the `2 running · 2 queued` live-work chip above the composer |
| `home-digest` | `home-digest-fixture` | Home's grounded digest card with lines, suggestions and raw cards below |
| `home-digest-stale` | `home-digest-stale-fixture` | a stale digest with partial-drop honesty and explicit refresh |
| `home-digest-unavailable` | `home-digest-unavailable-fixture` | no-record digest availability note beside the raw Home cards |
| `bot-inbox-digest` | `bot-inbox-digest-fixture` | a per-bot inbox digest using fresh completion and thread actions |

Scripted scenes run the same deterministic virtual clock at `--fps 2 --at 0.5` so a
wheel scroll settles before the single captured frame; this keeps the frame cost low
without changing the settled scroll position.

## Run the check

```sh
scripts/render-regression.sh --bin target/debug/monkey --no-build --check
```

Without `--bin`/`--no-build` the script builds `target/debug/monkey` with
`--features rune/tooling` when the binary is missing. It discovers a software Vulkan
ICD automatically (SwiftShader under `/opt/ms-playwright` or the Playwright cache,
else lavapipe), and can be pointed at one with `--icd PATH`. Python is Monkey's shim
when `~/.local/bin/python3` exists, else `python3`; the comparator is pure standard
library (no Pillow or ImageMagick).

Outputs go to `target/render-regression/` (gitignored): `rendered/<scene>.png`,
`logs/<scene>.log`, `report.json`, and on drift `<scene>-actual.png`,
`<scene>-side-by-side.png` (golden left, actual right) and `<scene>-diff.png` (changed
pixels red over dimmed golden, bounding box in yellow). The script exits non-zero when
any scene drifts.

Each row prints the differing-pixel count (AE), fraction, largest single-channel delta
and the bounding box of the changed area. A scene passes when the differing fraction
is at most `--max-fraction` (default `0.0005`, about 648 px at 1440×900) and the
largest channel delta is at most `--max-delta` (default `2`). Repeated runs on the same
machine are byte-identical (AE = 0, max delta = 0); the tolerance exists only to absorb
cross-machine software-renderer noise, never a real visual change.

## Accept an intended visual change

1. Run `scripts/render-regression.sh --bin target/debug/monkey --no-build --update`.
   It copies the newly rendered PNGs over the goldens under
   `crates/monkey/tests/goldens/` and writes side-by-side and diff images for every
   changed scene into `target/render-regression/`.
2. Review those side-by-side images; make sure the only changed pixels are the intended
   ones. `accept.json` lists the changed scenes with AE and bounding boxes.
3. Commit the updated goldens together with the view change and say which scenes
   moved in the PR body.

Adding a scene means adding its row to the `SCENES` table in
`scripts/render-regression.sh` and a JSON script under
`scripts/render-regression/` if it needs input, then running `--update` once to
record its golden.

## CI

The `test` job in `.github/workflows/release.yml` runs the gate on `ubuntu-latest` for
pull requests after `cargo test --workspace` (so the debug target is warm). It downloads
the three pinned SwiftShader files from the Playwright Chromium headless shell build
that rendered the goldens, verifies their sha256, installs `fonts-dejavu-core` (the
monospace fallback) and `fonts-wqy-zenhei` (the CJK fallback the Credits names need;
its `wqy-zenhei.ttc` is byte-identical to the font the server used), builds `monkey`
with `--features rune/tooling`, then runs `scripts/render-regression.sh --check` and
uploads `target/render-regression/` (rendered PNGs, logs, diff artifacts) as an
artifact. There is no silent skip: a missing driver, font or binary fails the step. The
golden authority is this SwiftShader + DejaVu + WenQuanYi Zen Hei environment; if a
future change swaps the renderer or fonts, regenerate the goldens in that environment
and update the pinned files here in the same PR.

The fixtures here are window scenes, not a live daemon or the private Capy reference
capture. Live-state behaviour stays covered by the existing window integration tests,
and the daemon-socket timing and memory budget by
[performance.md](performance.md).
