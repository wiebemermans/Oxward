# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Oxward is a lightweight League of Legends companion in Rust (edition 2024, Rust 1.95+), built as an alternative to Chromium/Overwolf apps like Porofessor. Low resource use is the whole point of the project (the window uses about 25 MB in Task Manager, 30–35 MB in champ select with icons, against a 40 MB budget; the terminal view under 3 MB; measure with `scripts/measure.ps1`, numbers in the README): avoid heavy dependencies, and keep the release profile settings (`lto`, `codegen-units = 1`, `strip`, `panic = "abort"`). For example, `lockfile.rs` deliberately hand-parses one YAML key so it doesn't need a YAML crate.

## Commands

```powershell
cargo run                                # the window, plus logs in this console; waits for the League client
cargo run -- --terminal                  # the old terminal view (debug builds only: release builds have no console)
cargo run -- --minimized                 # start hidden in the tray
cargo run -- --replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo --speed 2   # no League needed
cargo build --release                    # what measure.ps1 measures; logs go to %LOCALAPPDATA%\Oxward\oxward.log
cargo test                               # all tests in the workspace
cargo test -p oxward-lcu                 # one crate
cargo test -p oxward-lcu parses_lockfile # one test, by name filter
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo test -p oxward-lcu --example record   # the recorder's own unit tests
cargo run -p oxward-lcu --example record -- crates/oxward-lcu/tests/fixtures/<name>.jsonl   # record live client traffic
pwsh -File scripts/measure.ps1 [-Seconds 60] [-NoBuild] [-Arguments "--replay <file> --demo"]   # RAM/CPU of the release build
pwsh -File scripts/measure.ps1 -NoBuild -Interval 0.25 -NoPrivateWs -Csv <file> -Arguments "..."   # every sample to a CSV, for spikes
pwsh -File scripts/resize.ps1            # resizes the running window by script (second terminal); worst case for the resize spike
cargo run -p oxward-riot --example lookup   # live Riot API check for the signed-in player (client running, key set)
```

CI ([.github/workflows/ci.yml](.github/workflows/ci.yml)) runs `fmt --check`, clippy with `-D warnings`, and the tests on `windows-latest`. Run all three locally before committing.

Logging uses `RUST_LOG`, for example `RUST_LOG=oxward=debug,oxward_lcu=debug,oxward_riot=debug` (the default is `info` for `oxward` and `oxward_lcu`). Settings come from environment variables or `.env` (see `.env.example`); the environment wins. `.env` is not loaded into the environment (`set_var` is unsafe in Rust 2024 and the workspace forbids unsafe code): `crates/oxward/src/config.rs` answers lookups, and its `Debug` shows keys only. `RIOT_API_KEY` turns on the Riot API lines in champ select, `OXWARD_PLATFORM` (such as `euw1`) overrides the server detected from the client, `OXWARD_LEAGUE_DIR` overrides where League is installed.

## Architecture

Cargo workspace with `members = ["crates/*"]`. Shared package metadata sits under `[workspace.package]`.

- **`crates/oxward-lcu`**: library for the League Client ("LCU") running on this PC.
  - `lockfile`: finds the install folder and parses `LeagueClient:<pid>:<port>:<password>:<protocol>`. The folder comes from `OXWARD_LEAGUE_DIR`, then Riot's `product_settings.yaml` under `C:\ProgramData`, then `C:\Riot Games\League of Legends`. A missing lockfile maps to `Error::NotRunning`, which callers treat as "keep waiting", not as a failure. `Credentials`' `Debug` hides the password; keep it hidden.
  - `tls`: the one native-tls connector for REST and WebSocket. It trusts only Riot's root (`certs/riotgames.pem`, no system roots) and checks the host name: the client's certificate lists `127.0.0.1` and `localhost`. Never fall back to accepting invalid certificates; `tests/tls.rs` fails if anything but Riot's root is trusted. Riot's root is a SHA-1 v1 certificate and the client's leaf has no Authority Key Identifier: Schannel accepts that, but strict verifiers (Python 3.13+ by default, and likely rustls/webpki) reject it, so switching TLS backends needs a live re-test.
  - `client::LcuClient`: `get` / `get_bytes` (raw bodies, e.g. champion icons) / `post` / `put` / `delete` against `Credentials::base_url()` with basic auth (`riot:<password>`). Empty replies (204) parse as `null`, so `()` and `Option<_>` work as reply types; non-2xx is `Error::Status`.
  - `events::EventStream`: WebSocket on the same port, speaking a WAMP 1.0 subset. It sends `[5, name]` to subscribe and receives `[8, name, {uri, eventType, data}]`. Subscribe to narrow event names (`GAMEFLOW_PHASE`, `GAMEFLOW_SESSION`, `CHAMP_SELECT_SESSION`), not the `OnJsonApiEvent` firehose. An event name is `OnJsonApiEvent` plus the REST path with `/` replaced by `_`.
  - `connection`: `watch(Options)` spawns the task that owns the connection and sends `ConnectionEvent::{Connected(LcuClient), Event, Disconnected}`. A dropped socket to a running client reconnects and sends `Connected` again without a `Disconnected`, so consumers must re-take snapshots on every `Connected`. `Disconnected` means the lockfile disappeared or changed. A stale lockfile (client crashed) retries quietly at `debug` level.
  - Scheme: a lockfile protocol of `http` makes `base_url` / `websocket_url` use `http` / `ws`. The real client always says `https`; this exists so tests can run fake servers (`wiremock` for REST, `tokio_tungstenite::accept_async` for the event stream; see `tests/rest.rs` and `tests/connection.rs`).
  - `champ_select`: serde models that keep only the fields Oxward uses, with `#[serde(default)]` everywhere, because Riot adds and renames fields without notice. Unknown fields must be ignored and missing ones must default. `Champions` builds an id → name map from the client's own `champion-summary.json`, so it always matches the installed patch and needs no internet request. `Player::name_visible()` (`nameVisibilityType == "VISIBLE"` and a non-empty name) gates what is shown, even if a hidden player arrives with a name; `Player::lookup_allowed()` (visible, plus a tag line) is the one gate for Riot API lookups. Anything else counts as hidden. Rendering lives in `oxward-ui`, not here.
  - `region::RegionLocale`: `/riotclient/region-locale` gives the server's short name (`EUW`, `EUNE`, `NA`), which `oxward_riot::Platform::from_client_region` maps to a routing value.
- **`crates/oxward-riot`**: client for Riot's official web API (account-v1, league-v4, champion-mastery-v4, match-v5).
  - `client::RiotClient`: `get(host, endpoint, path)`. `Target::Riot` sends to `https://{host}.api.riotgames.com{path}` with the key in `X-Riot-Token` (a sensitive header, never a query parameter). `Target::Base(url)` sends to `{url}/{host}{path}`: wiremock in tests, and later the proxy that holds the key for a public release, so that needs no client rewrite. `ApiKey` holds the key as a sensitive header value and its `Debug` hides it. Redirects are never followed (reqwest would carry `X-Riot-Token` to another host). Errors name the endpoint (`"league-v4.entries-by-puuid"`), never the path, and reqwest errors are stripped of their URL: paths hold PUUIDs and Riot IDs, and logs get pasted into public issues. Put user values in paths with `segment()`. 401/403 is `Error::Unauthorized` (development keys expire after 24 hours).
  - `routing`: league-v4 and mastery are served per `Platform` (`euw1`), account-v1 and match-v5 per `Region` (`europe`). account-v1 has no `sea` host, so SEA platforms use `asia` for it.
  - `rate_limit`: per host (app limits) and per host + endpoint (method limits), learned from `X-*-Rate-Limit[-Count]` headers, starting from a development key's 20/1 s and 100/120 s. `acquire` waits for room; a 429 waits for `Retry-After` and is retried once.
  - `account` / `league` / `mastery` / `matches`: endpoints as `impl RiotClient` blocks, models trimmed like `champ_select`. The client's own puuid is not accepted by the Riot API (400, checked live), so every lookup starts from the Riot ID via account-v1.
  - `players::PlayerLookup`: `basics` (account → rank → mastery for all champions in one request) and `recent` (the last 15 match ids in a queue, then as many matches as asked for, plus older ones already cached), each behind a `cache::TtlCache`. `FORM_GAMES` (5) make the W/L letters, `RECENT_GAMES` (15) the win rate and K/D/A on a champion; 15 keeps five new allies under a development key's 100 requests per 2 minutes. Matches are shared between premades. `PlayerInfo::champion_stats` works from the cached games, so a new hover costs no request.
  - Fixtures in `tests/fixtures/*.json` are hand-made with placeholder identities (`puuid-1`, `Player1`, `TAG1`, `EUW1_1000000001`); `tests/api.rs` enforces that. Never commit a live reply: match-v5 replies hold ten other players' identities. `examples/lookup.rs` prints only the shape of live replies.
- **`crates/oxward-ui`**: what the views draw, with no LCU or Riot types and no network calls. `model::Snapshot` is plain data (client phase, Riot status, champ select with `Ally` / `Enemy`); a hidden ally has `riot_id: None` and `Lookup::Off`, and `Enemy` has no name field at all. `format` holds the wording both views share, `text` the terminal view's champ select text.
  - `window`: eframe 0.38 on `glow` (OpenGL; wgpu measured 260+ MB because it picks the NVIDIA GPU) with `default_fonts` and `system_fonts` (Windows fonts for Korean/Japanese/... Riot IDs, memory-mapped). The backend thread calls `Feed::publish(snapshot)`, which stores it and wakes the window; `App::ui` only reads the latest snapshot. `screens.rs` draws it; the only repaint without a new snapshot is the champ select clock, once per second (`next_tick`). No spinners or animations: idle CPU stays at 0. `icon.rs` draws the placeholder app icon in code. A mouse resize snaps to 16-point steps (`RESIZE_STEP`, `ViewportCommand::ResizeIncrements`) and `resize_watch.rs` logs each resize (debug per change, one info `Resize burst over` line per drag); resizing still spikes memory, a known limitation ([docs/resize-spike.md](docs/resize-spike.md)).
  - Champion icons: the snapshot carries `icons: Arc<HashMap<i64, Icon>>` (48×48 RGBA, decoded by the shell). `textures.rs` uploads one the first time it is drawn and frees every texture not drawn in a frame: each texture costs 0.1–0.2 MB in the driver, far more than its pixels, so they must not pile up over a session.
  - `tray.rs` (`tray-icon`, no default features): left click shows, right click is the Show / Quit menu (`with_menu_on_left_click(false)`: the default opens a modal menu loop that blocks eframe). Tray handlers only set flags and request a repaint; `App::logic` sends every window command, because `ui()` isn't called while the window is hidden. The close button hides to the tray (closing quits if the tray failed); champ select pops the window up without `Focus`, raised by a brief always-on-top. eframe 0.38 shows the window after its first frame whatever `with_visible` says, so start minimized hides it in the first `logic()` call.
  - What goes back to the shell: `window::Launch` carries the `Settings`, an `on_command` callback (`Command`, sent into a tokio channel the backend `select!`s on) and an `on_settings_changed` callback (the shell saves `%APPDATA%\Oxward\settings.toml` via `settings_file.rs`, atomically; a broken file reads as defaults and is left alone until a setting changes). The window's position and size are eframe's own `persist_window`, in `%APPDATA%\Oxward\window.ron`; egui-winit clamps a saved position onto a monitor that still exists. Light and dark themes each have a colour set (`style::Colors`), and a test keeps every text colour at 4.5:1 contrast on both.
- **`crates/oxward`**: the app shell. The window owns the main thread; the client and Riot tasks run on one background thread with a current-thread tokio runtime, publishing to the window's `Feed` (`--terminal`: the same tasks on the main thread, printing). Release builds are `windows_subsystem = "windows"` (no console) and log to `%LOCALAPPDATA%\Oxward\oxward.log` (previous run in `oxward.old.log`), panics included. `backend::run` `select!`s over `connection::watch` and the Riot task: on `Connected` it loads champion names (only when the credentials changed, retrying while the freshly started client boots), makes sure a Riot task runs for the client's server, and catches up on the phase and champ select; on `Event` it updates `State` (`state.rs`); on `Disconnected` it resets it. After every change it hands `State::snapshot()` to the view, and after each client event it sends `State::wanted()` (the visible allies) to the Riot task. `State::snapshot` is the one place that decides what may be shown about a player (`Player::riot_id()`, `lookup_allowed()`). `terminal.rs` logs the phase and prints champ select only when the text changed.
  - `single_instance.rs`: the live window takes an exclusive lock on `%LOCALAPPDATA%\Oxward\oxward.lock` before logging starts (so a second launch can't rotate the first one's log); a second live window exits with code 0. `--terminal` and `--replay` don't take it.
  - `icons.rs`: a task like the Riot one fetches each shown champion's icon once from `/lol-game-data/assets/v1/champion-icons/{id}.png`, decodes it (`png`) and shrinks it to 48 px by hand; a failed id isn't retried for that client.
  - Test aids (`args.rs`, hand-parsed): `--replay <file>` (`replay.rs`) plays a recording through the same `State`, with no network at all; `--demo` (`demo.rs`) adds deterministic made-up player data and is refused without `--replay`, so fake ranks never sit next to real names. Snapshots carry `source` and `demo` so views label them. Champion names for replays come from `%LOCALAPPDATA%\Oxward\champions.json` (`champion_cache.rs`), written after each successful load from a live client.
  - `riot.rs`: the Riot task gets `Wanted` over a `watch` channel and sends `Update`s back over `mpsc`. It looks up rank and mastery for every ally first, then everyone's last 5 games, then the older 10. When `Wanted` changes, the lookup under way is dropped (`select!` on `wanted.changed()`; safe because the caches only change after a reply) and a new pass starts. A failed lookup sends `Update::Unavailable` ("no data"); `PlayerInfo::ranks` keeps both Summoner's Rift ranks and `rank(queue)` picks the one for the queue being played (`league::for_queue`: flex in 440, solo/duo in 420, else solo then flex); ranks that didn't load are `None` and left out, never shown as "Unranked". `Update::KeyRejected` turns the lines off until the key is reloaded: the window's Reload key button sends `Command::ReloadKey`, and `Riot::reload` re-reads `.env`, drops the task with its caches and starts over for the connected client. Without a key there is no task at all. If the server can't be read on connect, `main.rs` retries at the next champ select.

### Layout conventions

- New features that talk to an outside system get their own crate under `crates/` (as `oxward-lcu`, `oxward-riot` and `oxward-ui` do). Every crate's `Cargo.toml` must contain `[lints] workspace = true`. The workspace forbids `unsafe_code`; a crate that truly needs it (for example Win32 calls for the overlay) allows it in one small module, with a comment explaining why.
- Unit tests go inline in `#[cfg(test)] mod tests`. Tests that only use a crate's public API go in that crate's `tests/` folder, and their client data goes in `tests/fixtures/`. Fixtures keep fields Oxward doesn't model, so the tests prove that unknown fields are ignored.
- Recordings (`tests/fixtures/*.jsonl`, one WAMP frame per line) come from `examples/record.rs` and are replayed by `tests/replay.rs`, which also enforces a 300 KB limit and that identity fields hold only placeholders. The repo is public, so the recorder redacts names, tags, PUUIDs, summoner/account ids (including `gameDodge.dodgeIds`), profile icons, chat and spectator secrets, server IPs, game ids and any other UUID (such as the champ select session's `id`), and shifts timestamps. It refuses to write a frame that still contains the signed-in player's identity. When the client grows a new identity-bearing field, add it to the recorder's rules rather than editing a recording by hand. Before committing a new recording, check it yourself for the player's own values as well.
- There is no `data/` folder: champion data comes from the running client at runtime.

### Roadmap

[docs/ROADMAP.md](docs/ROADMAP.md) holds only what is left to do, per phase, with one RAM budget. Check which phase a change belongs to and keep the checkboxes up to date. Keep it thin: findings, measurements and background go in the other files in `docs/`, which its first table lists; read those only when a task needs them, and drop finished phases to one line. Where the Riot API key lives is decided: a development or personal key in `.env`, for the developer's own use only, until a public release, which needs a registered product key behind a proxy server (`Target::Base`); a key must never ship inside a distributed app. Still open: where build data comes from (phase 5; options in [docs/riot-api.md](docs/riot-api.md)).

## Hard constraints (Riot policy)

- Use only the client's local API and Riot's official APIs. Never read game memory or inject into the game process (Vanguard blocks this, and Riot's policies forbid it). An overlay must be a separate window.
- Never show information the game hides. Players who arrive without a name (the enemy team, anonymous champ select) are shown as `(hidden)`. Never try to de-anonymise them.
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
