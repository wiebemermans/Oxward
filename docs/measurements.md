# Memory measurements

Why the window is built the way it is, and what each part costs. "Memory" is
Task Manager's Memory column (private working set), measured with
`scripts/measure.ps1`. The current numbers for users are in the
[README](../README.md); the resize problem has [its own page](resize-spike.md).

## Choice of renderer

An idle 420×640 egui window on 2026-12-17, on a laptop with an Intel Iris Xe
and an RTX 2050:

| Renderer | Memory | Notes |
| --- | --- | --- |
| **eframe + OpenGL (`glow`), chosen** | 25.6 MB | Runs on the Intel GPU; +0.8 MB with a tray icon |
| egui + CPU renderer (`egui_software_backend` 0.0.3) | 6 MB | Grows with window size (23 MB at 1800×1000); the crate was too young, see the [backlog](backlog.md#window) |
| eframe + `wgpu` | 260–290 MB | Picks the NVIDIA GPU; still 105 MB when forced onto Intel |

- **Fonts:** eframe's bundled fonts cost less than loading Segoe UI from disk
  (25.6 against 28.4 MB). `system_fonts`, for Korean, Japanese and Cyrillic
  names, costs nothing measurable, because the files are memory-mapped.
- **Tray:** a hidden window still uses about as much as a visible one. Closing
  it drops Oxward to 5.5 MB, but then nothing handles the tray icon's messages.

## The finished window

Release build, 2026-12-17:

| Scenario | Memory |
| --- | --- |
| Waiting for the client | 24.6 MB |
| Hidden in the tray | 24.7 MB |
| Demo champ select | 28.5 MB |
| Demo champ select with 5 champion icons | 30.8 MB |
| During two real games | about 36 MB |

Measured again on 2026-12-26, with the fixes from the phase 4 review but without
the live panel (`9a90306`): the demo champ select, without icons, peaked at 27.5
and 28.6 MB in two runs, so nothing changed. Two equal runs can differ by 1 MB.

A texture costs 0.1–0.2 MB in the graphics driver, far more than its pixels.
That was measured with one texture per icon; since phase 4 all icons share one.

## With the live panel

Release build, 2026-12-23, window of 480×621 on a 200 % screen, replays with
made-up icons:

| Scenario | Memory |
| --- | --- |
| Waiting for the client | 22.8 MB (26.0 MB before the smaller font texture) |
| Demo champ select with icons | 29.0 MB |
| Demo game with the live panel | about 38 MB, with a peak of 42 MB for some ten seconds when the icons come in |

Measured again on 2026-12-26, after merging the phase 4 review (peaks):

| Scenario | Memory |
| --- | --- |
| Demo champ select with icons | 29.4 MB |
| Demo game with the live panel | 42 MB, then about 41 MB |

**The live panel is just over 40 MB in a replay.** It stayed at 41.3 MB
for all of a 3-minute run and didn't come down to the 38 MB of 2026-12-23. In one
of five shorter runs it did drop, to 36.9 MB. The merge is not the cause: the
version before it (`0a672c7`), measured in turns with the new one, stayed at 41.3
and 41.5 MB. Why it sometimes drops isn't known. A real game has no recording in
memory, which saves some 1.5 MB.

**A real game stays under it:** a ranked flex game of 26 minutes on 2026-12-26
(`fbf9854`, window of 480×864), sampled every 10 s, took 37.6 MB on average and
39.9 MB at most, with 0.02 % CPU. Champ select before it took 36 MB. Only
resizing the window went higher: 48 MB for two steps, 99 MB for a drag.

The same on 2026-12-27 (`258af94`, window of 640×864): in 28 minutes of ranked
flex, 36.2 MB on average and 39.0 MB at most, with 0.02 % CPU. Champ select took
38.9 MB at most, and a drag to resize 99 MB again.

It doesn't grow with the length of a game: it stayed flat over 500 updates of the
panel.

Where the 38 MB of 2026-12-23 went:

- **Oxward's own allocations are 4.5 MB**, and 1.5 MB of those are the recording
  that a replay keeps in memory. The rest belongs to the graphics driver.
- **An upload buffer of the driver, almost 8 MB**, fills up with the frames that
  are drawn: 0.3 MB after the first one, full after some fifty with the panel.
  Champ select fills it more slowly: 2.2 MB after some 35 frames.
- **All icons together take about 1.5 MB.**
- **The font texture:** egui makes it as wide as the graphics card can handle.
  Here that was 16384×32 pixels, 2 MB in Oxward and more in the driver, for
  letters that fit in 2048×128. `MAX_TEXTURE` in `window.rs` limits it, which
  saves over 3 MB while waiting and next to nothing with the panel.

Tried without any effect on the memory: painting all icons together, so that a
frame goes to the graphics card in 5 pieces instead of 43.

**Careful with large recordings.** A replay keeps all its events in memory: one
with 600 player lists took some 45 MB more than a normal one, which looks like a
leak in the panel but isn't.

## With the recommended rune pages

Release build, 2027-01-01, the default window on a 100 % screen and a fake client
without icons, hovering another champion every 70 ms:

| Champ select | Memory after 360 champions | CPU per champion |
| --- | --- | --- |
| On a map without recommended pages | 30.8 MB | 5 ms |
| With them | 31.8 MB | 7 ms |
| With them and a page of your own, in one list | 32.5 MB | 6 ms |

All start at 22 MB and level off after some 270 champions: that is the upload
buffer from above filling up. The requests are 0.4 ms of the CPU time, when there
were still two per champion; the names of the trees are now loaded only once.

The first version took 22 ms per champion. It published a snapshot for the new
champion and another one for its pages a few milliseconds later, so the window drew
twice in a row; the second time the driver probably waits for the screen. Now the
backend gives the client 50 ms to answer first.

The CPU time comes from `QueryProcessCycleTime`. What Windows normally reports goes
in steps of 16 ms, too coarse for this.

## With the look back

Release build, 2027-01-01, the default window on a 100 % screen, demo replays:

| Scenario | Memory |
| --- | --- |
| Waiting for the client | 21.4 MB |
| A game with the live panel | 36.7 MB |
| The look back, with no live panel before it | 32.9 MB |
| The look back after a game with the live panel | 38.7 MB |

None of them needs the processor. But **moving the mouse over the window takes a
whole core**, on every screen and also while waiting for the client, so it isn't the
chart: egui draws the window again for every movement, and the driver probably waits for the
screen in between without giving the core back. With 60 made-up movements per second
that was 7 s of CPU time in 7 s, and with 10 per second 0.1 s per second. The memory of
the look back goes up by some 2 to 5 MB meanwhile.

## How to measure

A demo replay of a game ends on the look back. For the live panel, replay a copy that
stops before the end of the game: `Get-Content <file> -TotalCount 37 > <copy>` for
`normal.jsonl`.

```powershell
pwsh -File scripts/measure.ps1 [-Seconds 60] [-NoBuild] [-Arguments "--replay <file> --demo"]   # RAM and CPU of the release build
pwsh -File scripts/measure.ps1 -NoBuild -Interval 0.25 -NoPrivateWs -Csv <file> -Arguments "..."   # every sample to a CSV, for spikes
pwsh -File scripts/resize.ps1   # resizes the running window, in a second terminal: the worst case for the resize spike
```
