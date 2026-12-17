# Open investigation: memory spikes while resizing the window

**Status: cause found, not fixed.** Resizing the window with the mouse
makes the private memory jump to 390–540 MB for a few seconds (see
"Found" below). This note is the hand-off for whoever fixes it: once
fixed, record the outcome in [ROADMAP.md](ROADMAP.md) (phase 3) and the
README, and delete this file.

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

**Tried on 2026-12-17: scripted moves don't reproduce it.** A demo
replay (`--speed 0.25`, champ select on screen, no icons since replays have
none) under a 5-per-second sampler. Its window was moved and resized from
another process with `SetWindowPos` (no activation):

- 40 resize steps on the 200 % laptop screen
- 40 move steps within it
- jumps to the 100 % monitor and back
- 40 resize steps there
- 120 resize steps on the laptop

Private bytes stayed at 45 MB throughout (peak 48 MB). CPU wasn't sampled,
so it's unconfirmed that the window even redrew. That script moved the window with user32's
`SetWindowPos`.

That leaves two differences from the real session:

1. **A real mouse drag:** Windows' modal move/size loop
   (`WM_ENTERSIZEMOVE`), in which eframe keeps rendering, with the window
   active and focused.
2. **Live mode:** icons, Riot lookups, client traffic. But the first burst
   came in the lobby, before any of those.

Next: a short test where the user drags and resizes the replay window by
hand while a sampler runs, with CPU sampled too; then the same in live mode
with the League client open.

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
- **Scripted `SetWindowPos` resizes don't reproduce it.** A mouse resize runs
  Windows' modal size loop, where winit/eframe renders a frame at every new
  size. Most likely the Intel OpenGL driver allocates new back buffers for
  each size and destroys the old ones lazily, at 2× resolution on the 200 %
  screen.

**Fix ideas, to try in this order:**

1. Measure the same hand test with vsync off and on
   (`NativeOptions::vsync`). Also try calling `glFinish` (or forcing an idle)
   after a resize: check egui_glow's `Painter` and glutin's surface resize
   (`GlutinWindowContext::resize`).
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

Folding this into `scripts/measure.ps1` (a `-Csv` option) would be the tidy
version.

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
   (`PeakPagedMemorySize64`), not only peak working set.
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
- `scripts/measure.ps1`: the sampler to extend.
- `docs/ROADMAP.md`, phase 3: the measured numbers and the 40 MB budget.
  Phase 3's "Done when" is waiting on this.
