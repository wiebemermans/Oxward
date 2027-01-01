# Oxward

A lightweight League of Legends companion, written in Rust.

Apps like Porofessor and OP.GG run a full Chromium browser, often inside
Overwolf, and load their websites (ads included) into it. On a test PC,
Porofessor used about **1.1 GB of RAM** with League not even open. Oxward
aims to give the useful parts — scouting, live game info, builds — at a
fraction of that. The current version, a native window, uses about **23 MB**
(see [Resource use](#resource-use)).

## Status

Early prototype. Oxward is a small window that:

- finds the League client and reconnects when it restarts, or when only the
  connection drops
- trusts only Riot's own certificate for the client's local API
- shows the game phase (lobby, queue, champ select, in game)
- shows champ select live: positions, picks, hovers and bans, with champion
  icons from the client itself
- adds a line per visible ally: rank (flex in flex games, otherwise
  solo/duo, or the other one if that is all they have), mastery on the champion they picked, W/L of their last 5 games,
  and their win rate and K/D/A on that champion over their last 15 games in
  the queue (wins and losses instead of a percentage below 5 games)
- shows a live panel during the game, made for a second screen: both teams
  with level, K/D/A, CS, items and what those cost in the shop, and the rank
  and mastery of everyone the game shows by name
- lists rune pages in champ select: those League recommends for your champion and
  role, with a suggestion when most of them agree, and the one you saved
  yourself. Each goes into the client with one click
- looks back at your last game: when it turned, the gold lead with the fights and
  objectives on it, and you next to your lane opponent in gold, XP and CS. It saves
  every game for that in a file on your own PC, without names, and two arrows go
  to the older ones
- only looks up players the game shows by name; hidden players stay
  `(hidden)`
- sits in the tray: closing the window hides it, and it pops up (without
  taking focus) when champ select starts
- remembers its position and settings (always on top, theme, start
  minimized, pop up at champ select)

## Running it

Requires Rust 1.95 or newer.

```powershell
cargo run --release
```

Start League before or after; Oxward waits for it. Closing the window hides
it to the tray; quit from the tray icon's menu. Release builds log to
`%LOCALAPPDATA%\Oxward\oxward.log`; settings, saved runes and your games
(`games.jsonl`) live in `%APPDATA%\Oxward`.

The ally lines need a Riot API key. Copy `.env.example` to `.env` and put a
development key from [developer.riotgames.com](https://developer.riotgames.com) in `RIOT_API_KEY`.
Development keys expire every 24 hours: put the new one in `.env` and press
**Reload key** in the window. Without a key, Oxward still works, just without
the extra lines.

For development:

```powershell
cargo run                     # debug build: the window plus logs in the console
cargo run -- --terminal       # the old terminal view instead of the window
cargo run -- --replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo
                              # a recorded champ select with made-up ranks; no League needed
cargo run -- --replay crates/oxward-lcu/tests/fixtures/normal.jsonl --demo --speed 5
                              # a recorded game, up to a made-up look back
cargo run -- --help
```

## How it works

| Crate | What it does |
|---|---|
| `crates/oxward-lcu` | Talks to the League client on this PC: reads the `lockfile`, calls its local REST API and follows its WebSocket events |
| `crates/oxward-riot` | Calls Riot's official API for accounts, rank, mastery and recent matches, with rate limits and caches |
| `crates/oxward-ui` | What Oxward shows: the window, its screens and tray icon, and the terminal view's text. Makes no network calls |
| `crates/oxward` | The program itself: follows the client and the Riot lookups on a background thread and hands the window a snapshot after every change |

Oxward only uses the client's local API and Riot's official API. It
**never reads game memory or injects into the game**, which Riot Vanguard
blocks and Riot's policies forbid.

## Resource use

Measured with `scripts/measure.ps1` (release build, Windows 11, 10–60 s runs):

| Date | Version | Scenario | Memory (Task Manager) | Working set | CPU |
|---|---|---|---|---|---|
| 2026-12-15 | 0.1.0 | League closed, waiting | 2.8 MB | 12 MB | 0.00 % |
| 2026-12-15 | 0.1.0 | League open, connected | 2.7 MB | 13.5 MB | 0.00 % |
| 2026-12-17 | 0.1.0 (window) | League closed, waiting | 24.6 MB | 76.8 MB | 0.01 % |
| 2026-12-17 | 0.1.0 (window) | Hidden in the tray | 24.7 MB | 77.1 MB | 0.02 % |
| 2026-12-17 | 0.1.0 (window) | Replayed champ select, demo data, no icons | 28.5 MB | 76.6 MB | 0.05 % |
| 2026-12-17 | 0.1.0 (window) | Same, with 5 champion icons | 30.8 MB | – | – |
| 2026-12-23 | 0.1.0 (live panel) | League closed, waiting | 22.8 MB | 87.3 MB | 0.01 % |
| 2026-12-23 | 0.1.0 (live panel) | Replayed champ select, demo data and icons | 29.0 MB | 93.9 MB | 0.03 % |
| 2026-12-23 | 0.1.0 (live panel) | Replayed game with the live panel, demo data and icons | 38 MB (peak 42.3 MB) | 107.3 MB | 0.06 % |
| 2026-12-26 | 0.1.0 (live panel) | Replayed champ select, demo data and icons | 29.4 MB | 94.3 MB | 0.04 % |
| 2026-12-26 | 0.1.0 (live panel) | Replayed game with the live panel, demo data and icons | 41 MB (peak 42.2 MB) | 107.1 MB | 0.02 % |
| 2026-12-26 | 0.1.0 (live panel) | A real ranked game of 26 minutes | 37.6 MB (peak 39.9 MB) | 113.6 MB | 0.02 % |
| 2027-01-01 | 0.1.0 (look back) | League closed, waiting | 21.4 MB | 76.3 MB | 0.01 % |
| 2027-01-01 | 0.1.0 (look back) | The look back, demo data | 32.9 MB | 88.6 MB | 0.01 % |
| 2027-01-01 | 0.1.0 (look back) | The look back after a replayed game with the live panel | 38.7 MB | 94.3 MB | 0.03 % |

"Memory (Task Manager)" is the private working set: what Task Manager shows
in its Memory column. The full working set also counts Windows DLL pages that
are shared with other programs.

The first two rows are the terminal version. A window drawn with OpenGL
costs more, and most of that is the graphics driver's: with the live panel on
screen, Oxward itself takes less than 5 of the some 40 MB. The
[measurements page](docs/measurements.md) has the details.

**Known limitation:** resizing the window by dragging its edge spikes the
memory. On a 200 % screen the graphics driver keeps about 1 MB for every
frame drawn at a new size, so a 20 s drag peaked at about 400 MB (the window
resizes in 16-point steps; without them it was 640 MB). It is freed again
about 20 s after letting go, and moving the window costs nothing. See the
[resize page](docs/resize-spike.md) for the numbers and the fix options.

To measure yourself:

```powershell
pwsh -File scripts/measure.ps1             # League closed
pwsh -File scripts/measure.ps1 -NoBuild    # again with League open
pwsh -File scripts/measure.ps1 -NoBuild -Arguments "--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo"
```

## Riot's rules

Oxward follows the
[Riot developer policies](https://developer.riotgames.com/docs/lol). In short:
no information the game hides from you (enemy cooldowns, de-anonymising
hidden players), nothing that makes decisions for you, no MMR calculators, no
Augment or Arena item win rates, and in TFT no scouting during a game.

## Roadmap

In short below; see [docs/ROADMAP.md](docs/ROADMAP.md) for the phases, the memory
target and the open decisions.

- [x] Find the client, follow game phase and champ select
- [x] Riot API: rank, mastery and recent form of the players in your game
- [x] Native window (egui) instead of the terminal, with a tray icon
- [x] Live game panel from the Live Client Data API
- [x] Rune import through the client
- [x] A look back at the game you just played, with its turning point
- [ ] An overview of your own games when Oxward opens
- [ ] Optional overlay as a separate transparent window (no injection)
- [ ] A first release
- [ ] Item set import through the client
- [ ] Build and tier statistics from a small match collector server

## License

Oxward is released under the [MIT License](LICENSE).

## Legal

Oxward isn't endorsed by Riot Games and doesn't reflect the views or opinions
of Riot Games or anyone officially involved in producing or managing Riot
Games properties. Riot Games, and all associated properties are trademarks or
registered trademarks of Riot Games, Inc.
