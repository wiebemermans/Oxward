# Backlog

Ideas that might be built later. When one is picked up, it moves into a phase
of the [roadmap](ROADMAP.md), and its RAM budget, first.

## Player info

- **Form over 10 games instead of 5.** No extra requests for allies, whose 15
  games load anyway, but 5 more per enemy. The line gets longer and the letters
  fill in later.
- **Results on a champion over more than 15 games**, up to a season. This needs
  a production key or stored matches, see [riot-api.md](riot-api.md).

## Champ select insights

Counters and matchups against locked enemy champions, and picks for your
position.

- Riot allows highlighting important decisions and giving several choices, but
  not taking the decision away. So show statistics and options, never "pick
  this". Only use locked champions, nothing about hidden players.
- Needs the same data as the builds in phase 5.
- Room is tight: a section under the enemies, or its own tab.

## Window

- **Two team columns** (about 720 px): allies left, enemies right. The enemy
  side stays mostly empty, since enemies only show a champion.
- **A wide table** (about 800 px), one row per ally. Easy to compare, but long
  Riot IDs get cut off.
- **A CPU renderer instead of OpenGL:** 6 MB instead of 25.6 MB, and no
  [resize spike](resize-spike.md). `egui_software_backend` 0.0.3 was too young:
  it pins an older egui and busy-loops on delayed repaints. Only the window
  setup would change.
- **Free the GPU memory in the tray** (about 18 MB) by closing the window and
  opening a new one on Show. Something must handle the tray icon's messages
  while no window exists.
- A second launch brings the running Oxward to the front.
- Screen reader support (egui's AccessKit), left out for size.
