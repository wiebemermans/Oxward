# Backlog

Ideas that might be built later. When one is picked up, it first moves into a
phase of the [roadmap](ROADMAP.md), with a look at what it costs in memory.

## Player info

- **Form over 10 games instead of 5.** No extra requests, because 15 games load
  anyway. The line gets longer and the letters fill in later.
- **Results on a champion over more than 15 games**, up to a season. This needs
  a production key or stored matches, see [riot-api.md](riot-api.md).

## Champ select insights

Counters and matchups against locked enemy champions, and picks for your
position.

- Riot allows highlighting important decisions and giving several choices, but
  not taking the decision away. So show statistics and options, never "pick
  this". Only use locked champions, nothing about hidden players.
- Needs the build data that is under [Later](ROADMAP.md#later) in the roadmap.
- Room is tight: a section under the enemies, or its own tab.

## The turning point

For the post-game view. It starts as a rule: the three minutes with the biggest
gold swing that was never won back. Tried on 2027-01-01 on ten Summoner's Rift
games of one player, with four ways to count the gold:

| Counting | What it picked |
| --- | --- |
| Plain gold | In 6 games a moment when the winner was already 3.5k to 7.8k ahead |
| The lead as a share of all gold | In 5 games something in the first 6 minutes |
| Only when the lead last changed sides | In 4 games minute 4 or earlier, and in one the very last fight, although most of a 6k lead was lost minutes before |
| `tanh(lead / 6000)`: a big lead counts for less | Never a moment when the winner was more than 2.9k ahead, and in one game the comeback from 6.4k behind |

So Oxward uses the last one. The player was shown four of its moments and, from
memory, found them right.

With one addition: a swing under 0.35 is no turning point. That is some 2,200 gold
when nobody is ahead. In two of the ten games the best and the second-best moment
scored 0.31 and 0.30, and another 6000 picked the other one. The four that the
player knew score 0.51 and up.

Ten games say little about the 6000, but others counted more: `tanh(lead / 6000)`
is the same curve as a win chance whose odds grow 1.4 times with every 1,000 gold,
and in [11,911 ranked games](https://github.com/JulianGomezPalencia/lol-early-game)
those grow 1.46 times at 15 minutes and 1.41 times at 20 and 25. Earlier, gold counts for more
(1.78 at 5 minutes, 1.62 at 10). A scale per minute from those numbers picks the
same four moments, so it isn't worth the extra code yet.

### A win-probability model

This can take the place of the rule later. The rule treats a lead of 3,000 gold
the same at 5 minutes as at 25, where it means less. A model that has seen many
games knows the difference. Oxward saves the lead per minute of every game, so a
better rule also works on old ones.

- **It can be simple.** In a
  [student project](https://astro-wen.github.io/UCLA_C111_LoL/report.html) on
  9,879 Diamond games at 10 minutes, logistic regression was right in 72.4% of
  them and gradient boosting in 71.8%. Riot's own model for
  [esports broadcasts](https://lolesports.com/en-US/news/dev-diary-win-probability-powered-by-aws-at-worlds)
  is a heavier one (xgboost).
- **Oxward stays small.** The training happens in Python, and only the numbers
  that come out go into the app.
- **It needs sampled games.** 5,000 timelines take just under 2 hours with a
  development or personal key, plus the lists to find those games.
- **What counts as a turning point stays our own rule.** None of these sources
  has one.
- Riot's rules don't mention win probability (read on 2027-01-01), so name it
  when registering the app.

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
- **Draw less while the mouse moves.** Now that takes a whole core, on every screen
  ([measurements](measurements.md#with-the-look-back)). It only happens with the mouse
  over Oxward's own window.
- A second launch brings the running Oxward to the front.
- Screen reader support (egui's AccessKit), left out for size.
