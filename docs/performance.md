# Performance budget

Visual drift is gated separately by the golden-scene pixel check in
[render-regression.md](render-regression.md).

The window's budget has three numbers: a cold start under 2 s, a 1000-entry thread
scrolling at 60 fps, and under 300 MB idle. This note is how to measure them
against the real window, the real daemon socket and a real state root, with no
mock inside the renderer.

## Env-gated trace

`MONKEY_TRACE=<path>` makes `monkey` write one JSON object per line (`crates/monkey/src/perf.rs`):

- `start`: pid, version, `process_age_ms` at the top of `main` (from Rune's
  `process_age`, which on Linux counts from the executable image's own start);
- `marks`: whenever Rune records a new launch mark, every mark so far in
  milliseconds from process start, plus Rune's text totals and renderer notes
  (`frame.first.presented`, `frame.first.cpu`, `gpu.adapter`, `text.glyphs`, …)
  and the window's own `monkey.state.first`, `monkey.home.ready` and
  `monkey.thread.ready` marks;
- `frame`: one record per frame Rune reports to `App::on_frame_encoded`:
  sequence, outcome, `at_ms` (encode finished), `started_ms`, Rune's
  `update_ms` and `encode_ms`, `input_to_frame_ms`, `present_returned_ms`, and
  the window state on screen (`page`, `thread`, `entries`, `snapshot`,
  `home_threads`, `home_projects`, `offline`).

Unset, no file is opened, no frame hook is registered, and `poll` pays one
`OnceLock` check. Run `cargo build --release -p monkey -p monkeyd` before
measuring: the debug window is not the budget.

"First presented frame" is Rune's `frame.first.presented` mark, recorded after
the window's first present returns; `monkey.home.ready` is the first drawn frame
after the daemon's first snapshot landed on Home. The harness also records an
independent X11 check, the wall time from spawning `monkey` until
`xdotool search --onlyvisible --name '^Monkey$'` first finds the mapped window.

## Fixture and harness

`scripts/perf-fixture.py` writes a complete state root that `monkeyd --state DIR
serve` and `monkey --state DIR` open: one project, the root bot's own thread with
1000 entries (markdown lists, tables and code fences, tool output) and a short
project thread. Its `fixture.key` is a 0600 placeholder, never a secret.

```sh
python3 scripts/perf-fixture.py make /tmp/monkey-perf-state --entries 1000
scripts/perf-budget.sh --state /tmp/monkey-perf-state \
  --bin-dir target/release --out /tmp/monkey-perf-out
```

The script starts its own `monkeyd` and a fresh Xvfb display (1440x900x24,
scale 1) unless `--display` names another one, opens the root conversation
through the palette with `xdotool`, and measures:

- `cold`: `--cold-runs` fresh `monkey` processes against the warm daemon socket
  with a warm page cache (it is not a first-launch-after-reboot measurement);
- `scroll`: a `--scroll-clicks` wheel-up sweep (`--scroll-delay-ms` apart) from
  the bottom of the 1000-entry thread, reporting frame-interval and work-time
  p50/p95/max, effective fps and frames over 16.7 ms and 33.4 ms;
- `stream`: `--stream-count` entries appended to the transcript while the
  thread is open at the bottom (`--stream-gap-ms` apart); `--by-entries` splits
  frames at each rendered entry count so the quiet second between polls is not
  counted as a dropped frame and each update burst is reported on its own;
- `idle-home`, `idle-thread`, `idle-offline`: VmRSS/VmHWM from
  `/proc/<pid>/status` and Pss from `/proc/<pid>/smaps_rollup` after
  `--idle-secs` of rest, plus CPU ticks over the same span, for `monkey` alone
  (the daemon and Xvfb are separate processes).

Pass a copied real state root instead of the fixture for the real-state cold and
idle-home numbers, with `--modes cold,idle-home` and `--root-thread` /
`--entries-min` set for scrolling a different conversation.

## Reading the numbers

- Frame time is the interval between consecutive drawn frames (`at_ms`);
  work time is Rune's `update_ms + encode_ms` per drawn frame. Percentiles are
  nearest-rank (`scripts/perf-trace.py summary`).
- X11 has no scanout presentation timestamp, so `frame.first.presented` means
  emit submitted and present returned, not photons on glass.
- Rune's software adapter path under Xvfb (lavapipe/LLVMpipe or SwiftShader)
  is not the same as a real GPU; record the adapter from the marks `notes` and
  say which machine and renderer each number came from.
- `refresh_hz` is `null` on X11; the frame clock there is Rune's own.
- Under Xvfb the window falls back to Rune's CPU-first renderer when Vulkan has
  no compatible surface (Intel/Arc: "No DRI3 support detected"; SwiftShader:
  no `VK_KHR_xlib_surface`). On that path a scroll interval is about the
  ~16.7 ms frame clock plus the frame's work, and Rune's own animation bursts
  can show 55–83 ms gaps with no input; both are window-toolkit/Xvfb pacing,
  not the view's update cost. Report work time (`update_ms`, `encode_ms`) with
  wall-frame intervals, never one without the other.
