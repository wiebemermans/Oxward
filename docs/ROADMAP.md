# Oxward roadmap

What is left to do. Details live in separate files, to read when needed:

| File | What |
| --- | --- |
| [recording.md](recording.md) | Recording a game, and what the recordings showed |
| [riot-api.md](riot-api.md) | Keys, rate limits, storing matches, where build data can come from |
| [release.md](release.md) | What a public release needs, and Riot's rules on money |
| [measurements.md](measurements.md) | Memory measurements and why the window uses OpenGL |
| [resize-spike.md](resize-spike.md) | The memory spike while resizing (accepted limitation) |
| [backlog.md](backlog.md) | Ideas that belong to no phase yet |

Every phase keeps two promises:

1. **Small.** About 40 MB in Task Manager's Memory column, measured with
   `scripts/measure.ps1`. That is a guideline, not a hard limit: 50 MB would be
   fine for a feature that is worth it, and so would a little more CPU.
2. **Within Riot's rules.** Only the local client APIs and Riot's official
   APIs. No game memory, no injection, no hidden information, no decisions made
   for the player.

## Done

- **Phase 0:** foundation (terminal prototype)
- **Phase 1:** solid base (reconnects, pinned certificate, recorder, CI)
- **Phase 2:** Riot API (rank, mastery, form, win rate over 15 games)
- **Phase 3:** native window, tray and settings

- [ ] Left from phase 1: a full day of normal play (queue, dodge, games, client
      restarts) without a crash or a stale view

## Phase 4: Live game panel (now)

From the game's own
[Live Client Data API](https://developer.riotgames.com/docs/lol#game-client-api)
(`https://127.0.0.1:2999`).

- [x] Client for the API (`live`), and the recorder records it
- [x] Ground work: champion aliases, item icons, all icons on one texture
- [x] Record a normal game
- [x] Record a game with "Hide other players' names" on
      ([what it showed](recording.md#what-the-recordings-showed))
- [x] Review the recordings and commit them as fixtures
- [x] The running game in `State`, polled from the API; `--terminal` prints it
- [x] Panel: players with rank, mastery and form, level, score, items and what
      those cost, only as far as the in-game scoreboard shows them
- [x] Compare with Tab in a real game: the API gave nothing about an enemy that
      Tab didn't show, but its CS is wrong
      ([details](recording.md#the-api-next-to-the-tab-scoreboard))
- [x] Check that the client's champ select shows the names Oxward shows, with
      "Hide other players' names" on
- [x] Switches automatically when the game phase is `InProgress`
- [x] Bug: bans didn't show in a draft champ select
- [x] Review the code of the live panel before merging `phase-4`
- [x] Check the panel in a real game: a ranked flex game on 2026-12-26 with all
      ten ranks, the same as Tab except for the CS
      ([details](recording.md#the-api-next-to-the-tab-scoreboard)), at
      [38 MB](measurements.md#with-the-live-panel)
- [x] What that game showed: a solo rank for who has no flex rank, and a wider and
      calmer panel, with recent games only in champ select
- [x] Play a game on top lane: your own jungler's CS is right, so only the enemy
      jungler's still has a `+`
      ([details](recording.md#the-api-next-to-the-tab-scoreboard))
- [x] See the calmer panel in a real game: it reads well

**Not allowed:** enemy cooldown timers, jungle timers, anything the game doesn't
show you.

## Phase 5: Builds, runes and item sets

Doesn't depend on phase 4.

- [ ] Decide where builds come from: a script that samples matches each patch
      (the favourite, see [riot-api.md](riot-api.md#storing-matches)), or
      bundled and user-made pages
- [x] Save the selected rune page per champion and import it again, with two
      buttons in champ select
- [x] Try those buttons in a real champ select
- [ ] Suggest runes for your champion and role in champ select, with the same
      Import button. Matters most to new players. Less urgent than it was, as
      League now recommends runes itself, so it has to add something to that:
      a few common pages side by side, with how many games each was played in.
      Needs the build data above; first check whether the client's own
      recommendations can be read, which would need no data at all
- [ ] Import an item set (`/lol-item-sets/...`). Needs the build data above too:
      League already keeps your own sets per champion, so saving those again
      adds nothing

**Not allowed:** Augment and Arena item win rates. Choosing for the player:
show several options, and import only after a click.

## Phase 6: Overlay (optional)

- [ ] A separate, transparent, always-on-top, click-through window, never drawn
      into the game itself
- [ ] Works in borderless and windowed mode (exclusive fullscreen hides other
      windows; document this)
- [ ] Off by default, with a hotkey to toggle

May need `unsafe` for Win32 window styles: one small module that allows it.

## Phase 7: Release

- [ ] Personal key: applied on 2026-12-23, waiting for Riot
- [ ] Website on our own domain, with a download or video, terms and a privacy
      policy. A production key [needs it](riot-api.md#keys)
- [ ] Screenshot of the window for the Oxward page on the personal site: demo
      champ select (`--replay crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl
      --demo`), without real names and without champion icons (Riot's artwork)
- [ ] Production key. **Apply as soon as the website is up:**
      [approval can take over a year](riot-api.md#keys)
- [ ] Proxy server that holds the key
- [ ] Installer (MSI or similar), optional start with Windows
- [ ] Auto-update, or at least an update check
- [ ] Code signing, so SmartScreen doesn't block the download
- [ ] Crash logs written locally, never sent without asking
- [ ] User docs and a changelog

**Done when:** a stranger can install Oxward and use it for a week, within the
memory budget.
