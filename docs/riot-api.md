# Riot API: keys, limits and where matches come from

Checked on 2026-12-22 against Riot's
[portal docs](https://developer.riotgames.com/docs/portal), unless a part says
otherwise. Estimates are marked as such.

## Keys

| Key | Limits, per region | For |
| --- | --- | --- |
| Development | 20 per second, 100 per 2 minutes | Trying things out. Stops working after 24 hours |
| Personal | 20 per second, 100 per 2 minutes | You or a small private group. No public use, not even an open beta |
| Production | 500 per 10 seconds, 30,000 per 10 minutes | A public product. Needs a working prototype, a verified website and Riot's approval |

- The portal says nothing about personal keys expiring.
- **A production key needs a website first**
  ([FAQ](https://developer.riotgames.com/docs/faqs), checked on 2026-12-23).
  Riot doesn't process an application until the site is verified:
  - on a domain we own; a GitHub repository doesn't count
  - it shows what Oxward does and where to download it, with Terms of Service
    and a Privacy Policy
  - after applying, Riot gives a code to put in `riot.txt` in the site's root
    ([steps](https://developer.riotgames.com/how-to-verify-site.html))
- **A personal key needs no verification**, says the
  [portal](https://developer.riotgames.com/docs/portal). Riot still asked for it
  after we applied, and verified wiebemermans.be on 2026-12-31. `riot.txt` is
  gone again, as Riot asks; a production key may need a new one.
- **Open question for Riot**, asked in the application: may Oxward show recent
  results and champion win rate for visible allies? The
  [League policy](https://developer.riotgames.com/docs/lol#game-policy) bars
  information about the current game that the player couldn't know, and the
  general policies bar shaming players over recent performance.
- **Apply as soon as others can use Oxward.** The
  [FAQ](https://developer.riotgames.com/docs/faqs) says that production keys are
  for apps that are finished or nearly so (read on 2027-01-01), and Riot's
  [December 2026 update](https://developer.riotgames.com/devrel-update-december-2026.html)
  mentions waits of over 12 months. It also announces changes to the endpoints
  that development and personal keys can use, without details, and a refresh
  of the policy pages.

## Decided: where the key lives

- For now in `.env`, for the developer's own use only.
- A public release needs a production key on a small proxy server. A key never
  ships inside the app. Oxward can already talk to any base URL that mirrors
  Riot's paths (`{base}/{host}{path}`, `Target::Base`), so the proxy needs no
  rewrite. A cheap VPS would do, or a home server behind a tunnel.

## What a lookup costs

Five allies nobody looked up before take about 85 requests on the match host:
5 accounts, 5 match lists and 75 matches. That is why Oxward loads 15 games per
ally: 20 would go over 100.

In a game all ten names can show, but the panel shows only rank and mastery.
**Decided on 2026-12-26, after the first real game:** no recent games during a
game (before: 5 for an enemy, 15 for an ally). On the match host that leaves:

- After a champ select: 5 requests, for the enemies' accounts. It was 35.
- When Oxward starts during a game: 10. It was 120, more than a development or
  personal key allows in 2 minutes.

Ranks and masteries go to the platform host, which has its own limit. Players
already looked up and matches they share cost nothing again.

The API has no win rate per champion, can't filter matches by champion, and
has no matchup statistics. All of that has to be counted from matches, at one
request each.

## Your own games

For the post-game view and the overview. Two places have them:

| | The League client | Riot's web API |
| --- | --- | --- |
| Key | none | yes, and a production key for a public release |
| Your games | `/lol-match-history/v1/products/lol/current-summoner/matches`, only the last 20 | match-v5, `by-puuid/{puuid}/ids`, goes back further |
| One game | `/lol-match-history/v1/games/{gameId}` | match-v5, `matches/{matchId}` |
| Per minute | `/lol-match-history/v1/game-timelines/{gameId}` | match-v5, `matches/{matchId}/timeline` |
| Can change | with any client update, and with [New Dawn](#new-dawn): Riot doesn't support it | Riot supports it, but [has announced changes](#keys) |

**Use the client:** it has enough for the post-game view, and without a key it
works for everyone. Keep the source behind one type, so that the web API can take
over. Ask for the game that just ended by its id, which the client's gameflow
session already has during the game.

Tried with a real client (patch 16.24): on 2027-01-01 right after a ranked flex
game, and on 2027-01-02 with Oxward open during one. `cargo run -p oxward-lcu
--example match_history` lists your games, and with `-- 1` shows the latest minute
by minute, also to see whether this still works after a patch.

- **A game that just ended** is there a second later, with its timeline. The
  post-game screens have the lanes and the LP within half a second.

- **The list** is always your last 20 games, of all modes, also those you played on
  another PC. `begIndex` and `endIndex` do nothing, not even for fewer games. So an
  overview without a key only goes back further with games that Oxward saved. **It
  may lag behind:** the makers of other tools found that the client keeps the list
  once somebody asked for it, one of them for as long as the client runs
  ([mayhem-tracker](https://github.com/Yhprum/mayhem-tracker)). Not seen yet: after
  Oxward had asked for it, a new game was in it within two minutes.
- **Which player you are:** the list has your row alone, with the number you have
  in the whole game (`participantId`). So nobody has to be found by name. The
  whole game holds the names and PUUIDs of all ten, and nothing says who hid
  theirs: model none of that.
- **A timeline** has a frame for every minute and one for the end, with gold, XP,
  level and CS per player. Its events have a time and a place: kills, buildings
  (`teamId` is the team that lost it) and big monsters (`teamId` is always 0, so
  the team is that of the killer). An elder dragon is a `DRAGON` with the subtype
  `ELDER_DRAGON`, and every voidgrub is a `HORDE` of its own. Inhibitors and the
  turrets at the Nexus come back, so the same one can fall twice. 71 KB for 23
  minutes. ARAM Mayhem has one too. Its last frame has exactly the gold and CS of
  your row (15 games, 9 of them in the jungle).
- **Your row** also has your runes, items, vision score and gold.
- **The lanes are wrong:** one team had two junglers. The client's post-game
  screen does better, with ten different positions in `detectedTeamPosition`
  (`/lol-end-of-game/v1/eog-stats-block`). That is only there while the post-game
  screens are open, which can be seconds, and there is an event for it.
- **LP:** `/lol-ranked/v1/current-lp-change-notification` says what a ranked game
  gave or cost, and your rank after it, just as long as that screen, and is `null`
  the rest of the time. **There is no event for it, so ask:** `/help` lists all 886
  events of the client without this one, and in the first game with Oxward nothing
  came. Neither side seems to have a history of the LP, so save it after every game.
- **Clash** is a `CUSTOM_GAME`, like a game that players set up themselves. Only the
  queue tells them apart: 720 for ARAM Clash (six real games), and 700 on Summoner's
  Rift by Riot's own list.
- **A remake** has `gameEndedInEarlySurrender`, or a result that starts with
  `Abort`, says the code of other tools. Not seen yet.

Riot has players viewing their own match history and stats among its
[approved use cases](https://developer.riotgames.com/docs/lol) (read on
2027-01-01).

## Storing matches

Sites like League of Graphs most likely store every match they fetch. One match
covers ten players, so after millions of matches most lookups need few requests.

An estimate for every EUW game in 3 months, assuming 100 million games (which
could be half or double):

| Stored | Size |
| --- | --- |
| Full matches, compressed | about 1 TB |
| Only champion, result, K/D/A, queue and date per player | 20–100 GB |
| Only totals per player, champion and queue | 5–10 GB |

Fetching is the bottleneck, not storage: that takes 3 to 4 weeks with a
production key and almost 4 years with a development key. So:

- **For builds and matchups, use a sample.** 50,000 games of one patch give
  about 3,000 per champion on average, fewer for unpopular ones. A development
  key fetches that in about a day. Only the totals are kept: a few MB.
- **For season win rates, store only players who were looked up**, on the
  proxy, and add their new games each time.
- Stored matches are personal data of EU players, so GDPR applies: keep little
  and delete old data.

## New Dawn

League's big update, which is coming in 2027. What was known on 2027-01-01:

- **The API:** Riot will say what changes
  [after the full reveal](https://developer.riotgames.com/devrel-update-december-2026.html),
  and has more to tell in January.
- **The client** gets rebuilt and becomes part of the game's own engine, and
  **runes** stay but get simpler. That is what
  [RiftDaily](https://riftdaily.com/lol-new-dawn/), a news site, writes about
  Riot's videos. What happens to saved rune pages isn't known.
- **The client's local API** isn't mentioned in either of them. Champ select and
  the rune pages depend on it.

So nothing new for runes or an overlay before the reveal. Update this part after
it.
