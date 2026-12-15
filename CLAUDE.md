# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Oxward is a lightweight League of Legends companion in Rust (edition 2024, Rust 1.85+), built as an alternative to Chromium/Overwolf apps like Porofessor. Low resource use is the whole point of the project (currently about 7 MB of RAM): avoid heavy dependencies, and keep the release profile settings (`lto`, `codegen-units = 1`, `strip`, `panic = "abort"`). For example, `lockfile.rs` deliberately hand-parses one YAML key so it doesn't need a YAML crate.

## Commands

```powershell
cargo run --release                      # run the terminal app; waits for the League client
cargo test                               # all tests in the workspace
cargo test -p oxward-lcu                 # one crate
cargo test -p oxward-lcu parses_lockfile # one test, by name filter
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

CI ([.github/workflows/ci.yml](.github/workflows/ci.yml)) runs `fmt --check`, clippy with `-D warnings`, and the tests on `windows-latest`. Run all three locally before committing.

Logging uses `RUST_LOG`, for example `RUST_LOG=oxward=debug,oxward_lcu=debug` (the default is `info` for both). Set `OXWARD_LEAGUE_DIR` to override where League is installed. Configuration lives in `.env` (see `.env.example`). `RIOT_API_KEY` is not used yet.

## Architecture

Cargo workspace with `members = ["crates/*"]`. Shared package metadata sits under `[workspace.package]`.

- **`crates/oxward-lcu`**: library for the League Client ("LCU") running on this PC.
  - `lockfile`: finds the install folder and parses `LeagueClient:<pid>:<port>:<password>:<protocol>`. The folder comes from `OXWARD_LEAGUE_DIR`, then Riot's `product_settings.yaml` under `C:\ProgramData`, then `C:\Riot Games\League of Legends`. A missing lockfile maps to `Error::NotRunning`, which callers treat as "keep waiting", not as a failure. `Credentials`' `Debug` hides the password; keep it hidden.
  - `client::LcuClient`: REST `GET` against `https://127.0.0.1:<port>` with basic auth (`riot:<password>`). It accepts invalid certificates, because the LCU's certificate is signed by Riot's own root (there is a TODO to pin that root). This is acceptable only because every URL points at 127.0.0.1.
  - `events::EventStream`: WebSocket on the same port, speaking a WAMP 1.0 subset. It sends `[5, name]` to subscribe and receives `[8, name, {uri, eventType, data}]`. Subscribe to narrow event names such as `GAMEFLOW_PHASE` and `CHAMP_SELECT_SESSION`, not the `OnJsonApiEvent` firehose. `next()` returning `None` means the client closed.
  - `champ_select`: serde models that keep only the fields Oxward uses, with `#[serde(default)]` everywhere, because Riot adds and renames fields without notice. Unknown fields must be ignored and missing ones must default. `Champions` builds an id → name map from the client's own `champion-summary.json`, so it always matches the installed patch and needs no internet request.
- **`crates/oxward`**: the terminal binary, on a current-thread tokio runtime. `run_forever` loops: `wait_for_client` (polls the lockfile) → `watch` (retries until the freshly started client's API answers, opens the event stream, takes an initial snapshot of phase and session, then applies events to `View`) → reconnects when the client closes. `View` prints only when the rendered text changes.

### Layout conventions

- New features that talk to an outside system get their own crate under `crates/` (planned: `oxward-riot`, `oxward-ui`). Every crate's `Cargo.toml` must contain `[lints] workspace = true`. The workspace forbids `unsafe_code`; a crate that truly needs it (for example Win32 calls for the overlay) allows it in one small module, with a comment explaining why.
- Unit tests go inline in `#[cfg(test)] mod tests`. Tests that only use a crate's public API go in that crate's `tests/` folder, and their recorded client JSON goes in `tests/fixtures/` (loaded with `include_str!`). Fixtures should keep fields Oxward doesn't model, so the tests prove that unknown fields are ignored. Redact real names, PUUIDs and chat credentials.
- There is no `data/` folder: champion data comes from the running client at runtime.

### Roadmap

[docs/ROADMAP.md](docs/ROADMAP.md) splits the work into phases, each with a RAM budget. Check which phase a change belongs to and keep the checkboxes up to date. Two open decisions there shape the code: where the Riot API key lives (a key must not ship inside a distributed app, so a release needs a proxy server), and where build data comes from.

## Hard constraints (Riot policy)

- Use only the client's local API and Riot's official APIs. Never read game memory or inject into the game process (Vanguard blocks this, and Riot's policies forbid it). An overlay must be a separate window.
- Never show information the game hides. Players who arrive without a name (the enemy team, anonymous champ select) are shown as `(hidden)`. Never try to de-anonymise them.
- No features that make decisions for the player. No MMR calculators, no Augment or Arena item win rates, no TFT scouting during a game, no enemy cooldown tracking.
