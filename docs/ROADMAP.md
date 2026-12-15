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

- [ ] New crate `crates/oxward-riot`: typed client for the official API
  - account-v1 (Riot ID → PUUID), league-v4 (rank), champion-mastery-v4,
    match-v5 (recent games)
  - Platform routing (`euw1`) versus regional routing (`europe`)
  - Respects app and method rate limits, and `Retry-After` on 429
  - In-memory cache with TTLs, so one champ select doesn't spend the budget
- [ ] Only look up players the client shows by name. Hidden players stay
      hidden.
- [ ] Champ select view gains a rank / mastery / recent-games line per ally

**Decision needed first: where the API key lives.** A development key
(`RIOT_API_KEY` in `.env`) is fine for building, but Riot doesn't allow
shipping a key inside an app that you hand out. A public release needs a
registered product key behind a small proxy server that Oxward calls. Settle
this before phase 7, ideally during this phase, because it shapes the crate's
API (direct client or proxy client behind one trait).

**Budget:** under 15 MB.

## Phase 3: Native window

Replace the terminal with a real window.

- [ ] New crate `crates/oxward-ui` on egui / eframe. Try the `glow` backend
      first, which is lighter than `wgpu`, and measure.
- [ ] `crates/oxward` becomes the app shell: the UI by default, the terminal
      view kept behind a flag (handy for debugging)
- [ ] Clean split between state and rendering: the LCU and Riot tasks
      produce state, the UI only draws it. No network calls from UI code.
- [ ] Screens: waiting for client, lobby/queue, champ select (from phases 0
      and 2)
- [ ] System tray icon, start minimized, remember window position
- [ ] Settings persisted to `%APPDATA%\Oxward` (TOML)

**Budget:** under 40 MB. A GPU-drawn window costs more than a terminal. This
is the phase most likely to blow the budget, so measure early.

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
