# Monkey window in Blood (prototype)

This directory starts the Blood rewrite of the Monkey UI layer. It is a
prototype of the Home dashboard in Blood's native `ui` package, kept beside the
merged Rust window so the Rune window stays usable.

## Toolchain and pin

The package pins Blood `0.0.19` in `package.blood` (`toolchain: "0.0.19"`).
Installed compiler on otter-server:

```text
blood 0.0.19 (#5e13f0cd, store vintage #c0ae8ad1)
```

Blood `0.0.19` is installed in `~/.blood` from the signed release archive
(`install.sh --version 0.0.19 --archive ... --checksums SHA256SUMS.txt`; archive
SHA-256 `1ed9c1a22f26a5de04901a0cd2ac4e5dc86fc74dc1151231d30cc01f88a1b9c8`).

`package.lock` pins the seven `.Blood` dependencies (`abi`, `ui`,
`ui.authority`, `ui.doc`, `ui.handoff`, `ui.render_plan`, `ui.tokens`) to the
`v0.0.19` tree at upstream commit
`2d107f137191b2c89b36998034017627a48fbf34` with content hashes. Maintainers can
regenerate it with `blood pkg lock`; nothing in the prototype vendors Blood or
its `ui` package.

## Linux build environment on otter-server

otter-server is Debian 12 x86-64 (glibc 2.36, 16 cores) with no system
Clang/GCC, no sudo, and no desktop. Native `ui` builds need:

- Clang 19+ implementing `BLOOD_CC`
- Wayland/XCB/xkbcommon headers and libraries
- FreeType, HarfBuzz and Fontconfig headers and libraries
- `wgpu-native` v29 headers/library and a Vulkan driver

For this prototype, missing runtime/development packages were unpacked from
Debian bookworm debs into `/usr/local` (system-wide on otter-server): Wayland,
XCB (plus auxiliary X libraries), xkbcommon, FreeType, HarfBuzz, Fontconfig,
Mesa/lavapipe Vulkan, and `wgpu-native` v29.0.1.1 release (`webgpu` headers in
`/usr/local/include/webgpu`, `libwgpu_native.so` in `/usr/local/lib`). The
lavapipe ICD is `/usr/local/share/vulkan/icd.d/lvp_icd.x86_64.json`.

Because there is no system Clang, builds use a local wrapper around Zig
`0.17.1`'s bundled Clang 22.1.8:

```text
BLOOD_CC=/home/capy/.capy/work/MONK-154/bin/cc
```

That wrapper is environment setup on otter-server, not part of this package.
It maps Blood's compiler arguments for Zig's Clang
(`--target=x86_64-unknown-linux-gnu` -> `-target x86_64-linux-gnu`,
`-march=x86-64-v3` -> `-march=haswell`, drops GNU push/pop-state and
pack-relative-relocs flags, and adds `/usr/local` include/library paths). Its
link step also patches the ELF `.deplibs` section in object files because Zig's
lld does not forward `-L` paths for Blood's dependent-library specifiers and
otherwise fails on `wayland-client`. This is a local toolchain workaround; a
normal Clang 19+ host should not need it.

## Commands verified

With `PATH="$HOME/.blood/bin:$PATH"`, the wrapper above, and a local sparse
mirror of the Blood repository at `v0.0.19` for package fetch:

```sh
export PATH="$HOME/.blood/bin:$PATH"
export BLOOD_CC=/home/capy/.capy/work/MONK-154/bin/cc
export BLOOD_PKG_OFFICIAL_REPO=/home/capy/.capy/work/MONK-154/blood-mirror
export BLOOD_PKG_CACHE=/home/capy/.capy/work/MONK-154/pkg-cache

cd blood
blood pkg fetch    # 7 verified dependencies, ui ffi: 12 c_sources, 21 libs
blood check        # ok: check
blood build monkey.main -o /home/capy/.capy/work/MONK-154/monkey-blood
```

Headless render (lavapipe + wgpu-native):

```sh
cd /home/capy/.capy/work/MONK-154
LD_LIBRARY_PATH=/usr/local/lib \
VK_ICD_FILENAMES=/usr/local/share/vulkan/icd.d/lvp_icd.x86_64.json \
  ./monkey-blood --headless-render monkey-home.png --frames 2
```

Verified output:

```text
saved PNG: monkey-home.png (ok)
ui headless run (Blood + owned wgpu-native Vulkan + FreeType R8 atlas):
  last frame: 38 quads, 58 text runs, 0 strokes, 0 images, viewport 1440x900@2x
  frames: 1 paint, 0 relayout, 2 rebuild
  GPU submit: n=3 min=34 us p50=80 us p99=335 us max=335 us
```

`blood test` in this package reports `refused: no matching tests` today; the
prototype has no test blocks yet. Blood's own `hello` package was also verified:
`blood test --engine vm` passed 1/1, `blood test` passed 1/1, and
`./hello-bin` printed `hello from hello`. The upstream `ui.smoke.main` example
was built with the same compiler and rendered headless (`1 quads, 2 text runs,
3 strokes, 1 images`, 640x400@2x).

`LD_LIBRARY_PATH=/usr/local/lib` is needed on this machine because some
transitively loaded libraries live in `/usr/local/lib`; `ui.run` returns `2` if
the window host cannot open, so headless screenshots use the shell's
`--headless-render` mode.

## What the prototype shows

The window is a 1440x900 Home on the settled Capy dark token ladder, not the
retired graphite/cream/banana palette:

- surfaces: ground `#09090a`, panel `#121213`, raised `#1a1a1b`, popover `#222223`
- ink: text `#ebebec`, muted `#a3a3a6`/`#8e8e93`/`#5d5d60`, accent `#456af6`
  with white label, link `#7699fb`, success `#3fb950`, warning `#e8c547`,
  danger `#e5534b`, info `#4aa3f5`
- borders: white `.09`/`.14`/`.20`; radii 6/10/12; type scale carried from
  item 6: title 22/600, section 18/600, question 15/600, body 14/400, label
  13/500, small 12/400

Layout and behavior carried forward from the approved Rune window:

- bot rail (`Monkey` root first, then project and specialist bots), `Add a project`
- bot tabs: `Home`, `Inbox · Monkey`, `Inbox · PyLines`, `Inbox · Release notes`
- two-line Home briefing (catch-up line plus grounded summary fact) with
  `Full briefing` / `Refresh summary` controls
- decisions column with a question-first active card, one accent primary action,
  neutral peer actions and a quiet `Decline`, plus a collapsed second decision
- quiet results column: compact completed rows, split ref / draft-or-open /
  state coloring, `View all`, `Completed issue history`
- centered composer: text field, `Attach`, `Send`, `Monkey · omp` metadata

Interactions in `main.blood` are fixture-local (bot selection, tabs, briefing
toggle, decision answers, results expand, draft editing and send). The data is
fixture data matching the daemon wire shapes; no HTTP client is wired yet.

Current prototype limits:

- The mascot/brand continuity stays from `brand/`: this first prototype uses the
  `M` monogram and `monkey` wordmark. `ui.run` cannot upload image assets; the
  next pass should use the low-level `ui.Window.upload_image` path to load the
  real mascot PNG from `brand/`.
- The system sans font is used; Inter/Noto is not bundled or confirmed in this
  environment.
- There is no physical desktop or screen reader on otter-server, so the render
  is verified by headless PNG output and visual inspection only.
- No daemon calls are made yet; the prototype has not been tested against a
  live `monkeyd`.

## Wire contract (for Monkey MONK-11)

The Blood window is a driving adapter: it holds no product rule and never writes
daemon or domain code. The prototype's fixture mirrors the merged Rust daemon
shapes rather than inventing fields:

| UI surface | merged daemon source |
|---|---|
| two-line briefing, completion evidence, linked pulls | `GET /briefing`, `GET /bots/{id}/digest` |
| decisions (`Needs you`, actionable flag, proposal ask) | `GET /bots/{id}/inbox`; change hint `GET /bots/{id}/inbox/wait?since=<cursor>` |
| completions and acknowledgement revisions | `GET /bots/{id}/inbox` + `POST /bots/{id}/inbox/completions/{dispatch}/ack` |
| results column, pull state | `GET /briefing` completed rows + `GET /pulls` / `POST /pulls/get` / `POST /pulls/checks` |
| bot list and bot tabs | `GET /home` snapshot bots/projects (root first) |
| composer send | `POST /bots/{bot}/threads/{thread}/messages` (new thread: `POST /bots/{bot}/threads`) |

Open contract questions to settle through the Captain before wiring the client:

1. Should the Blood window consume `GET /bots/{id}/inbox` with the existing
   `?since=` cursor / `/inbox/wait` loop, or start with a polling read?
2. Which route sends a composer turn for the selected bot/thread?
3. Does the Blood client need the remote TCP listener, or only the local unix
   socket under the state root?
4. Does Blood's stdlib have a unix-socket HTTP client we should use, or should
   the daemon expose a thin local transport helper?
