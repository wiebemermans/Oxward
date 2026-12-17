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

> **Known issue, not fixed: resizing the window spikes the memory.**
> Resizing it with the mouse on a 200 % screen pushed private memory to
> 390–540 MB for a few seconds (moving it costs nothing). Everything is
> freed again, but it breaks the budget while it lasts. Cause, measurements
> and fix ideas: [MEMORY_SPIKE.md](MEMORY_SPIKE.md). Phase 3 is done once
> this is fixed.

## Phase 4: Live game panel

Information during the game, from the game's own local
[Live Client Data API](https://developer.riotgames.com/docs/lol#game-client-api)
(`https://127.0.0.1:2999`).

- [ ] `crates/oxward-lcu` (or a sibling crate) gains a Live Client Data client
- [ ] Panel: players with their rank / mastery from phase 2, items, level,
      score, only as far as the in-game scoreboard shows them
- [ ] Switches automatically when the game phase is `InProgress`

**Not allowed:** enemy cooldown timers, jungle timers, anything the game
doesn't show you.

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
  twice the match requests: about 70 per champ select, close to a development
  key's 100 per 2 minutes.
- A bigger sample for the per-champion K/D/A. match-v5 can't filter by
  champion, so it costs one request per match. For example, scan further back
  for the locked champion at low priority once everything else has loaded.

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
  the window setup would change.
- Free the GPU memory (about 18 MB) while Oxward sits in the tray, by
  closing the window and opening a new one on Show. Needs something to
  handle the tray icon's messages while no window exists.
- A second launch brings the running Oxward to the front (in phase 3 it
  just exits).
- Screen reader support (egui's AccessKit), left out in phase 3 for size.
- Pack the champion icons into one texture (an atlas, drawn with UV
  rectangles): each texture costs 0.1–0.2 MB in the driver, so this would
  save most of the 5–6 MB a full champ select's icons take.
