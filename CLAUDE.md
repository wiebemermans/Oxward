# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Oxward is a lightweight League of Legends companion in Rust (edition 2024, Rust 1.95+), built as an alternative to Chromium/Overwolf apps like Porofessor. Low resource use is the whole point: aim for about 40 MB in Task Manager (about 23 MB for the window, 30–35 MB in champ select, 38–41 MB with the live panel). That is a target, not a hard limit: 50 MB is fine for a feature that is worth it, and so is a little more CPU. Avoid heavy dependencies, and keep the release profile (`lto`, `codegen-units = 1`, `strip`, `panic = "abort"`).

## Commands

```powershell
cargo run                                # the window, plus logs in this console; waits for the League client
cargo run -- --terminal                  # the terminal view (debug builds only)
cargo run -- --replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 2   # no League needed
cargo test                               # all tests in the workspace
cargo test -p oxward-lcu parses_lockfile # one crate, one test by name filter
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

CI runs `fmt --check`, clippy and the tests on `windows-latest`. Run all three locally before committing.

Settings come from environment variables or `.env` (see `.env.example`). Release builds log to `%LOCALAPPDATA%\Oxward\oxward.log`; set the level with `RUST_LOG`.

## Architecture

| Crate | What |
| --- | --- |
| `crates/oxward-lcu` | The League client on this PC (REST, events, champ select) and the game's own API (`live`) |
| `crates/oxward-riot` | Riot's official web API: accounts, rank, mastery, matches, with rate limits and caches |
| `crates/oxward-ui` | What the views draw. Plain data in (`model::Snapshot`), no LCU or Riot types, no network calls |
| `crates/oxward` | The app shell: connects the tasks to `State` (`state.rs`) and hands its snapshots to the window or the terminal |

Data flows one way: client events and Riot updates → `State` → `State::snapshot()` → view.

Read these in `docs/` only when a task needs them:

- [architecture.md](docs/architecture.md): how each module works and why. **Read the crate's section before changing it**, and update it when the design changes.
- [ROADMAP.md](docs/ROADMAP.md): what is left to do, per phase. Check which phase a change belongs to and keep the checkboxes up to date. Keep it thin: finished phases are one line, findings go in the other files.
- [riot-api.md](docs/riot-api.md): keys, rate limits, storing matches, where build data can come from.
- [recording.md](docs/recording.md): recording a game, and what the recordings showed.
- [measurements.md](docs/measurements.md), [resize-spike.md](docs/resize-spike.md): memory, and how to measure it.
- [release.md](docs/release.md), [backlog.md](docs/backlog.md): going public and money; ideas for later.

### Rules that must not break

- **Hidden players:** names and lookups go only through the gates (`Player::riot_id()`, `name_visible()`, `lookup_allowed()`), and `State::snapshot` is the one place that decides what is shown. When in doubt, a player counts as hidden.
- **Certificates:** trust only Riot's pinned root (`tls.rs`). Never accept invalid certificates.
- **Secrets:** `Debug`, logs and error messages never show the client password, the Riot API key, PUUIDs or Riot IDs. A key never ships inside a distributed app.
- **What Oxward saves:** the file with your games never gets names, PUUIDs or game ids. The privacy page on the website says what is saved, so change that first when something new is.
- **The repo is public:** never commit a live API reply. Recordings come from the recorder, which replaces identities; extend its rules rather than editing a recording by hand, and check a new one for the player's own values before committing.
- **Demo data** (`--demo`) only works with `--replay`, so fake ranks never sit next to real names.
- **Riot's data changes without notice:** models keep only the fields Oxward uses, ignore unknown ones and default missing ones.
- **Idle means idle:** no spinners or animations, no repaint without a new snapshot (except the champ select clock).

### Layout conventions

- New features that talk to an outside system get their own crate under `crates/` (as `oxward-lcu`, `oxward-riot` and `oxward-ui` do). Every crate's `Cargo.toml` must contain `[lints] workspace = true`. The workspace forbids `unsafe_code`; a crate that truly needs it (for example Win32 calls for the overlay) allows it in one small module, with a comment explaining why.
- Unit tests go inline in `#[cfg(test)] mod tests`. Tests that only use a crate's public API go in that crate's `tests/` folder, and their client data goes in `tests/fixtures/`. Fixtures keep fields Oxward doesn't model, so the tests prove that unknown fields are ignored.
- There is no `data/` folder: champion data comes from the running client at runtime.

## Hard constraints (Riot policy)

- Use only the client's local API and Riot's official APIs. Never read game memory or inject into the game process (Vanguard blocks this, and Riot's policies forbid it). An overlay must be a separate window.
- Never show information the game hides. Players who arrive without a name (the enemy team, anonymous champ select) are shown as `(hidden)`. Never try to de-anonymise them.
- Gold: during a game, only "item value", the shop price of the items the scoreboard shows. Never estimate anyone's gold from kills, CS or time; Riot leaves it out of the game's API on purpose. A finished game is different: the client's match history gives the real gold, and the look back may show it. It never goes into the live panel.
- No features that make decisions for the player. No MMR calculators, no Augment or Arena item win rates, no TFT scouting during a game, no enemy cooldown tracking.

## How to work with me

- Reply in the language of my message (English or Dutch).
- Balanced answers: the answer plus a brief explanation of the why.
- Feedback on my code and ideas: direct but constructive. Point out flaws and better approaches.
- Coding: plan first, then implement after I agree, with a compact explanation as you go.
- Run tests after changes.
- Ask before adding dependencies.
- Coursework: if I don't say how I want it done, first explain the theory I need and give hints, not the full solution.

## Git and writing

- Commit per logical change with clear messages, unless I say otherwise.
- Code comments, commit messages and READMEs in English unless I say otherwise.

## Orchestrating subagents

I use a top model as orchestrator and cheaper models as subagents that do the work.

- Give each subagent a numbered plan up front.
- Each subagent appends one line per milestone to `.progress/<name>.log` (step number plus what just finished), so I can follow along with `tail -f`.
- Report the current step (e.g. 3/7), not a guessed percentage.
- I also check `/tasks` to see what's running.
