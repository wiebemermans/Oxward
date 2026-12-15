# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Oxward is a lightweight League of Legends companion in Rust (edition 2024, Rust 1.85+), built as an alternative to Chromium/Overwolf apps like Porofessor. Low resource use is the whole point of the project (under 3 MB in Task Manager; measure with `scripts/measure.ps1`, numbers in the README): avoid heavy dependencies, and keep the release profile settings (`lto`, `codegen-units = 1`, `strip`, `panic = "abort"`). For example, `lockfile.rs` deliberately hand-parses one YAML key so it doesn't need a YAML crate.

## Commands

```powershell
cargo run --release                      # run the terminal app; waits for the League client
cargo test                               # all tests in the workspace
cargo test -p oxward-lcu                 # one crate
cargo test -p oxward-lcu parses_lockfile # one test, by name filter
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo test -p oxward-lcu --example record   # the recorder's own unit tests
cargo run -p oxward-lcu --example record -- crates/oxward-lcu/tests/fixtures/<name>.jsonl   # record live client traffic
pwsh -File scripts/measure.ps1 [-Seconds 60] [-NoBuild]   # RAM/CPU of the release build
```

CI ([.github/workflows/ci.yml](.github/workflows/ci.yml)) runs `fmt --check`, clippy with `-D warnings`, and the tests on `windows-latest`. Run all three locally before committing.

Logging uses `RUST_LOG`, for example `RUST_LOG=oxward=debug,oxward_lcu=debug` (the default is `info` for both). Set `OXWARD_LEAGUE_DIR` to override where League is installed. Configuration lives in `.env` (see `.env.example`). `RIOT_API_KEY` is not used yet.

## Architecture

Cargo workspace with `members = ["crates/*"]`. Shared package metadata sits under `[workspace.package]`.

- **`crates/oxward-lcu`**: library for the League Client ("LCU") running on this PC.
  - `lockfile`: finds the install folder and parses `LeagueClient:<pid>:<port>:<password>:<protocol>`. The folder comes from `OXWARD_LEAGUE_DIR`, then Riot's `product_settings.yaml` under `C:\ProgramData`, then `C:\Riot Games\League of Legends`. A missing lockfile maps to `Error::NotRunning`, which callers treat as "keep waiting", not as a failure. `Credentials`' `Debug` hides the password; keep it hidden.
  - `tls`: the one native-tls connector for REST and WebSocket. It trusts only Riot's root (`certs/riotgames.pem`, no system roots) and checks the host name: the client's certificate lists `127.0.0.1` and `localhost`. Never fall back to accepting invalid certificates; `tests/tls.rs` fails if anything but Riot's root is trusted. Riot's root is a SHA-1 v1 certificate and the client's leaf has no Authority Key Identifier: Schannel accepts that, but strict verifiers (Python 3.13+ by default, and likely rustls/webpki) reject it, so switching TLS backends needs a live re-test.
  - `client::LcuClient`: `get` / `post` / `put` / `delete` against `Credentials::base_url()` with basic auth (`riot:<password>`). Empty replies (204) parse as `null`, so `()` and `Option<_>` work as reply types; non-2xx is `Error::Status`.
  - `events::EventStream`: WebSocket on the same port, speaking a WAMP 1.0 subset. It sends `[5, name]` to subscribe and receives `[8, name, {uri, eventType, data}]`. Subscribe to narrow event names (`GAMEFLOW_PHASE`, `GAMEFLOW_SESSION`, `CHAMP_SELECT_SESSION`), not the `OnJsonApiEvent` firehose. An event name is `OnJsonApiEvent` plus the REST path with `/` replaced by `_`.
  - `connection`: `watch(Options)` spawns the task that owns the connection and sends `ConnectionEvent::{Connected(LcuClient), Event, Disconnected}`. A dropped socket to a running client reconnects and sends `Connected` again without a `Disconnected`, so consumers must re-take snapshots on every `Connected`. `Disconnected` means the lockfile disappeared or changed. A stale lockfile (client crashed) retries quietly at `debug` level.
  - Scheme: a lockfile protocol of `http` makes `base_url` / `websocket_url` use `http` / `ws`. The real client always says `https`; this exists so tests can run fake servers (`wiremock` for REST, `tokio_tungstenite::accept_async` for the event stream; see `tests/rest.rs` and `tests/connection.rs`).
  - `champ_select`: serde models that keep only the fields Oxward uses, with `#[serde(default)]` everywhere, because Riot adds and renames fields without notice. Unknown fields must be ignored and missing ones must default. `Champions` builds an id → name map from the client's own `champion-summary.json`, so it always matches the installed patch and needs no internet request.
- **`crates/oxward`**: the terminal binary, on a current-thread tokio runtime. `main.rs` consumes `connection::watch`: on `Connected` it loads champion names (only when the credentials changed, retrying while the freshly started client boots) and snapshots the phase and champ select; on `Event` it updates `View` (`view.rs`), which prints only when the rendered text changes; on `Disconnected` it resets the view.

### Layout conventions

- New features that talk to an outside system get their own crate under `crates/` (planned: `oxward-riot`, `oxward-ui`). Every crate's `Cargo.toml` must contain `[lints] workspace = true`. The workspace forbids `unsafe_code`; a crate that truly needs it (for example Win32 calls for the overlay) allows it in one small module, with a comment explaining why.
- Unit tests go inline in `#[cfg(test)] mod tests`. Tests that only use a crate's public API go in that crate's `tests/` folder, and their client data goes in `tests/fixtures/`. Fixtures keep fields Oxward doesn't model, so the tests prove that unknown fields are ignored.
- Recordings (`tests/fixtures/*.jsonl`, one WAMP frame per line) come from `examples/record.rs` and are replayed by `tests/replay.rs`, which also enforces a 300 KB limit and that identity fields hold only placeholders. The repo is public, so the recorder redacts names, tags, PUUIDs, summoner/account ids (including `gameDodge.dodgeIds`), profile icons, chat and spectator secrets, server IPs and game ids, and shifts timestamps. It refuses to write a frame that still contains the signed-in player's identity. When the client grows a new identity-bearing field, add it to the recorder's rules rather than editing a recording by hand. Before committing a new recording, check it yourself for the player's own values as well.
- There is no `data/` folder: champion data comes from the running client at runtime.

### Roadmap

[docs/ROADMAP.md](docs/ROADMAP.md) splits the work into phases, each with a RAM budget. Check which phase a change belongs to and keep the checkboxes up to date. Two open decisions there shape the code: where the Riot API key lives (a key must not ship inside a distributed app, so a release needs a proxy server), and where build data comes from.

## Hard constraints (Riot policy)

- Use only the client's local API and Riot's official APIs. Never read game memory or inject into the game process (Vanguard blocks this, and Riot's policies forbid it). An overlay must be a separate window.
- Never show information the game hides. Players who arrive without a name (the enemy team, anonymous champ select) are shown as `(hidden)`. Never try to de-anonymise them.
- No features that make decisions for the player. No MMR calculators, no Augment or Arena item win rates, no TFT scouting during a game, no enemy cooldown tracking.
