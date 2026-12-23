# Monkey window in Blood (prototype)

This directory starts the Blood rewrite of the Monkey UI layer. It is a
prototype of the Home dashboard in Blood's native `ui` package, kept beside the
merged Rust window so the Rune window stays usable. The Home and bot-inbox
surfaces are wired to the local daemon through the Unix-socket client
(`client.blood`), with a pure model (`app_state.blood`), a runtime worker and
inbox watcher (`runtime.blood`), and the Capy-styled view (`main.blood`). The
view holds no fixture data and no product rule.

## Toolchain and pin

The package pins Blood `0.0.19` in `package.blood` (`toolchain: "0.0.19"`) and
declares `test_caps: [.Env, .Fs, .Net, .Clock, .Scheduler]` for the native socket
tests. Installed compiler on otter-server:

```text
blood 0.0.19 (#5e13f0cd, store vintage #c0ae8ad1)
```

Blood `0.0.19` is installed in `~/.blood` from the signed release archive
(`install.sh --version 0.0.19 --archive ... --checksums SHA256SUMS.txt`; archive
SHA-256 `1ed9c1a22f26a5de04901a0cd2ac4e5dc86fc74dc1151231d30cc01f88a1b9c8`).
The archive copy used on otter-server is
`~/.capy/work/MONK-154/dl/blood-0.0.19-linux-x86_64.tar.gz`.

`package.lock` pins the eight `.Blood` dependencies (`abi`, `ui`, `ui.app`,
`ui.authority`, `ui.doc`, `ui.handoff`, `ui.render_plan`, `ui.tokens`) to the
`v0.0.19` tree at upstream commit
`2d107f137191b2c89b36998034017627a48fbf34` with content hashes. `ui.app` (also
under the same `ui` package tree, `pkg/ui/app`) supplies the multi-window
`Runner`/`Shell` loop with timers. Maintainers can regenerate the lock with
`blood pkg lock`; nothing in the prototype vendors Blood or its `ui`/`ui.app`
packages. The lock commits to the upstream release commit; otter-server uses a
local sparse mirror and package cache only because the official GitHub fetch
was throttled.

## Linux build environment on otter-server

otter-server is Debian 12 x86-64 (`bookworm`, glibc 2.36, 16 cores) with no
system Clang/GCC, no sudo, and no desktop. The following is environment setup
on that machine, not part of this package:

1. **Compiler and host libraries.** Missing Debian bookworm packages were
   unpacked into `/usr/local` from the downloaded debs kept in
   `~/.capy/work/MONK-154/debs/*.deb`: Wayland client/dev, X11/XCB and
   auxiliary X libraries, `xkbcommon`, FreeType, HarfBuzz, Fontconfig, Mesa
   Vulkan/lavapipe and dependency libraries. Unpacking preserves the debs'
   `usr/` layout under `/usr/local` (`include/`, `lib/`, `share/`).
2. **WebGPU native.** `wgpu-native` v29.0.1.1 (`wgpu-linux-x86_64-release.zip`,
   kept at `~/.capy/work/MONK-154/wgpu/`) provides
   `/usr/local/include/webgpu/{webgpu.h,wgpu.h}` and
   `/usr/local/lib/libwgpu_native.so`.
3. **Vulkan software driver.** `/usr/local/share/vulkan/icd.d/lvp_icd.x86_64.json`
   points at `/usr/local/lib/libvulkan_lvp.so` with API version `1.1.230`.
4. **Clang via Zig.** Blood's bundled Zig 0.17.1 toolchain is present at
   `/usr/local/include/blood-zig-0.17.1/zigroot`. There is no system Clang, so
   builds use the local wrapper:

```text
export BLOOD_CC=/home/capy/.capy/work/MONK-154/bin/cc
```

   The wrapper calls Zig's bundled Clang and translates Blood's flags
   (`--target=x86_64-unknown-linux-gnu` -> `-target x86_64-linux-gnu`,
   `-march=x86-64-v3` -> `-march=haswell`, drops GNU push/pop-state and
   pack-relative-relocs flags, adds `/usr/local` include/library paths and
   rpath). Its link step runs `bin/patch_deplibs.py` to patch ELF `.deplibs`
   sections because Zig's lld does not forward `-L` paths for Blood's
   dependent-library specifiers and otherwise fails on `wayland-client`. A
   normal Clang 19+ host should not need this wrapper or the patches.

These paths and the wrapper are local toolchain workarounds; the reproducible
part in this repository is the package, lock and commands below.

## Commands verified

With `PATH="$HOME/.blood/bin:$PATH"`, the wrapper above, and the local sparse
mirror/cache for package fetch:

```sh
export PATH="$HOME/.blood/bin:$PATH"
export BLOOD_CC=/home/capy/.capy/work/MONK-154/bin/cc
export BLOOD_PKG_OFFICIAL_REPO=/home/capy/.capy/work/MONK-154/blood-mirror
export BLOOD_PKG_CACHE=/home/capy/.capy/work/MONK-154/pkg-cache
export BLOOD_THREADS=2

cd blood
blood pkg fetch    # 8 verified dependencies, ui ffi: 12 c_sources, 21 libs
blood check        # ok: check
blood build monkey.main -o /home/capy/.capy/work/MONK-154/monkey-blood
blood test         # native socket tests; see below
```

`BLOOD_THREADS=2` is required on otter-server because the cgroup pids limit is
near 2048 (mostly zombies parented to PID 1); without it Blood's native test
compile hits `thread constructor failed: Resource temporarily unavailable`.
It is a host constraint, not a package requirement.

Headless render against a seeded daemon (lavapipe + wgpu-native):

```sh
cd /home/capy/.capy/work/MONK-154
MONKEY_STATE=/home/capy/.capy/work/MONK-154/seed-state \
LD_LIBRARY_PATH=/usr/local/lib \
VK_ICD_FILENAMES=/usr/local/share/vulkan/icd.d/lvp_icd.x86_64.json \
  ./monkey-blood --headless-render monkey-home.png --frames 2
```

The window reads `$MONKEYD_SOCKET` when set, then `$MONKEY_STATE/monkey.sock`,
then `$XDG_DATA_HOME/monkey/monkey.sock`, else
`$HOME/.local/share/monkey/monkey.sock` (matching the Rust window's state-root
defaults). Verified output after wiring the UI to the daemon:

```text
ok: check
ok: built monkey.main -> /home/capy/.capy/work/MONK-154/monkey-blood
saved PNG: monkey-home.png (ok)
ui headless run (Blood + owned wgpu-native Vulkan + FreeType R8 atlas):
  last frame: 34 quads, 46 text runs, 0 strokes, 0 images, viewport 1440x900@2x
  frames: 1 paint, 0 relayout, 5 rebuild
  GPU submit: n=6 min=30 us p50=46 us p99=268 us max=268 us
```

The render above showed the seeded root bot, project bot, two live asks, the
recorded completion with its Acknowledge action, the recorded briefing result,
the `Decision inbox · Live` watcher label, the digest's honest
`no digest yet · no model endpoint configured` state, and the selected thread
in the composer.

`LD_LIBRARY_PATH=/usr/local/lib` is needed on this machine because some
transitively loaded libraries live in `/usr/local/lib`; `ui.run` returns `2` if
the window host cannot open, so headless screenshots use the shell's
`--headless-render` mode.

Blood's own `hello` package was also verified earlier: `blood test --engine vm`
passed 1/1, `blood test` passed 1/1, and `./hello-bin` printed
`hello from hello`. The upstream `ui.smoke.main` example was built with the
same compiler and rendered headless (`1 quads, 2 text runs, 3 strokes, 1
images`, 640x400@2x).

## Daemon client (`client.blood`)

Blood 0.0.19's stdlib has no HTTP client (`std/http` is absent). The client uses
a thin local Unix-socket HTTP transport built on `std.sys.Unix` and
`std.sys.Net` (`unix_http_request`), sending the same methods, paths, query
encoding and JSON bodies as the merged Rust window client
(`crates/monkey/src/client.rs`). There is no TCP listener, no remote transport,
and no new daemon route.

Implemented on `DaemonClient`:

- `unix_http_request_with_timeout(socket, request, timeout_ms)` — the same
  Unix HTTP/1.1 transport with a `std.sys.Poll` + `std.sys.Clock` read
  deadline; timeouts fail `DaemonError.Transport` with
  `"timed out reading monkeyd's answer"`. `wait_bot_inbox` uses the daemon wait
  timeout plus the Rust client's 5000 ms socket buffer; `generate_digest` uses
  70 s; other requests keep the blocking Rust-compatible path.
- `wait_bot_inbox(bot, since, timeout_ms)` — `GET /bots/{bot}/inbox/wait` with
  `timeout_ms` and optional percent-encoded `since`; parses `handshake`,
  `changed`, `timeout`, `reset`; treats a 404 `"is not a route"` as
  `WaitError.Unsupported`.
- `inbox(bot)` — `GET /bots/{bot}/inbox`; parses and validates bot kind,
  audience/actionable rows, asks, completion revisions, dispatch summary and
  pull URL.
- `briefing()` — `GET /briefing`; validates version 1, root, `needs.asks`,
  active count, completed rows, and `bots[]` summaries with `threads[]`
  (`id`, `project`, `status`, open asks, unread flag/count); used for the rail,
  bot tabs and thread selection.
- `digest(bot)` / `generate_digest(bot)` — `GET/POST /bots/{bot}/digest`;
  parses digest records, stale state, `generated` availability/note, empty and
  unsupported outcomes.
- `send_message_to_bot` / `send_person_turn` — exact composer route
  `POST /bots/{bot}/threads/{thread}/messages` with Rust-compatible payload
  (`text`, `attachments`, `reply_to`); when the thread is unknown it resolves
  the first thread from `GET /bots/{bot}` or creates one with
  `POST /bots/{bot}/threads`.
- `answer_ask` / `decline_ask` — `POST /asks/{ask}/answer` with
  `{"answer": ...}` or `{"decline": true}`; non-200/201 becomes
  `DaemonError.Refused` carrying the daemon status.
- `acknowledge_completion(bot, dispatch, revision)` —
  `POST /bots/{bot}/inbox/completions/{dispatch}/ack` with `{"revision": n}`,
  validating the returned bot/dispatch/revision/acknowledged_at.
- `InboxWatchState` / `inbox_watch_step` — the merged Rust #157 watcher state
  machine as an explicit step function: handshake (no `since`) -> cursor `C` ->
  `GET /bots/{bot}/inbox` -> `wait?since=C`; every wait reply, including
  timeouts and resets, is followed by an authoritative inbox read and cursor
  replacement. Transport, malformed, 400/404/503 failures return a backoff
  (`wait_for_ms`, 250 ms doubling to 4000 ms) and reset the cursor to
  re-handshake; an unsupported wait route falls back to one inbox read and
  finishes. The caller sleeps `wait_for_ms`; the client does not sleep inside the
  step.

`client_tests.blood` has ten fake-Unix-socket tests covering the wait handshake
and encoding, wait error classification, inbox/briefing parsing (including
`bots[]` and threads), digest GET/POST/empty/unsupported, composer turns
(existing thread, lookup, create, attachments/reply_to), ask/ack actions and
refusals, the watcher happy path/backoff/single-read fallback, and a stalled
server read timeout. `live_tests.blood` adds one opt-in probe that runs only
when `MONKEYD_SOCKET`, `MONKEYD_BOT` and `MONKEYD_THREAD` are set. The probe
requires a successful composer turn and the persisted person entry; when
`MONKEYD_EXPECT_REPLY` is set, the persisted transcript must also carry that
assistant reply.

## Live seeded monkeyd verification

The live probe was run against a real `monkeyd` built from the current branch
(`monkeyd 0.4.0`) on a seeded state root. The older prebuilt binary in
`~/.capy/work/MONK-145-target` was discarded because it lacked the current
`/briefing` route.

Build the daemon on otter-server (single cargo job to respect the pids limit):

```sh
cd /home/capy/.capy/worktrees/jam_01MAH2QK2HRKVDKYATNPDAV6M3/monkey
nice -n 10 env CARGO_BUILD_JOBS=1 RAYON_NUM_THREADS=1 \
  CARGO_TARGET_DIR=/home/capy/.capy/work/MONK-154/target \
  cargo build --offline -p monkeyd
```

Seed the fixture (the `perf-fixture.py` script creates the root bot, root
thread and project bot/thread), then add two status asks and one settled
completion:

```sh
python3 scripts/perf-fixture.py make ~/.capy/work/MONK-154/seed-state \
  --entries 4 --project-entries 2
```

With state root `S=~/.capy/work/MONK-154/seed-state`, root bot
`R=47578ec678ad41abb362cc9648d64db6`, root thread
`T=4bb6151bbb6b457b83f9d02c5a1f7509`:

```sh
mkdir -p "$S/bots/$R/asks" "$S/dispatches"
cat > "$S/bots/$R/asks/home-issue-seed-ask.toml" <<'ASK'
id = "home-issue-seed-ask"
thread = "4bb6151bbb6b457b83f9d02c5a1f7509"
at = "2026-12-23T10:00:00.000Z"
title = "Which branch should the prototype land on?"
options = ["main", "release"]
resolution = "open"
ASK
cat > "$S/bots/$R/asks/home-issue-seed-ask-decline.toml" <<'ASK'
id = "home-issue-seed-ask-decline"
thread = "4bb6151bbb6b457b83f9d02c5a1f7509"
at = "2026-12-23T10:02:00.000Z"
title = "Decline this probe proposal?"
options = ["Yes", "No"]
resolution = "open"
ASK
cat > "$S/dispatches/seed-dispatch.toml" <<'DISPATCH'
id = "seed-dispatch"
bot = "47578ec678ad41abb362cc9648d64db6"
thread = "4bb6151bbb6b457b83f9d02c5a1f7509"
assignment = "verify the Blood wire client"
state = "settled"
at = "2026-12-23T10:01:00.000Z"
branch = "omp/task/seed-dispatch"

[result]
summary = "Blood client probe finished"
changed = ["blood/client.blood"]
DISPATCH
```

Start the daemon and run the probe. The seeded asks deliberately use the
`home-issue-` prefix: real `answer_ask`/`decline_ask` asks an engine session to
resolve a pending ask, while status asks (`home-issue-*` or asks with a `watch:`
detail line) skip the engine and are saved directly. A freshly seeded state is
consumed by the probe.

```sh
cd ~/.capy/work/MONK-154/seed-state
exec /home/capy/.capy/work/MONK-154/target/debug/monkeyd \
  --state /home/capy/.capy/work/MONK-154/seed-state serve \
  > daemon-current.log 2>&1
```

```sh
cd blood
export PATH="$HOME/.blood/bin:$PATH" \
  BLOOD_CC=/home/capy/.capy/work/MONK-154/bin/cc \
  BLOOD_PKG_OFFICIAL_REPO=/home/capy/.capy/work/MONK-154/blood-mirror \
  BLOOD_PKG_CACHE=/home/capy/.capy/work/MONK-154/pkg-cache \
  BLOOD_THREADS=2
MONKEYD_SOCKET=/home/capy/.capy/work/MONK-154/seed-state/monkey.sock \
MONKEYD_BOT=47578ec678ad41abb362cc9648d64db6 \
MONKEYD_THREAD=4bb6151bbb6b457b83f9d02c5a1f7509 \
  blood test
```

Verified result with the seeded fixture:

```text
ok listed=0 picked=24 executed=24 passed=24 failed=0 skipped=0 refused=0
```

The live composer step requires a successful turn: the probe calls
`send_person_turn`, requires the returned target thread, and checks the thread
transcript. When `MONKEYD_EXPECT_REPLY` is set, the persisted transcript must
also contain that assistant reply. A deterministic loopback
OpenAI-compatible endpoint (`blood/mock_openai.py`) exercises the real `omp`
engine without a model credential:

```sh
# 1. Start the loopback model double; it prints its 127.0.0.1 port.
python3 blood/mock_openai.py \
  --reply "Live composer reply from mock model" \
  --log ~/.capy/work/MONK-154/mock-openai.log
```

Seed a fresh state as above, then point `[engine]` at `omp` and the loopback
provider. Leave `[model]` empty for this layer so the digest stays honest
(`no model endpoint configured`) while the engine uses its own provider:

```toml
[model]
base_url = ""
model = ""

[engine]
kind = "omp"
model = "local/test"
key_file = "fixture.key"
agent_dir = "engine/omp"
```

Write `<state>/engine/omp/models.yml` with provider `local`, model id `test`,
`baseUrl = "http://127.0.0.1:<port>/v1"`, and `apiKey: MOCK_API_KEY`; the
daemon exports the 0600 `fixture.key` bytes under that environment name.
`blood/mock_openai.py` answers streaming chat completions with SSE and
non-streaming ones with one JSON completion; it logs only the path, model,
stream flag, tool names, the last user text tail and reply (never headers or
keys).

Run the probe with the mock reply pinned:

```sh
MONKEYD_SOCKET=$S/monkey.sock \
MONKEYD_BOT=47578ec678ad41abb362cc9648d64db6 \
MONKEYD_THREAD=4bb6151bbb6b457b83f9d02c5a1f7509 \
MONKEYD_EXPECT_REPLY="Live composer reply from mock model" \
  blood test
```

Observed on otter-server with real `omp 19.6.1` and the loopback endpoint:
`POST /bots/{root}/threads/{thread}/messages` returned `201` in about one
second with a person entry `Blood live wire probe` and a captain entry
`Live composer reply from mock model`; the mock recorded
`POST /v1/chat/completions` with model `test`, `stream: true`, the Monkey
host tools and the person text last. otter-server's pids cgroup sits near its
limit, so the run used a local `MONKEY_OMP` wrapper that prepends
`~/.bun/bin` to `PATH` and sets `RAYON_NUM_THREADS=1`,
`TOKIO_WORKER_THREADS=1` and `UV_THREADPOOL_SIZE=1` before `exec omp "$@"`;
without that, omp-natives fails its rayon thread pool with `Resource
temporarily unavailable` (`EAGAIN`). A normal host with thread headroom needs
no wrapper. This verifies the real omp engine path through a loopback
OpenAI-compatible endpoint; a remote/paid model endpoint was not used.

The live probe exercised and observed against this daemon:

- `GET /bots/{root}/inbox`: two asks and one completion (`revision: 0`,
  summary `Blood client probe finished`).
- Watcher: handshake cursor, authoritative inbox read, then timeout wait with
  `since=<cursor>` returning the same cursor and another inbox read.
- `GET /briefing`: version 1, root bot, two bots with threads, two asks, one
  completed dispatch.
- `GET /bots/{root}/digest`: `digest: null`, `generated.available: false`,
  note `no model endpoint configured`; `POST` returned `409 no model endpoint
  configured` (mapped to `DaemonError.Refused`).
- Composer: `POST /bots/{root}/threads/{thread}/messages` returned `201`,
  persisted the person entry `Blood live wire probe`, ran a real omp turn
  against the loopback model double and stored the captain reply
  `Live composer reply from mock model`; the probe asserted the transcript
  contains both. Fake-socket tests still cover fast 201 success and 502
  refusal.
- Actions: answering `home-issue-seed-ask` saved `resolution = "answered"` /
  `answer = "main"`; a second answer returned `400`; declining
  `home-issue-seed-ask-decline` saved `resolution = "declined"`; inbox asks
  went to zero.
- Completion acknowledgement: `POST .../completions/seed-dispatch/ack` wrote
  `bots/<root>/dispatch-acks/seed-dispatch-0.toml`; the next inbox read had no
  completions. `GET /bots/{root}/inbox` after the probe was
  `{"asks":[],"completions":[],"kind":"root",...}`.

With `MONKEYD_*` unset, the live probe returns early and all package tests still
pass. The composer success path is verified live above through real omp and the
loopback model double. Digest record parsing, live stale/empty generation and
unsupported-route responses, pull URLs in completions and bot-switch
generations are still verified by the fake-socket, model and runtime tests; the
live fixture for this layer leaves `[model]` empty, so live digest GET/POST
only exercise the honest unavailable/`409` path.

## Runtime harness and wired UI

`app_state.blood` is a pure model of the window: `Model` holds briefing,
selected bot/thread/tab, inbox snapshot, watch generation/status, digest
GET/POST state, action pending/error/notice, composer draft/send state, and
briefing/results expansion. `Msg` is the UI intent; `WorkerEvent` is a worker
result; `Effect` is either a `DaemonRequest` or a `WatchInput`. Model methods
are tested without services in `app_state_tests.blood` (ten tests).

`runtime.blood` owns the side effects:

- a command worker reads `DaemonRequest` values sequentially and calls
  `DaemonClient`, emitting one typed `WorkerEvent` per request;
- a watcher manager runs `inbox_watch_step`, emits inbox snapshots and watch
  status (`connecting`, `live`, `retrying`, `unsupported`), backs off with
  cancellable 50 ms sleep slices, and uses `race` with a 50 ms target-input poll
  so a bot switch cancels the old long-poll promptly;
- `run_window` opens a `ui.app.Runner` window, declares the `Monkey` window and
  a 50 ms `Shell.every("daemon-drain")` timer, drains events into the model,
  dispatches effects, closes the channels and joins the worker tasks on exit.

`runtime_tests.blood` covers the cancellable sleep helper, a fake-socket runtime
composer success/refusal flow through the real command worker and model, and an
opt-in live harness that runs the real worker, watcher and model together
against a freshly seeded daemon:

```sh
MONKEYD_RUNTIME_SOCKET=$S/monkey.sock \
MONKEYD_RUNTIME_BOT=47578ec678ad41abb362cc9648d64db6 \
MONKEYD_RUNTIME_THREAD=4bb6151bbb6b457b83f9d02c5a1f7509 \
MONKEYD_RUNTIME_EXPECT_REPLY="Live composer reply from mock model" \
  blood test
```

Observed on a fresh seeded state:

```text
ok listed=0 picked=24 executed=24 passed=24 failed=0 skipped=0 refused=0
```

The harness waits for briefing, root bot/thread selection, digest GET and a
live watcher; switches to the project bot inbox and back Home (new watcher
generations load the new inbox and digest); answers the first ask, declines the
second, acknowledges the seeded completion, triggers the explicit digest POST
(`409 no model endpoint configured` shown raw), and reloads digest GET. When
`MONKEYD_RUNTIME_EXPECT_REPLY` is set it then drafts `Blood runtime live
probe`, sends it through `Msg.Send` and the real command worker, waits for
`Sent to Monkey` with the draft cleared, and verifies the persisted transcript
contains the probe text and the expected assistant reply (observed with real
omp and `blood/mock_openai.py`, 24/24). With the variable unset the harness
skips the composer step so a fixture without an engine cannot block. It is
opt-in because it consumes the seeded asks and completion.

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

- bot rail built from `briefing.bots[]` (root first as sent, then project and
  specialist bots) with each bot's open-ask badge, `Add a project`; offline,
  loading and empty rail states are shown honestly;
- bot tabs: `Home` plus one `Inbox · <bot name>` per bot;
- two-line briefing from the active bot's `catch_up` and the digest state
  (`summary_fact` / `summary_status`), with `Full briefing` and explicit
  `Generate summary` / `Refresh summary` controls; the POST is never sent on
  load, only when the person clicks; `Reload summary` retries the GET;
- `Full briefing` shows recorded briefing counts, digest lines with refs,
  suggestions and the daemon's generated-availability note, or the raw load
  error/empty state;
- decisions column from the active bot's inbox snapshot (with the root
  briefing asks as the pre-inbox fallback): actionable asks show all their
  option buttons plus a quiet `Decline`; child/parent-addressed asks render
  read-only; pending and raw action errors are visible;
- quiet results column from recorded `briefing.completed[]` rows only (filtered
  to the selected bot on an inbox tab): summary, bot, recorded state/applied
  label and recorded pull ref/URL; no live GitHub check or PR status claim;
  `View all` / `History` toggles the row cap; expanding shows dispatch id, raw
  pull URL and applied note; the footer says pulls/checks are not fetched live;
- `Completions · n` ack list from `inbox.completions[]` with the revision ack
  call, per-row pending label and raw refusal errors;
- centered composer targeting the selected bot and selected thread; thread
  chips select a thread when the bot has threads and the meta line shows the
  selected thread id; empty sends and duplicate sends are ignored; `Sending…`
  persists until the worker replies; success clears the matching draft and
  shows `Sent to <bot>`, failure keeps the draft and shows the raw error;
  `Attach` states honestly that attachments are not wired in this prototype;
- honest watch labels: `Live`, `Connecting`, `Reconnecting`, `Single read`,
  `Offline`, with retry controls for briefing/inbox errors.

Current prototype limits:

- The mascot/brand continuity stays from `brand/`: this first prototype uses the
  `M` monogram and `monkey` wordmark. The `Runner` window path does not upload
  image assets yet; the next pass should use the low-level
  `ui.Window.upload_image` path to load the real mascot PNG from `brand/`
  without re-encoding it.
- The system sans font is used; Inter/Noto is not bundled or confirmed in this
  environment.
- There is no physical desktop or screen reader on otter-server, so the render
  is verified by headless PNG output and visual inspection only.
- Results/pulls are limited to recorded briefing `completed[]` entries and
  recorded pull refs/URLs; this layer does not call `GET /pulls`,
  `POST /pulls/get` or `POST /pulls/checks`, so no live PR status, draft flag
  or check verdict is shown.
- Composer POST can wait while the daemon starts the configured engine; the
  window stays in its `Sending…` state and the worker has no client timeout for
  that route (matching the Rust client). The live client probe and live runtime
  harness now verify the 201 turn-success path end to end through real `omp`
  and the loopback `blood/mock_openai.py` endpoint (person entry plus captain
  reply persisted). A remote/paid model endpoint was not used, and the host's
  pids pressure required the thread-limited `MONKEY_OMP` wrapper described
  above. Fake-socket tests still cover 201 success and 502 refusal without an
  engine.
- Digest record rendering, live stale states, empty generation and unsupported
  routes are still verified by fake-socket, model and runtime tests; the live
  fixture for this layer leaves `[model]` empty, so live digest GET/POST only
  exercise the honest unavailable/`409` path. A live digest record through an
  explicit Generate call is the next layer.
- Attachments are not wired (`Attach` only states that honestly); no file
  picker or image upload yet. The mascot monogram remains until the separate
  `ui.Window.upload_image` layer.
- Engine-driven ask resolution is still covered by the daemon's own session
  behavior and fake-wire action tests; seeded status asks (`home-issue-*`)
  resolve directly in the live probes.

## Wire contract

The Blood window is a driving adapter: it holds no product rule and never writes
daemon or domain code. The client mirrors the merged Rust daemon shapes rather
than inventing fields:

| UI surface | merged daemon source |
|---|---|
| two-line briefing, completion evidence, linked pulls | `GET /briefing`, `GET /bots/{id}/digest` |
| decisions (`Needs you`, actionable flag, proposal ask) | `GET /bots/{id}/inbox`; change hint `GET /bots/{id}/inbox/wait?timeout_ms=...&since=<cursor>` |
| completions and acknowledgement revisions | `GET /bots/{id}/inbox` + `POST /bots/{id}/inbox/completions/{dispatch}/ack` |
| results column, recorded pull refs | `GET /briefing` completed rows (recorded refs only; `/pulls` routes not called in this layer) |
| bot list, bot tabs and thread chips | `GET /briefing` `bots[]` and `threads[]` (root first as sent) |
| composer send | `POST /bots/{bot}/threads/{thread}/messages` (new thread: `POST /bots/{bot}/threads`) |
| ask answer / decline | `POST /asks/{ask}/answer` with `answer` or `decline` |

Captain/Monkey rulings applied to the client: the inbox wait-hint contract from
`docs/inbox.md` (#155) with Rust watcher parity (#157), the exact Rust composer
person-turn route and payload, local Unix socket only (no TCP), and a thin local
transport helper because Blood 0.0.19's stdlib has no HTTP client. No daemon or
domain code changed.
