# Oxward

A lightweight League of Legends companion, written in Rust.

Apps like Porofessor and OP.GG run a full Chromium browser, often inside
Overwolf, and load their websites (ads included) into it. On a test PC,
Porofessor used about **1.1 GB of RAM** with League not even open. Oxward
aims to give the useful parts — scouting, live game info, builds — at a
fraction of that. The current version uses under **3 MB** (see
[Resource use](#resource-use)).

## Status

Early prototype. Right now Oxward is a terminal program that:

- finds the League client and reconnects when it restarts, or when only the
  connection drops
- trusts only Riot's own certificate for the client's local API
- shows the game phase (lobby, queue, champ select, in game)
- shows champ select live: positions, picks, hovers and bans
- adds a line per visible ally in champ select: rank (flex in flex games,
  otherwise solo/duo), mastery on the
  champion they picked, W/L of their last 5 games and their K/D/A on that
  champion
- only looks up players the game shows by name; hidden players stay `(hidden)`

## Running it

Requires Rust 1.95 or newer.

```powershell
cargo run --release
```

Start League before or after; Oxward waits for it.

The ally lines need a Riot API key. Copy `.env.example` to `.env` and put a
development key from [developer.riotgames.com](https://developer.riotgames.com) in `RIOT_API_KEY`.
Development keys expire every 24 hours. Without a key, Oxward still works, just
without the extra lines.

## How it works

| Crate | What it does |
|---|---|
| `crates/oxward-lcu` | Talks to the League client on this PC: reads the `lockfile`, calls its local REST API and follows its WebSocket events |
| `crates/oxward-riot` | Calls Riot's official API for accounts, rank, mastery and recent matches, with rate limits and caches |
| `crates/oxward` | The program itself (terminal for now) |

Oxward only uses the client's local API and Riot's official API. It
**never reads game memory or injects into the game**, which Riot Vanguard
blocks and Riot's policies forbid.

## Resource use

Measured with `scripts/measure.ps1` (release build, Windows 11, 10–60 s runs):

| Date | Version | Scenario | Memory (Task Manager) | Working set | CPU |
|---|---|---|---|---|---|
| 2026-12-15 | 0.1.0 | League closed, waiting | 2.8 MB | 12 MB | 0.00 % |
| 2026-12-15 | 0.1.0 | League open, connected | 2.7 MB | 13.5 MB | 0.00 % |

"Memory (Task Manager)" is the private working set: what Task Manager shows
in its Memory column. The full working set also counts Windows DLL pages that
are shared with other programs.

To measure yourself:

```powershell
pwsh -File scripts/measure.ps1             # League closed
pwsh -File scripts/measure.ps1 -NoBuild    # again with League open
```

## Riot's rules

Oxward follows the
[Riot developer policies](https://developer.riotgames.com/docs/lol). In short:
no information the game hides from you (enemy cooldowns, de-anonymising
hidden players), nothing that makes decisions for you, no MMR calculators, no
Augment or Arena item win rates, and in TFT no scouting during a game.

## Roadmap

In short below; see [docs/ROADMAP.md](docs/ROADMAP.md) for the phases, their
RAM budgets and the open decisions.

- [x] Find the client, follow game phase and champ select
- [ ] Riot API: rank, mastery and recent form of the players in your game
- [ ] Native window (egui) instead of the terminal
- [ ] Live game panel from the Live Client Data API
- [ ] Optional overlay as a separate transparent window (no injection)
- [ ] Rune and item set import through the client
- [ ] Build and tier statistics from a small match collector server

## Legal

Oxward isn't endorsed by Riot Games and doesn't reflect the views or opinions
of Riot Games or anyone officially involved in producing or managing Riot
Games properties. Riot Games, and all associated properties are trademarks or
registered trademarks of Riot Games, Inc.
