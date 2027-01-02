# Oxward roadmap

What is left to do. Details live in separate files, to read when needed:

| File | What |
| --- | --- |
| [recording.md](recording.md) | Recording a game, and what the recordings showed |
| [riot-api.md](riot-api.md) | Keys, rate limits, where match and build data can come from, New Dawn |
| [release.md](release.md) | What a public release needs, what to ask Riot, and its rules on money |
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

**Order decided on 2027-01-01:** the post-game view and the overview come before
the overlay. The overview uses what the post-game view builds. The overlay needs
neither, so it can still move.

## Done

- **Phase 0:** foundation (terminal prototype)
- **Phase 1:** solid base (reconnects, pinned certificate, recorder, CI)
- **Phase 2:** Riot API (rank, mastery, form, win rate over 15 games)
- **Phase 3:** native window, tray and settings
- **Phase 4:** live game panel, for a second screen. What stays out of it: enemy
  cooldown timers, jungle timers, anything the game doesn't show you
- **Phase 5:** runes in champ select: the pages League recommends, with a
  suggestion, and the one you saved. Nothing is added until Riot has shown what
  [New Dawn](riot-api.md#new-dawn) does to runes

- [ ] Left from phase 1: a full day of normal play (queue, dodge, games, client
      restarts) without a crash or a stale view

## Phase 6: After the game (now)

A look back at the game you just played. The client already has a plain gold graph,
so what Oxward adds is when the game turned, you next to your lane opponent, and a
history.

- [x] Check what the client's own match history gives: gold, XP and events per
      minute, and your runes, [without a key](riot-api.md#your-own-games)
- [x] Read a finished game by its id. The client's list can lag behind, and it has
      the lanes wrong; its post-game screen does better
- [x] Save every game for phase 7, and your rank after it. From the first version
      on, because the client keeps only 20 games and no history of your LP. No
      names, no account codes and no game ids. The privacy page has to say so first
- [x] The view: the turning point, and you next to your lane opponent in gold, XP
      and CS. Your last game stays on screen until the next champ select
- [x] The gold lead per minute, with the fights and objectives on it
- [x] Arrows to older games, to judge the turning points of more than ten
- [x] Try it with a real ranked game. On 2027-01-02 the look back was there after a
      second, with the turning point where the player saw it, but
      [without the LP](riot-api.md#your-own-games)
- [ ] See the LP after another ranked game, now that Oxward asks for it
- [ ] Go through your games with the arrows, and see whether the other turning
      points are right

The turning point is the biggest gold swing that was never won back, where gold
counts for less the further a team is ahead
([tried on ten games](backlog.md#the-turning-point)). It says when a game turned,
not why or through whom.

Players show as their champion, not by name: the match history doesn't say who
hid theirs.

## Phase 7: Your overview

What Oxward shows when it opens, instead of a line of text. One question: what is
changing in how you play?

- [ ] Your last 20 games against the 100 before: CS, deaths, vision and early
      gold. Those 100 are what phase 6 saved, or come from Riot's web API with a
      key
- [ ] Results per champion
- [ ] When the games you lose usually turn, from phase 6
- [ ] Your rank over time. Neither the client nor Riot's web API seems to keep a
      history of it, so it starts with what phase 6 saves
- [ ] A smarter rune suggestion, based on the runes you played, if New Dawn
      leaves room for it. The rule is one function, in `suggest.rs`

Every number says how many games it is from. No win rates over a short period:
over 20 games the margin is about 22 points either way.

## Phase 8: Overlay (optional)

- [ ] Wait for Riot's reveal of [New Dawn](riot-api.md#new-dawn), and for what it
      says about the API
- [ ] Decide what goes in it, and
      [ask Riot](release.md#what-to-ask-riot-first) before it shows anything
      live. On a second screen, the live panel already shows most of it
- [ ] A separate, transparent, always-on-top, click-through window, never drawn
      into the game itself
- [ ] Works in borderless and windowed mode (exclusive fullscreen hides other
      windows; document this)
- [ ] Off by default, with a hotkey to toggle

egui 0.38 has a setting for each of those window styles (not tried yet), so maybe
only the hotkey needs `unsafe`: one small module that allows it, or a crate.

## Phase 9: Release

- [ ] Personal key: applied on 2026-12-23, waiting for Riot
- [x] [A page](https://wiebemermans.be/projects/oxward/) on our own domain, with
      terms and a privacy policy. Riot verified the site on 2026-12-31
- [ ] A download or video on that page. A production key
      [needs it](riot-api.md#keys)
- [ ] Screenshot of the window for that page: demo champ select (`--replay
      crates/oxward-lcu/tests/fixtures/aram_mayhem.jsonl --demo`), without real
      names and without champion icons (Riot's artwork)
- [ ] Production key. **Apply as soon as others can use Oxward:** Riot wants a
      nearly finished app, and [approval can take over a year](riot-api.md#keys)
- [ ] Decide whether the first release waits for that key:
      [much works without it](release.md#what-needs-a-key-or-a-server)
- [ ] Proxy server that holds the key
- [ ] Installer (MSI or similar), optional start with Windows
- [ ] Auto-update, or at least an update check
- [ ] Code signing, so SmartScreen doesn't block the download
- [ ] Crash logs written locally, never sent without asking
- [ ] A setting to not keep your games
- [ ] User docs and a changelog

**Done when:** a stranger can install Oxward and use it for a week, and it stays
near the memory target above.

## Later

In any order; the release doesn't wait for these.

- [ ] A small model for the turning point, which knows what a lead is worth at
      that minute of the game ([backlog.md](backlog.md#a-win-probability-model))
- [ ] Decide where build data comes from: a script that samples matches each
      patch is the favourite ([riot-api.md](riot-api.md#storing-matches))
- [ ] With that data: how many games each rune page was played in. League doesn't
      say, so that is what Oxward can add to it
- [ ] With that data: import an item set (`/lol-item-sets/...`). League already
      keeps your own sets per champion, so saving those again adds nothing

**Not allowed:** Augment and Arena item win rates. Choosing for the player:
show several options, and import only after a click.
