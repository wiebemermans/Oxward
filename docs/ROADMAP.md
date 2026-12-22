# Oxward roadmap

Oxward is built in phases. Each phase ends with something usable, and no phase
is allowed to break the two promises the project exists for:

1. **Small.** Every phase has a RAM budget: Task Manager's Memory column
   (private working set), measured with `scripts/measure.ps1` while the app
   is idle. If a feature doesn't fit, it gets cut or rethought.
2. **Within Riot's rules.** Local client APIs and official Riot APIs only. No
   game memory, no injection, no hidden information, no decision-making
   features. See the README's "Riot's rules" section.

Phases are mostly sequential, but 4 (live game) and 5 (builds) don't depend on
each other and can swap places.

---

## Phase 0: Foundation ✅

The terminal prototype.

- [x] Cargo workspace, lean release profile
- [x] Find the League client through its `lockfile` (env override, Riot's
      product settings, default folder)
- [x] LCU REST client and WebSocket event stream (WAMP subset)
- [x] Follow the game phase, render champ select live in the terminal
- [x] Reconnect when the client restarts

**Budget:** about 3 MB in Task Manager (measured in phase 1).

## Phase 1: Solid base

Make the LCU layer reliable before building on it.

- [x] Integration tests with recorded client data (`crates/*/tests/fixtures`)
- [x] CI: fmt, clippy and tests on Windows
- [x] Workspace lints (`unsafe_code = "forbid"`)
- [x] Pin Riot's root certificate instead of accepting any certificate
      (`src/tls.rs`; checked against a live client, host name included)
- [x] `post` / `put` / `delete` on `LcuClient` (needed in phase 5)
- [x] Recover from a dropped WebSocket without waiting for a client restart
      (`src/connection.rs`; a client restart was tested live)
- [x] Record more fixtures with a redacting recorder
      (`examples/record.rs`): an ARAM Mayhem game, a Practice Tool game,
      a dodge. Custom games were not recorded; Practice Tool covers the
      same flow.
- [x] A way to measure RAM and CPU repeatably (`scripts/measure.ps1`, numbers
      in the README)

**Done when:** Oxward survives a full day of normal play (queue, dodge,
games, client restarts) without a crash or a stale view. *Still to do: this
needs a day of real use.*

## Phase 2: Riot API, player info

Show rank, mastery and recent form of the players in your champ select.

- [x] New crate `crates/oxward-riot`: typed client for the official API
  - [x] account-v1 (Riot ID → PUUID, because the client's own puuid isn't
        accepted by the API), league-v4 (rank), champion-mastery-v4,
        match-v5 (recent games)
  - [x] Platform routing (`euw1`) versus regional routing (`europe`)
  - [x] Respects app and method rate limits, and `Retry-After` on 429
  - [x] In-memory cache with TTLs, so one champ select doesn't spend the
        budget
- [x] Only look up players the client shows by name. Hidden players stay
      hidden.
- [x] Champ select view gains a rank / mastery / recent-games line per ally
- [x] Win rate and K/D/A on the shown champion over the last 15 games in the
      queue (added during phase 4). The API has no season win rate per champion
      and can't filter matches by champion.

**Decided: where the API key lives.** For now a development key (or a
Personal API key, which doesn't expire) in `.env`, for your own use only.
Nothing is distributed. A public release needs a registered product key
behind a small proxy server that holds the key. The client already supports
this: it can talk to any base URL that mirrors Riot's paths
(`{base}/{host}{path}`), so the proxy needs no client rewrite. A home server
behind a tunnel (for example Cloudflare Tunnel) or a small VPS would do.
Settle the hosting before phase 7.

**Budget:** under 15 MB.

**Done when:** the lines show up correctly in a real champ select (with a
premade and an ARAM), a dodge and requeue draws no 429s, and RAM stays under
the budget. Tested live on 2026-12-16 in two flex games (alone and with a
premade): every visible ally got a full line, no 429s, and Oxward used
1.9 MB in Task Manager (3.3 MB private bytes) with League open, after a
champ select. An ARAM and a dodge with a quick requeue followed on 2026-12-17, also
without warnings, errors or 429s.

Ideas for later moved to the [backlog](#backlog).

## Phase 3: Native window

Replace the terminal with a real window.

- [x] New crate `crates/oxward-ui` on eframe 0.38 with the `glow` (OpenGL)
      backend. The minimum Rust version goes up to 1.95.
- [x] `crates/oxward` becomes the app shell: the window by default. Debug
      builds also get a console with the logs, and `--terminal` for the old
      view. Release builds open no console and log to
      `%LOCALAPPDATA%\Oxward\oxward.log`.
- [x] Clean split between state and rendering: the LCU and Riot tasks
      produce a snapshot, and the window and the terminal only draw it. No
      network calls from UI code. Hidden players are left out of the
      snapshot in one place.
- [x] Screens: waiting for client, lobby/queue, champ select (one narrow
      column of about 380 px, to fit beside the client), in game / post game
      placeholder
- [x] Settings screen: always on top, theme, start minimized, pop up at
      champ select
- [x] A "Reload key" button when the key is missing or rejected: it re-reads
      `.env` and restarts the lookups, without restarting Oxward
- [x] System tray: the close button hides to the tray, left click shows the
      window, right click offers Show / Quit. The window pops up (without
      taking focus) when champ select starts; a setting turns that off.
      Start minimized (setting or `--minimized`; eframe shows the window
      after its first frame whatever it was built with, so it flashes for
      well under 0.1 s). One live window at a time: a second launch exits.
- [x] Remember window position and size (eframe's own, in
      `%APPDATA%\Oxward\window.ron`; a monitor that's gone is handled)
- [x] Settings persisted to `%APPDATA%\Oxward\settings.toml`
- [x] Test aids: `--replay <recording>` plays a recorded session through the
      window without League running; `--demo` adds fake player data to a
      replay (never to a live client), marked as demo data on screen
- [x] Champion icons served by the client

**Measured first** (spike on 2026-12-17, an idle 420×640 egui window, Task
Manager's Memory column, Intel Iris Xe + RTX 2050 laptop):

| Renderer | Memory | Notes |
| --- | --- | --- |
| eframe + OpenGL (`glow`) | 25.6 MB | Runs on the Intel GPU; +0.8 MB with a tray icon |
| egui + CPU renderer (`egui_software_backend` 0.0.3) | 6 MB | Grows with window size (23 MB at 1800×1000); young crate, see the backlog |
| eframe + `wgpu` | 260–290 MB | Picks the NVIDIA GPU; still 105 MB when forced onto Intel |

Hidden in the tray, the OpenGL window still uses about 23 MB (24.7 MB in the
finished app, the same as visible). Closing it
entirely drops Oxward to 5.5 MB, but the tray icon then stops responding,
because nothing handles its messages while no window exists. eframe's bundled
fonts cost less than loading Segoe UI from disk (25.6 vs 28.4 MB): they stay
in the exe's file-backed pages.

**The window, measured** (2026-12-17, release build): 24.2 MB while
waiting for the client, 27.1 MB on a replayed champ select with demo data
and its clock ticking, CPU at most 0.05 %. Riot IDs in Korean, Japanese and
Cyrillic render through eframe's `system_fonts`, which finds a Windows font
for them; it measured no extra RAM (26.9 MB with those names on screen),
since the font files are memory-mapped.

**With the tray and icons** (replays with generated icons, since replays
have no client): 24.6 MB visible and 24.7 MB hidden in the tray while
waiting, 28.5 MB on a demo champ select, 30.8 MB with 5 champion icons. Each
icon texture costs 0.1–0.2 MB in the graphics driver, far more than its
pixels, so the window frees every texture it didn't draw; a live champ
select with about 20 icons should come to about 34 MB.

**Budget:** under 40 MB.

**Done when:** a day of real use with the window (queue, champ select with a
premade, a dodge, games, client restarts, the tray) without a crash or a
stale screen, the buttons (Settings, Reload key, the tray menu) work with a
real mouse, and a live champ select with icons stays under 40 MB.

Tested live on 2026-12-17 in two sessions (a game with a dodge and a
requeue, and an ARAM): no warnings or errors in the log, everything looked
right on screen, and Oxward sat at about 36 MB during the games.

> **Known limitation, accepted: resizing the window spikes the memory.**
> On a 200 % screen the graphics driver keeps about 1 MB for every frame
> drawn at a new size and frees it some 20 s after the drag (moving the
> window costs nothing). In a hand test, a 20 s corner drag peaked at
> 642 MB, and at 397 MB with the 16-point resize steps the window now has;
> the memory was back at about 46 MB roughly 20 s after letting go. The
> budget is broken while it lasts, but this no longer blocks phase 3. Cause,
> numbers and fix options: the backlog item
> [Memory spike while resizing the window](#memory-spike-while-resizing-the-window).

## Phase 4: Live game panel

Information during the game, from the game's own local
[Live Client Data API](https://developer.riotgames.com/docs/lol#game-client-api)
(`https://127.0.0.1:2999`).

- [x] `crates/oxward-lcu` gains a Live Client Data client (`live`), and the
      recorder records it with every identity replaced
- [x] Ground work for the panel: champion aliases, item icons, all icons on one
      texture
- [ ] **Next, needs a person: play and record two games** (see below). The panel
      is built on these recordings, so it waits for them.
- [ ] Panel: players with their rank / mastery from phase 2, items, level,
      score, only as far as the in-game scoreboard shows them
- [ ] Switches automatically when the game phase is `InProgress`

**Not allowed:** enemy cooldown timers, jungle timers, anything the game
doesn't show you.

### To do: record two games

Start the recorder in the repo folder before queueing, play, and stop it with
Ctrl+C once back in the lobby. `target/` is ignored by git, so nothing can be
committed before it is checked (but `cargo clean` deletes it).

- [x] A normal game with other people, name hiding off. Draft is best, because
      then the players have positions.
- [ ] A game with "Hide other players' names" on in the League settings. An ARAM
      is fine. Note what the Tab scoreboard shows instead of the names, and
      whether your own name is still there.

```powershell
New-Item -ItemType Directory -Force target/recordings   # once
# Game 1
cargo run -p oxward-lcu --example record -- target/recordings/normal.jsonl
# Game 2, names hidden
cargo run -p oxward-lcu --example record -- target/recordings/hidden_names.jsonl
```

What the recorder may say:

- `game API, 40 s into the game: 10 players`: the certificate works.
- `certificate problem`: keep playing, and during the game run this in a second
  terminal. Keep the certificate part and the recorder's error line.

  ```powershell
  "" | & "C:\Program Files\Git\usr\bin\openssl.exe" s_client -connect 127.0.0.1:2999 -showcerts
  ```

- `survived redaction`: it stopped before writing anything private. Note the
  field name it gives, never the value.
- Over 300 KB: fine, it can be trimmed afterwards.

The recordings settle three open questions: whether the game's certificate
accepts `127.0.0.1`, which fields hold champion names when names are hidden (the
rule in `live::Player::name_visible`), and what the API answers during the
loading screen. Check both files for leaks before moving them to
`crates/oxward-lcu/tests/fixtures/`.

## Phase 5: Builds, runes and item sets

- [ ] Import a rune page into the client (`/lol-perks/v1/pages`)
- [ ] Import an item set (`/lol-item-sets/...`)
- [ ] Champion and item data from Data Dragon, cached per patch

**Decision needed first: where builds come from.** Options: aggregate
match-v5 data on the proxy server from phase 2 (accurate, but needs a server
that crawls games), or bundled and user-made pages (simple, but stale).
Arena augment and item win rates are off-limits either way.

## Phase 6: Overlay (optional)

- [ ] A separate, transparent, always-on-top, click-through window. Never
      drawn into the game itself.
- [ ] Works in borderless/windowed mode (exclusive fullscreen hides other
      windows; document this)
- [ ] Off by default, with a hotkey to toggle

This is the one place that may need `unsafe` (Win32 window styles). Keep it in
one small module that allows it explicitly.

## Phase 7: Release

- [ ] Registered Riot product (production key, proxy server from phase 2)
- [ ] Installer (MSI or similar), optional start with Windows
- [ ] Auto-update, or at least an update check
- [ ] Code signing, so SmartScreen doesn't block the download
- [ ] Crash logs written locally, never sent without asking
- [ ] User docs and a changelog

**Done when:** a stranger can install Oxward, use it for a week, and its RAM
stays inside the phase 3 budget.

---

## Backlog

Ideas that might be built later. They belong to no phase yet; when one is
picked up, it moves into a phase (and its RAM budget) first.

### Player info (from phase 2)

- Recent form over the last 10 games in the queue instead of 5. This costs
  nothing extra now that the last 15 load anyway, but the line gets longer and
  the letters fill in later.
- A bigger sample than 15 games for the results on a champion, up to a whole
  season. Every game costs a request, and 15 per ally is about what a
  development key allows, so this needs a product key or a server that stores
  matches.

### Champ select insights

Extra data in the champ select screen, beyond the players: for example
counters and matchups against the enemy champions once they lock in (the
game shows those), and advised picks for your position.

- **Check Riot's policy first.** Oxward must not make decisions for the
  player. Matchup and counter statistics are information, and similar
  tools show them. "Pick this champion" advice is closer to deciding for
  the player, so find out where Riot draws that line before building it.
  Only use what the game shows: enemy champions once locked, never anything
  about the hidden enemy players.
- **Needs a data source**, the same open question as builds in phase 5:
  statistics aggregated from match-v5 on the proxy server, or an outside
  source. The Riot API has no matchup or win rate endpoint.
- Room in the narrow layout is tight; it may fit best as a section under
  the enemies, or as its own tab.

### Window (from phase 3)

Phase 3 ships a narrow single column (about 380 px) that fits beside the
League client. Other layouts, possibly as a setting:

- Two team columns: allies left, enemies right, like the client (about
  720 px). The enemy side stays mostly empty, since enemies are hidden
  players and only show a champion.
- A wide table: one row per ally with columns for position, champion,
  player, rank, mastery, form and K/D/A (about 800 px). Compact and easy to
  compare, but long Riot IDs get cut off.

Other window ideas:

- A CPU renderer instead of OpenGL: 6 MB instead of 25.6 MB in the phase 3
  spike. `egui_software_backend` 0.0.3 was too young (it pins an older egui
  and busy-loops on delayed repaints). The screens are plain egui, so only
  the window setup would change. It would also remove the [memory spike
  while resizing the window](#memory-spike-while-resizing-the-window), since
  that comes from the OpenGL driver.
- Free the GPU memory (about 18 MB) while Oxward sits in the tray, by
  closing the window and opening a new one on Show. Needs something to
  handle the tray icon's messages while no window exists.
- A second launch brings the running Oxward to the front (in phase 3 it
  just exits).
- Screen reader support (egui's AccessKit), left out in phase 3 for size.
- Pack the champion icons into one texture (an atlas, drawn with UV
  rectangles): each texture costs 0.1–0.2 MB in the driver, so this would
  save most of the 5–6 MB a full champ select's icons take.

### Memory spike while resizing the window

Status: a known limitation, accepted on 2026-12-18 (phase 3). Not fixed.
Phase 3 keeps the 16-point resize steps and the resize log, which make it
smaller and easier to measure.

**What happens.** Resizing the window with the mouse on a 200 % screen makes
private bytes jump to hundreds of MB, far over phase 3's 40 MB budget, and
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

1. The CPU renderer (see "A CPU renderer instead of OpenGL" under
   [Window](#window-from-phase-3)): no GL driver, so no spike, and 6 MB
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
