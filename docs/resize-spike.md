# Memory spike while resizing the window

Status: a known limitation, accepted on 2026-12-18 (phase 3). Not fixed.
Phase 3 keeps the 16-point resize steps and the resize log, which make it
smaller and easier to measure.

**What happens.** Resizing the window with the mouse on a 200 % screen makes
private bytes jump to hundreds of MB, far over the 40 MB Oxward aims for, and
they come back to about 46 MB roughly 20 s after the drag ends. Moving the
window costs nothing, and nothing else in Oxward does this. CPU is about
0.8 s per second while dragging, then idle.

**Cause.** The graphics driver (OpenGL on the Intel Iris Xe, driver
31.0.101.4644) keeps about 1.1–1.2 MB for every frame drawn at a new window
size, and frees it some 20 s later, probably on a timer rather than when
the GPU is done (a hint from one run, see the `glFinish` stand-in below). On
an integrated GPU the driver's memory counts as the process's private bytes.
The cost follows the number of frames drawn at a new size, not the number of
different sizes. In a fast drag the window grows 100–250 px per frame, far
more than one 32 px step, so nearly every frame is a new size anyway; the
steps only merge frames in slow drags.

**The app can't throttle the frames.** eframe 0.38.1 paints synchronously on
every `WindowEvent::Resized` (`src/native/glow_integration.rs` around line
1052 and `src/native/run.rs` around line 128) before the app gets a say, and
glutin's WGL surface resize is a no-op, so there is no hook between the
resize event and the paint.

**Measured** (hand test on 2026-12-18, demo replay, 200 % laptop screen, one
corner drag of about 20 s each, single runs):

| | Without steps | With 16-point steps |
| --- | --- | --- |
| Peak private bytes | 642 MB | 397 MB (−38 %) |
| Different sizes | 463 | 73 |
| Size changes | about 505 | about 335 |
| Back to about 46 MB after letting go | about 26 s | about 20 s |

Also seen:

- A scripted `SetWindowPos` resize (`scripts/resize.ps1`: 30 steps out and
  back, about 3 s) reproduces it: about 226–249 MB. It bypasses the resize
  steps, which Windows only applies to a mouse drag.
- Earlier real sessions (2026-12-17, without the steps) peaked at 390–540 MB
  while resizing, and one 36-minute session at 505 MB.
- A separate, smaller issue: about +48 MB while the window sits on the
  100 % external monitor. The cause is unknown.

**What was tried.**

- Resize steps of 16 points: −38 % peak, as above. Kept.
- A stand-in for `glFinish` (a screenshot read-back after each frame at a
  new size, since `glFinish` itself needs `unsafe`, which the workspace
  forbids): worse, 615–673 MB in one smoke run, though its read-back buffers
  (about 12 MB each) are counted in. It hints that the driver frees on a
  timer and not when the GPU finishes.
- Vsync off: no change.
- Not tried: forcing Oxward onto the NVIDIA GPU (Windows graphics settings)
  or a 100 % screen only, to confirm it is the Intel driver and the scale.

**Fix options.**

1. A CPU renderer (see [backlog.md](backlog.md#window)): no GL driver, so no spike, and 6 MB
   instead of 25.6 MB at rest. It needs a crate that has grown up since
   `egui_software_backend` 0.0.3.
2. Fixed window sizes picked in the settings (say small, medium and large)
   instead of free resizing. Simple, but takes away something users expect.
3. An upstream egui/eframe change that throttles or coalesces the resize
   repaints on Windows. Mind the flicker that eframe's comment on egui issue
   #903 warns about: eframe paints inside the resize event because, if it
   doesn't, the compositor assumes the window doesn't want to redraw and the
   window flickers.

**Reproduce and measure.** From the repo root, with a release build:

```powershell
cargo build --release
$env:RUST_LOG = 'oxward=info,oxward_ui=debug'
pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\resize.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
```

By hand: once the window is up, leave it alone for about 10 s, drag a corner
for about 20 s on the 200 % screen (big and small movements, slow and fast),
let go and leave it alone while the memory comes back. Or, in a second
terminal, run `pwsh -NoProfile -File scripts/resize.ps1`: the worst case,
since it bypasses the steps. To compare with and without the steps, comment
out `send_resize_steps` in `App::logic` (`crates/oxward-ui/src/window.rs`).

Read a run: `Import-Csv target\spike\resize.csv | Measure-Object private_mb
-Maximum` for the peak (the script's own table also shows the peak the OS
tracked). Release builds log to `%LOCALAPPDATA%\Oxward\oxward.log`, and the
next start moves it to `oxward.old.log`, so copy it away. Its `Resize burst
over: 119 frames, 31 sizes, 2.7 s, ...` line (info) says how many frames and
how many different sizes one drag drew; `Resize to ...` lines (debug) show
each size, and the font atlas size is logged at debug level too. Keep the
`oxward=info` part in `RUST_LOG`: setting it replaces the default filter.

**The full investigation** (the live sessions, the suspects ruled out, the
test switches and the smoke tests) is in git history as
`docs/MEMORY_SPIKE.md`: `git show 564a42d:docs/MEMORY_SPIKE.md`.
