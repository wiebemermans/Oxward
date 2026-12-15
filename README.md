# Oxward

A lightweight League of Legends companion, written in Rust.

Apps like Porofessor and OP.GG run a full Chromium browser, often inside
Overwolf, and load their websites (ads included) into it. On a test PC,
Porofessor used about **1.1 GB of RAM** with League not even open. Oxward
aims to give the useful parts — scouting, live game info, builds — at a
fraction of that. The current version uses about **7 MB**.

## Status

Early prototype. Right now Oxward is a terminal program that:

- finds the League client and reconnects when it restarts
- shows the game phase (lobby, queue, champ select, in game)
- shows champ select live: positions, picks, hovers and bans

## Running it

Requires Rust 1.85 or newer.

```powershell
cargo run --release
```

Start League before or after; Oxward waits for it.

## How it works

| Crate | What it does |
|---|---|
| `crates/oxward-lcu` | Talks to the League client on this PC: reads the `lockfile`, calls its local REST API and follows its WebSocket events |
| `crates/oxward` | The program itself (terminal for now) |

Oxward only uses the client's local API and, later, Riot's official APIs. It
**never reads game memory or injects into the game**, which Riot Vanguard
blocks and Riot's policies forbid.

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
