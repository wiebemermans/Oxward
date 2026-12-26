# Recording a game

The recorder writes what the League client and the game's own API say to a
file, with every player's identity replaced. The recordings are test fixtures,
and the live panel is built on them.

## How to

Start it in the repo folder before queueing, play, and stop it with Ctrl+C
once back in the lobby.

```powershell
New-Item -ItemType Directory -Force target/recordings   # once
cargo run -p oxward-lcu --example record -- target/recordings/<name>.jsonl
```

`target/` is ignored by git, so nothing is committed by accident, but
`cargo clean` deletes it.

For a game with hidden names, turn on "Hide other players' names" in the
League settings first. `HidePlayerNames=1` in `Config\game.cfg`, in the League
folder, says that it is on.

## What it may say

- `game API, 11 s into the game: 10 players`: all is well. "No connection" and
  "HTTP status 404" before that are normal while the game loads.
- `certificate problem`: keep playing and keep the error line. During the game,
  this shows the certificate:

  ```powershell
  "" | & "C:\Program Files\Git\usr\bin\openssl.exe" s_client -connect 127.0.0.1:2999 -showcerts
  ```

- `survived redaction`: it stopped before writing something private. Report
  the field's name, never its value.
- Over 300 KB: fine, trim it afterwards. Queue and lobby switches and small
  champ select steps can go; keep the phases and all player lists.

## Before committing one

1. Look for your own name, tag and ids in it.
2. Bring it under 300 KB.
3. Move it to `crates/oxward-lcu/tests/fixtures/` and run
   `cargo test -p oxward-lcu --test replay`, which checks both.

## What the recordings showed

From two normal drafts on 2026-12-22 (one is `normal.jsonl`, trimmed):

- **Certificate:** the game's lists `localhost` and `127.0.0.1` and comes from
  Riot's own root, so the pinned connector works.
- **Loading:** the game API refuses connections, then answers 404. The first
  player list came 11 to 16 s after the phase became `InProgress`, with
  everyone at level 1 and without items. It may still have been the loading
  screen, so a list doesn't prove that the game has started.
- **Order:** the local player comes first in the first list. Later lists go by
  team and position, so the panel must sort for itself.
- **CS** was a multiple of 10 for everyone in the last list of both games, so
  it seems to be rounded and won't match the scoreboard
  ([confirmed later](#the-api-next-to-the-tab-scoreboard)).
- **Bans:** in champ select, the client's `bans` lists stayed empty. The bans
  were only in `actions`, as completed `ban` entries. The enemies' had champion
  0 until the client revealed all ten at once. `Session::shown_bans` handles it.

From an ARAM Mayhem game with "Hide other players' names" on, on 2026-12-23
(`hidden_names.jsonl`):

- **The API still sends the real names.** `riotId`, `riotIdGameName` and
  `riotIdTagLine` don't change. Only `summonerName` does: the champion's name
  instead of the full Riot ID. So `live::Player::name_visible` shows a name only
  if `summonerName` is exactly the full Riot ID.
- **Your own row** looks the same as the others, and `activeplayername` is your
  champion's name, without a tag. The Tab scoreboard does show your own name,
  and champion names for everyone else.
- **One enemy had no name at all:** empty name and tag, and `#` as `riotId`.
  Probably someone with "Hide My Name" on.
- **Champ select** still marked the four teammates `VISIBLE`, with their names.
  The client's own screen shows them too (checked in the game below).

## The API next to the Tab scoreboard

A normal draft on 2026-12-23 with "Hide other players' names" on, not recorded
as a fixture. The player list was logged every 5 s (406 lists) and compared
with six screenshots of Tab, taken between 4:29 and 16:30.

- **Enemies out of sight** (dimmed, with a `?` on Tab): level, items and K/D/A
  were the same as on Tab in all 13 rows that could be read. The API was never
  ahead.
- **The API seems to update an enemy only when they are seen.** The enemy
  jungler went from level 1 to 4 and from 4 to 6 between two lists 5 s apart,
  the second time with three new items. Nobody else skipped a level.
- **CS is rounded down to a multiple of 10** for everyone. That is on purpose:
  Riot's example is that a jungler's exact CS could give away their path
  ([#416](https://github.com/RiotGames/developer-relations/issues/416)).
- **The enemy jungler's CS is also far too low:** 20 where Tab said 105. The same
  in the two games of 2026-12-22, where it ended at 60 and 100 while the local
  player, also a jungler, had 230 and 260. The local player's own was only off by
  the rounding. No recording has somebody else as the jungler of the local
  player's team. So the panel shows every other jungler's CS as a minimum: `20+`.
- **A bot laner's boots disappear** from the items partway through the game. The
  role quest moves them to a slot that the API leaves out
  ([#1238](https://github.com/RiotGames/developer-relations/issues/1238)). Seen
  with four bot laners over three games, as early as level 8. Their item value is
  then 300 to 1,250 gold too low, so the panel shows it as a minimum: `9.4k+`.
- **Champ select:** the client showed the names of all four teammates, the same
  ones as Oxward.
- **Names in the game:** Oxward showed only the local player's, also when it was
  started in the middle of the game.

This is one game, so look again if the panel ever disagrees with Tab.
