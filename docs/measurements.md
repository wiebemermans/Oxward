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

Measured again on 2026-12-26, with the fixes from the phase 4 review (`9a90306`):
the demo champ select, without icons, peaked at 27.5 MB in one run of 60 seconds,
against 28.5 MB before. The other scenarios have not been measured again.

A texture costs 0.1–0.2 MB in the graphics driver, far more than its pixels.
That was measured with one texture per icon; since phase 4 all icons share one.

## How to measure

```powershell
pwsh -File scripts/measure.ps1 [-Seconds 60] [-NoBuild] [-Arguments "--replay <file> --demo"]   # RAM and CPU of the release build
pwsh -File scripts/measure.ps1 -NoBuild -Interval 0.25 -NoPrivateWs -Csv <file> -Arguments "..."   # every sample to a CSV, for spikes
pwsh -File scripts/resize.ps1   # resizes the running window, in a second terminal: the worst case for the resize spike
```
