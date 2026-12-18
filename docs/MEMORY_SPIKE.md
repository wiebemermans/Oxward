# Open investigation: memory spikes while resizing the window

**Status: cause found, not fixed.** Resizing the window, by mouse or by
script, makes the private memory jump to hundreds of MB (390–540 MB in the
hand tests) until it is freed 10 to 17 s after the last resize (see "Found"
below). This note is the hand-off for whoever fixes it: once fixed, record
the outcome in [ROADMAP.md](ROADMAP.md) (phase 3) and the README, and
delete this file.

## What was seen

On 2026-12-17, the release build of `phase-3` (commit `1d69796`, eframe
0.38.1 on glow, `system_fonts` on, tray, champion icons) ran for 36 minutes
through one real session. The user saw no problems on screen. The log
(`%LOCALAPPDATA%\Oxward\oxward.log`, times UTC) was clean, no warnings:

```text
18:00:05  started, waiting for the client
18:00:58  connected; in the client -> lobby -> queue
18:03:32  match found -> queue (a declined ready check) -> match found
18:03:53  champ select
18:06:23  queue (a dodge)        -> 18:07:00 match found
18:07:11  champ select
18:10:37  in game                -> 18:33:25 post game
18:34:00  client closed, waiting again
```

Read from the still-running process afterwards (`Get-Process`, while it
sat waiting with no client, window state unknown):

| Counter | Peak | Afterwards |
| --- | --- | --- |
| Working set | 587.4 MB | 74.6 MB |
| Private bytes (`PeakPagedMemorySize64` = peak commit) | **505.4 MB** | 48.9 MB |
| Private working set (Task Manager's Memory) | not tracked | 19.9 MB |
| Virtual | 4,936 MB | |

CPU was fine: 19.8 s over 36 min (under 0.05 % of 20 logical CPUs).
11 threads, 418 handles, 76 DLLs; the biggest are Intel's graphics stack:
`igc64.dll` (Intel Graphics Compiler, the shader compiler, 61.8 MB image),
`igxelpicd64.dll` (Intel's OpenGL driver, 17.2 MB), `igdgmm64.dll`.

So the spike was **private memory**, allocated and freed again, not
memory-mapped font files (those aren't private). When it happened is
unknown: Task Manager wasn't open and nothing samples memory over a session.

For comparison, measured earlier the same day with `scripts/measure.ps1`
(peak private working set, 30–45 s runs): 24.6 MB waiting, 24.7 MB hidden in
the tray, 28.5 MB on a replayed champ select with demo data, 30.8 MB with 5
champion icons; peak private bytes stayed under ~50 MB in those runs.

## Second session: sampled every 2 s (the lead)

Same build, an ARAM on 2026-12-17, sampled by a script that started Oxward
and wrote `Get-Process` and the WMI private working set every 2 s (times UTC):

| Time | Phase | Private WS (Task Manager) | Private bytes |
| --- | --- | --- | --- |
| 18:46–18:47:51 | waiting, client, lobby | 24–27 MB | 43–45 MB |
| 18:47:54 | lobby, ~6 s in | 66 MB (+39 MB in one sample) | 85 MB |
| 18:48:07 | champ select starts | 92 MB (+23 MB) | 107 MB (peak 112) |
| 18:48:15 | champ select | 38 MB | 53 MB |
| 18:48:53–19:11 | in game, post game | 36 MB, flat | 49 MB |

- The spike is not the game's start: in game the memory is flat and the CPU
  quiet for 23 minutes.
- It came in two bursts, each freed again within ~20 s. CPU used 3.6 s in
  those 20 s (idle is ~0.1 s per minute), so something was redrawing a lot.
- The peak was 112 MB this time, against 505 MB in the first session, so it
  depends on what happened, not on a fixed cost.
- After champ select Oxward settles at 36 MB, 11 MB above its start (icon
  textures, a bigger font atlas). That's inside the 40 MB budget.

**What the user did at the first burst:** they **moved and resized the
Oxward window** in the lobby, just before queueing. The window was on the
laptop's built-in 14" screen, **2880 × 1800, most likely at 200 % scale**.
The game was on an external **1920 × 1080** monitor (100 %), so the window
may also have crossed between screens of different scale.

**Working theory:** while a window is dragged or resized, eframe repaints
many times a second. At 200 % the framebuffer is 2× in each direction, and
the Intel GL driver allocates new back buffers for each size and frees the
old ones late, which gives a burst that drains away. Crossing to a monitor
of another scale also makes egui rebuild its font atlas at the new
`pixels_per_point`. How much the window was dragged would explain 112 MB
against 505 MB.

**Next step, no League needed:**

1. Run a replay on the laptop screen, under the sampler at 1 s or faster.
2. Script the window, by PID, with user32 `SetWindowPos` or `MoveWindow`
   via PowerShell `Add-Type`:
   - resize it in steps (for example 30 sizes over 3 s)
   - move it within the laptop screen
   - move it to the external monitor and back
   Do each on its own, with quiet gaps between, and see which one bursts.
3. Log `pixels_per_point`, the inner size and the font atlas size at debug
   level, to see what changes.
4. Possible fixes, depending on the cause:
   - make the driver release buffers sooner (`glFinish` or a vsync or
     swap-interval setting)
   - skip redraws or throttle them while a resize is in progress
   - cap the font atlas
   - check whether eframe's `glow` path recreates the surface on every resize

**Tried on 2026-12-17: a first scripted run showed no growth.** A demo
replay (`--speed 0.25`, champ select on screen, no icons since replays have
none) under a 5-per-second sampler. Its window was moved and resized from
another process with `SetWindowPos` (no activation):

- 40 resize steps on the 200 % laptop screen
- 40 move steps within it
- jumps to the 100 % monitor and back
- 40 resize steps there
- 120 resize steps on the laptop

Private bytes stayed at 45 MB throughout (peak 48 MB). That script's step
sizes and timing weren't recorded, and CPU wasn't sampled, so it's
unconfirmed that the window even redrew. A scripted resize with recorded
steps did reproduce the spike the next day (see "Smoke test of these
switches (2026-12-18)" below), so this run doesn't show that scripted
resizes are harmless.

At the time that left two differences from the real session:

1. **A real mouse drag:** Windows' modal move/size loop
   (`WM_ENTERSIZEMOVE`), in which eframe keeps rendering, with the window
   active and focused. Not needed after all: the later scripted resize
   reproduced the spike without it. Only `OXWARD_RESIZE_STEP` still needs a
   drag, because winit applies it in `WM_SIZING`.
2. **Live mode:** icons, Riot lookups, client traffic. But the first burst
   came in the lobby, before any of those, and the tests below reproduce it
   on a replay without them.

What followed was a hand test: the user dragged and resized the replay
window while a sampler ran, with CPU sampled too (next section). Not tried
yet: the same in live mode with the League client open.

## Found: resizing the window with the mouse (2026-12-17)

Hand test: a demo replay (`--speed 0.2`) on the 200 % laptop screen,
sampled 4 times a second (a throwaway sampler, see the end). The user did
these steps in order, with pauses between them:

| Seconds | Action (from the timing) | Private bytes | CPU |
| --- | --- | --- | --- |
| 0–15 | still | 45 MB | idle |
| 20–35 | drag the window around the laptop screen | 45 MB, flat | ~0.4 s/s |
| 57–80 | **resize by a corner** | **up to 391 MB** | ~0.8 s/s |
| 80–90 | let go | 391 → 86 → 47 MB | idle |
| 95–130 | on the 100 % external monitor | 67–94 MB | busy at first |
| 135–150 | back on the laptop | 80 → 46 MB | idle |
| 160–180 | a long resize | **up to 540 MB** | ~0.8 s/s |

- **Resizing is the cause.** Moving costs nothing. Sitting on the other
  monitor costs about +48 MB while it's there, maybe from egui rebuilding its
  font atlas at 100 % next to the 200 % one.
- **Everything is freed** within about 10 s of letting go.
- **The size grows with how long the resize lasts.**
- **A scripted `SetWindowPos` resize reproduces it too**, so no mouse is
  needed. The first scripted run (2026-12-17, above) showed no growth, but
  its steps and timing weren't recorded and CPU wasn't sampled, so it may not
  have redrawn. A later run with recorded steps did reproduce it: see "Smoke
  test of these switches (2026-12-18)". A drag and a scripted resize both make
  winit/eframe render frames at every new size (59 frames for 30 sizes in the
  scripted run). Most likely the Intel OpenGL driver allocates new back
  buffers for each size and destroys the old ones lazily, at 2× resolution on
  the 200 % screen.

**Fix ideas, to try in this order:**

1. Measure the same test (a hand drag, or `scripts/resize.ps1`) with vsync
   off and on (`NativeOptions::vsync`). Also try calling `glFinish` (or
   forcing an idle) after a resize: check egui_glow's `Painter` and glutin's
   surface resize (`GlutinWindowContext::resize`). A single run with the
   `OXWARD_GL_FINISH` stand-in peaked higher (615–673 MB, with its read-back
   buffers counted in), which hints that the driver frees on a timer and not
   when the GPU is done, so `glFinish` is unlikely to be the fix.
2. Throttle redraws during a live resize: don't render faster than, say,
   every 50 ms while a `WM_SIZE` storm is going on. eframe offers no hook,
   but `App::logic` can see `ViewportInfo.inner_rect` changing, and the app
   requests few repaints anyway; find what triggers the per-size frames
   (winit's `RedrawRequested` on resize).
3. Check the NVIDIA GPU (force Oxward onto it via Windows graphics settings,
   just to compare) and a 100 % screen, to confirm it's the Intel driver
   and the scale.
4. Fall back: a fixed width (only the height resizable), or the CPU renderer
   from the backlog (`egui_software_backend`, 6 MB, no GL driver at all),
   which would remove the driver's allocations entirely.

Then record the outcome in ROADMAP phase 3 and the README, and delete this
file.

The samplers were throwaway scripts, not in the repo. Each one started
Oxward and then, in a loop every 0.25–2 s, appended a CSV line with the
elapsed time, `PrivateMemorySize64`, `PeakPagedMemorySize64` (peak private
bytes), `WorkingSet64`, `TotalProcessorTime`, and optionally the WMI
`Win32_PerfRawData_PerfProc_Process.WorkingSetPrivate` (Task Manager's
Memory; slow, about 150 ms a query). Something like this, in PowerShell:

```powershell
$p = Start-Process target\release\oxward.exe -PassThru -ArgumentList '--replay', 'crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl', '--demo', '--speed', '0.2'
$clock = [Diagnostics.Stopwatch]::StartNew()
while (-not $p.HasExited -and $clock.Elapsed.TotalSeconds -lt 180) {
    $p.Refresh()
    '{0:F2},{1:F1},{2:F1},{3:F2}' -f $clock.Elapsed.TotalSeconds, ($p.PrivateMemorySize64 / 1MB),
        ($p.PeakPagedMemorySize64 / 1MB), $p.TotalProcessorTime.TotalSeconds | Add-Content samples.csv
    Start-Sleep -Milliseconds 250
}
Stop-Process -Id $p.Id
```

That sampler is now `scripts/measure.ps1 -Csv`, described in the next
section.

## Test switches and how to run the tests

The release build now carries logging for resizes, and three temporary
switches, so that one `cargo build --release` can run every test case. None of
it fixes anything. The switches are environment variables, read once when the
window opens (`crates/oxward-ui/src/test_switches.rs`, used in `window.rs`,
every use marked "temporary"); take them out with the fix.

### The sampler

`scripts/measure.ps1 -Csv <file>` appends one line per sample to the file
(a header row first, if the file is new): `elapsed_s`, `utc` (ISO 8601, to the
millisecond, so it lines up with `oxward.log`), `working_set_mb`,
`private_mb`, `peak_private_mb` (`PeakPagedMemorySize64`, the peak the OS
tracked itself, so it also catches a spike between two samples),
`private_ws_mb` and `cpu_s`. `-Interval 0.25` samples four times a second.
`-NoPrivateWs` skips the WMI query for the private working set (about 150 ms),
which fast sampling needs; that column stays empty. The summary at the end
also shows the OS-tracked peak ("Peak private bytes, OS") and which
`OXWARD_*` switches were set. The script still only stops the process it
started, by its id.

### The scripted resize

`scripts/resize.ps1` resizes the window by script, so a case can run without
a hand on the mouse. It finds the one running `oxward` process (or takes
`-ProcessId`; with none or several it stops and says so), waits for its
window, settles for 3 s, then grows the window with `SetWindowPos` in
`-Steps` steps (30) of `-StepX` x `-StepY` pixels (6 x 4), `-DelayMs` (30)
apart. It then goes back to the original size the same way, in reverse, so
the size eframe saves in `window.ron` ends where it started and every run
starts from the same size (`-NoShrink` skips going back; an interrupt with
Ctrl+C still puts the size back). It prints the window size before, at the
largest and after, and the UTC time of the first and last step, in the same
form as the CSV's `utc` column, so the run lines up with the CSV and with
`oxward.log`. It never starts or stops a process and touches only that one
window. If the process or the window goes away, or the window doesn't end at
its original size, it says so and exits non-zero.

- The sizes are physical pixels of the whole window, frame included, so a bit
  bigger than the inner size in `oxward.log`. The script switches itself to
  per-monitor DPI awareness for the run. The throwaway helper of the smoke
  test below didn't: as a DPI-unaware PowerShell it got every size scaled by
  2 on the 200 % screen, so its "+6 x +4" steps were +12 x +8 physical
  pixels (the log shows it: 1076 x 1217 to 1436 x 1457 is 30 steps of
  12 x 8). To repeat that exact test, use `-StepX 12 -StepY 8`.
- This is a scripted resize, not a mouse drag: no modal size loop and no
  `WM_SIZING`. It reproduces the spike anyway (see the smoke test), but
  `OXWARD_RESIZE_STEP` doesn't apply to it, so that case still needs a hand
  drag.

### The logging

`RUST_LOG=oxward=info,oxward_ui=debug` turns on everything below. Setting
`RUST_LOG` replaces the default filter, so keep the `oxward=info` part. (The
default, `oxward=info,oxward_lcu=info`, already shows `oxward_ui` at info
level: a target filter matches by prefix, so `oxward=` covers `oxward_ui`,
`oxward_lcu` and `oxward_riot`. `oxward=debug` would work too, but it also
turns on the client and Riot crates' debug output.)

| Level | Line | Means |
| --- | --- | --- |
| info | `Test switches on (...): ...` or `none on` | Once at start-up: which switches this run had. |
| info | `Resize burst over: 59 frames, 30 sizes, 1.4 s, 1076x1217 -> 1436x1457 px at 2 px/pt` | One line per burst of size changes, 0.5 s after the last one. Frames painted from the first change to the last, how many different sizes the window got, how long it took, the size before and after, and `pixels_per_point`. |
| debug | `Window starts at WxH px at S px/pt (frame N)` | The first frame. |
| debug | `Resize burst starts, now ...`, `Resize to ...` | Every change of size or of `pixels_per_point`, with the number of the painted frame. |
| debug | `Font atlas is WxH px (frame N)` | egui's glyph texture, when its size changes. |
| debug | `Resize steps of N points sent at S px/pt.` | `OXWARD_RESIZE_STEP` took effect. |

A frame is one `ui()` call. While a burst goes on, the window asks for one
more frame 0.7 s after each, so that something is there to close the burst
with after the mouse is let go. When nothing is being resized it asks for
nothing, and the idle CPU stays at 0.

### The switches

| Variable | Does |
| --- | --- |
| `OXWARD_RESIZE_STEP=<points>` (unset or 0: off) | The window can only be resized in whole steps of this many points (16 points are 32 pixels at 200 %), so a drag makes far fewer different sizes. Sent as `ViewportCommand::ResizeIncrements` in the first pass, and again when `pixels_per_point` changes. winit applies it only while Windows sizes the window (`WM_SIZING`), so it takes effect for a mouse drag, not for `SetWindowPos`. |
| `OXWARD_GL_FINISH=1` | After a frame in which the size changed, the driver is made to finish all its drawing. See below. |
| `OXWARD_VSYNC=0` | Swaps don't wait for the display (`NativeOptions::glow_options.vsync = false`; the default is on). |

`OXWARD_GL_FINISH` is a stand-in for `glFinish`, not the call itself: the
workspace has `unsafe_code = "forbid"`, which a crate can't lift, and glow's
`finish` is `unsafe`. Instead the window asks for a screenshot
(`Context::request_screenshot`). eframe then reads the frame back with
`glReadPixels` after painting and before the swap, and a read-back can't return
before the driver has drawn everything. Things to know when comparing numbers:

- The screenshot is applied after the frame that asked for it, so the read-back
  happens in the next frame. That frame is asked for by the command itself, so
  a drag paints about one extra frame per size (the log's frame count goes up).
  It has the same size, asks for nothing, and so nothing loops.
- Each read-back allocates two buffers of width x height x 4 bytes (about
  12 MB each for 1800 x 1700 pixels) and drops them at once. The peak
  includes those, so a higher peak with this switch isn't proof by itself that
  finishing the work makes things worse. Look at how the curve falls after the
  mouse is let go, too.

### Running the cases

Build once, and clear the switches and set the log filter in each PowerShell
window you test from (run everything from the repo root):

```powershell
cargo build --release
Remove-Item Env:OXWARD_RESIZE_STEP, Env:OXWARD_GL_FINISH, Env:OXWARD_VSYNC -ErrorAction SilentlyContinue
$env:RUST_LOG = 'oxward=info,oxward_ui=debug'
```

Then one block per case. Each starts the replay window, samples it for 60 s
four times a second, and files the CSV and the log under `target\spike\` (git
ignores `target`). A release build logs to `%LOCALAPPDATA%\Oxward\oxward.log`,
not to the console, and every start moves the previous log to `oxward.old.log`,
so each block copies the log away when the run is over.

**By hand, while a run goes (60 s):** wait for the window (about 2 s), leave it alone
for about 10 s, then grab a corner and drag for about 20 s on the 200 % laptop
screen, big and small movements, slow and fast, and let go. Leave the window
alone for the rest: the interesting part is how long the memory takes to come
back. Do each case the same way, and the baseline twice to see how much a
case varies. The window opens at the size it was left at (`window.ron`, saved
while it runs), so a run starts where the last one ended; the log's
`from -> to` says what each drag covered.

**By script instead:** start a block's `measure.ps1` command in one
PowerShell window and, as soon as the window is up (about 2 s), run
`scripts/resize.ps1` in a second one, from the repo root. For example, the
baseline:

```powershell
# window 1
pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\resize.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
Copy-Item "$env:LOCALAPPDATA\Oxward\oxward.log" target\spike\resize.log   # when the run is over

# window 2, once the window is up
pwsh -NoProfile -File scripts/resize.ps1
```

The script settles for 3 s, resizes for about 3 s and puts the size back, so
the rest of the 60 s shows how the memory comes back. Set the switches in
window 1, as the blocks do; window 2 needs none. This works for the baseline
and for the `OXWARD_GL_FINISH` and `OXWARD_VSYNC` cases. Case 2, the resize
steps, needs the hand drag.

```powershell
# 1. Baseline: no switches
pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\baseline.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
Copy-Item "$env:LOCALAPPDATA\Oxward\oxward.log" target\spike\baseline.log
```

```powershell
# 2. Resize steps of 16 points (needs the hand drag)
$env:OXWARD_RESIZE_STEP = '16'
pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\step16.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
Copy-Item "$env:LOCALAPPDATA\Oxward\oxward.log" target\spike\step16.log
Remove-Item Env:OXWARD_RESIZE_STEP
```

```powershell
# 3. The glFinish stand-in
$env:OXWARD_GL_FINISH = '1'
pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\glfinish.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
Copy-Item "$env:LOCALAPPDATA\Oxward\oxward.log" target\spike\glfinish.log
Remove-Item Env:OXWARD_GL_FINISH
```

```powershell
# 4. Vsync off
$env:OXWARD_VSYNC = '0'
pwsh -NoProfile -File scripts/measure.ps1 -NoBuild -Seconds 60 -Interval 0.25 -NoPrivateWs -Csv target\spike\vsync0.csv -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 0.2"
Copy-Item "$env:LOCALAPPDATA\Oxward\oxward.log" target\spike\vsync0.log
Remove-Item Env:OXWARD_VSYNC
```

Clear the switches between runs, as the blocks do (`Remove-Item Env:...`):
a variable left set carries into the next run, because the script starts
Oxward with the environment of your shell. The table the script prints ends
with a "Test switches (env)" row, and the log's first lines say the same, so a
run that had the wrong ones shows.

To read a run:

```powershell
Import-Csv target\spike\baseline.csv | Measure-Object private_mb -Maximum   # peak, sampled
Select-String 'Resize burst over' target\spike\baseline.log                 # one line per drag
```

The peak private bytes by the OS and the CPU are in the table the script
prints. Compare, per case: the peak, how fast the curve falls after the
mouse is let go, and in the log the frames and sizes per burst (`frames`
against `sizes`) and `from -> to`.

### Smoke test of these switches (2026-12-18)

Without a mouse: the window of a replay was resized by another process with
`SetWindowPos`, 30 steps of +6 x +4 pixels 30 ms apart, from outside, on the
200 % laptop screen. (The helper was a DPI-unaware PowerShell, so Windows
scaled its sizes by 2: the steps were +12 x +8 physical pixels, see "The
scripted resize".) That reproduced the spike this time, on this build and on
the commit before it (so not through the logging): private bytes went from
46 MB to 241 MB (window 1076 x 1217 to 1436 x 1457 pixels), stayed near that
for about 9 s, and were back at 45 MB 17 s after the last resize. They fell
in steps (239, 166, 66, 45 MB) with hardly any CPU used in between.
The log said `59 frames, 30 sizes`: two frames per size. The font atlas stayed
16384 x 32 pixels. The next run, which opened at the larger window the first
one had left (1436 x 1457), went on to 1796 x 1697 and peaked at 325 MB.
That is one run of each, so treat the numbers as a smoke test. It differs from
the first scripted run above, which showed no growth (its steps and timing
weren't recorded, so why isn't known). It means a scripted resize can compare
the cases without a hand on the mouse, except `OXWARD_RESIZE_STEP`, which
`SetWindowPos` doesn't go through.

`scripts/resize.ps1` was then checked against a replay under `measure.ps1`
(same day, one run each). With its defaults (30 steps of
+6 x +4 physical pixels, and back), private bytes went from 47 MB to 227 MB
(the OS-tracked peak agreed), stayed near 220 MB and were back at 45 MB about
15 s after the last step; the log said `119 frames, 31 sizes`. With
`-StepX 12 -StepY 8`, the size of the first smoke test, the peak was 250 MB and
the memory was back about 14 s after the last step. Both runs ended at the
window's original size, and `window.ron` was unchanged.

## Machine

Windows 11, i9-13900H (20 logical CPUs), hybrid graphics: Intel Iris Xe
(driver 31.0.101.4644) + NVIDIA RTX 2050. Oxward's OpenGL context runs on
the Intel GPU. On an integrated GPU, "GPU memory" is system RAM, and the
driver's allocations count as the process's private bytes. League itself
probably runs on the NVIDIA GPU.

## Suspects, most likely first

1. **egui's font atlas growing, or being rebuilt at a new scale.** In egui
   0.38 the atlas is an RGBA texture that grows in height as glyphs are
   added, up to the GPU's max texture side (8192 or 16384). 8192² × 4 bytes
   is 256 MB, and it exists twice (egui's CPU copy plus the driver's), so
   about 512 MB: a very good match for 505 MB. Triggers: a change of
   `pixels_per_point` (DPI or scale change, for example when the game
   switches the display mode or resolution on start), or many new glyphs
   (`system_fonts` fallback for an unusual Riot ID). Freed later if egui
   resets the atlas or the texture is replaced. Check egui's
   `TextureAtlas` / `Fonts::font_image_size` and when it reallocates.
2. **The graphics driver around the game's start.** When League goes
   fullscreen, the display mode may change, every window's swapchain is
   resized and GL contexts may be recreated, and `igc64.dll` (the shader
   compiler) can allocate a lot while compiling egui's shaders again. On a
   hybrid laptop the GPU switch may play a part too.
3. **A huge window size for a moment.** A display or DPI change could hand
   winit/eframe a giant inner size; a framebuffer of e.g. 8000 × 8000 × 4
   bytes is 256 MB, with copies.
4. **Champion icon textures.** Each costs 0.1–0.2 MB in the driver;
   `crates/oxward-ui/src/textures.rs` frees every texture not drawn in a
   frame. Unlikely to reach 500 MB, but re-uploads while the window is
   hidden (eframe still runs `ui()` every ~100 ms for a hidden window on
   Windows) are worth ruling out.
5. **Oxward's own heap** (Riot JSON, PNG decode capped at 1024 px, snapshots).
   Unlikely: none of it comes near hundreds of MB.

## How to find it

No League game is needed for most of this.

1. **Sample over time.** `scripts/measure.ps1` only prints a summary. Give it
   a `-Csv <file>` option that writes every sample (time, working set,
   private bytes, private working set, CPU). Then the timestamps line up with
   the `Phase: ...` lines in `oxward.log`. Also report peak private bytes
   (`PeakPagedMemorySize64`), not only peak working set. Done: see "Test
   switches and how to run the tests".
2. **Try the triggers on a replay** (no League needed), watching private bytes:
   - `--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo`,
     and a replay with Korean/Japanese Riot IDs (to build one, copy a recording
     and replace `gameName` values in its `myTeam` entries; the earlier one was
     in a scratch folder and may be gone).
   - While it runs: change Windows' display scale (Settings > Display >
     Scale) and the resolution, move the window between monitors, minimize,
     hide to the tray and show again. A jump on a scale change points to
     suspect 1 or 3.
   - Log egui's font atlas size (`ctx.fonts(|f| f.font_image_size())`) and
     the window's `pixels_per_point` and inner size at debug level on every
     change, run with `RUST_LOG=oxward=debug`, and see what moves.
3. **Then a real session** with sampling on:
   `pwsh -File scripts/measure.ps1 -NoBuild -Seconds 3000` (quit the tray
   Oxward first: only one live window may run). That shows whether the
   spike is at champ select, at game start, or after.
4. Fix depending on the cause. For example, cap the font atlas
   (`max_texture_side` in `NativeOptions` / egui options), keep
   `pixels_per_point` fixed, or skip work while hidden.

## Code pointers

- `crates/oxward-ui/src/window.rs`: `run()` builds `NativeOptions`; `App`.
- `crates/oxward-ui/src/textures.rs`: icon textures and their freeing.
- `crates/oxward-ui/src/style.rs`: fonts and text sizes.
- `crates/oxward-ui/Cargo.toml`: eframe features (`glow`, `default_fonts`,
  `system_fonts`, `persistence`).
- `scripts/measure.ps1`: the sampler (`-Csv`).
- `scripts/resize.ps1`: the scripted resize (`SetWindowPos`, steps and back).
- `docs/ROADMAP.md`, phase 3: the measured numbers and the 40 MB budget.
  Phase 3's "Done when" is waiting on this.
