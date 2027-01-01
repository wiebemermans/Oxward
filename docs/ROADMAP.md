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
- **Phase 4:** live game panel, for a second screen. What stays out of it: enemy
  cooldown timers, jungle timers, anything the game doesn't show you

- [ ] Left from phase 1: a full day of normal play (queue, dodge, games, client
      restarts) without a crash or a stale view

## Phase 5: Builds, runes and item sets (now)

- [ ] Decide where builds come from: a script that samples matches each patch
      (the favourite, see [riot-api.md](riot-api.md#storing-matches)), or
      bundled and user-made pages
- [x] Save the selected rune page per champion and import it again, with two
      buttons in champ select
- [x] Try those buttons in a real champ select
- [x] Show the pages League itself recommends for your champion and role in
      champ select, with the same Import button. Matters most to new players
- [x] Try those in a real champ select
- [x] Mark one of them as "Suggested", for beginners: the keystone that most of
      League's pages for your role share
- [x] Try that in a real champ select
- [x] One list: the page you saved under League's, marked instead of shown twice
      when it is one of those, and no saving of the same page again
- [x] Try that list in a real champ select
- [ ] A smarter suggestion, based on what you play. Champ select already loads
      your last 15 games (with a Riot key), but not the runes in them. The rule is
      one function, in `suggest.rs`
- [ ] Show how many games each of those pages was played in. League doesn't say,
      so that is what Oxward can add to it. Needs the build data above
- [ ] Import an item set (`/lol-item-sets/...`). Needs the build data above too:
      League already keeps your own sets per champion, so saving those again
      adds nothing

**Not allowed:** Augment and Arena item win rates. Choosing for the player:
show several options, and import only after a click. A suggestion says why, and
never calls a page the best.

## Phase 6: Overlay (optional)

- [ ] A separate, transparent, always-on-top, click-through window, never drawn
      into the game itself
- [ ] Works in borderless and windowed mode (exclusive fullscreen hides other
      windows; document this)
- [ ] Off by default, with a hotkey to toggle

May need `unsafe` for Win32 window styles: one small module that allows it.

## Phase 7: Release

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
- [ ] Proxy server that holds the key
- [ ] Installer (MSI or similar), optional start with Windows
- [ ] Auto-update, or at least an update check
- [ ] Code signing, so SmartScreen doesn't block the download
- [ ] Crash logs written locally, never sent without asking
- [ ] User docs and a changelog

**Done when:** a stranger can install Oxward and use it for a week, within the
memory budget.
