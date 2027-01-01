# Going public, and making money

Checked on 2026-12-22 against Riot's
[general policies](https://developer.riotgames.com/policies/general) and
[League docs](https://developer.riotgames.com/docs/lol). Riot is refreshing its
policy pages, so check again before a release.

## What needs a key or a server

| Feature | Own use | Public release |
| --- | --- | --- |
| Champ select, live panel, overlay, rune and item set import | nothing | nothing, it is all local |
| Post-game view, and an overview of [the games Oxward saved](riot-api.md#your-own-games) | nothing | nothing, it is all local |
| An overview that goes back further | development or personal key | production key and a proxy |
| Rank and mastery, and in champ select form and win rate (over 15 games) | development or personal key | production key and a proxy |
| Builds and matchups | a script that samples matches | the same script on a server |
| Season win rates for everyone | not feasible | production key and stored matches |

Keys, limits and storage are in [riot-api.md](riot-api.md). Riot doesn't
officially support third-party use of the League client's own API, which most
of Oxward is built on, so a client update can break things.

## What to ask Riot first

**Item value.** The live panel adds up the shop price of the items on the
scoreboard, per player and per team, and shows how far your team is ahead. Riot
left gold out of the game's API on purpose, and wrote in 2021 that it might ask
apps to remove such features if they give a competitive advantage
([#387](https://github.com/RiotGames/developer-relations/issues/387)). Other
companion apps show it, but that is no approval. Ask when registering the app.
The lead is the most likely to have to go: it is only `Game::item_lead`.

**Recent results and champion win rates.** We asked Riot about those of visible
allies when applying for the personal key ([riot-api.md](riot-api.md#keys)).
Only champ select shows them. For enemies the live panel shows rank and mastery,
if the game shows their names.

**The suggested rune page.** Champ select marks one of the pages League recommends
as "Suggested", with the reason. Products "may highlight decisions that are
important and give multiple choices", but "apps that dictate player decisions"
aren't approved ([League docs](https://developer.riotgames.com/docs/lol), read on
2027-01-01). So the other pages stay next to it, nothing is imported without a
click, and no page is called the best. Mention it when registering the app.

**An overlay.** The only kind among Riot's approved use cases shows static data
from before the game ([League docs](https://developer.riotgames.com/docs/lol),
read on 2027-01-01). They don't say whether one may show live numbers, so ask
before it does, above all about the item lead.

## Riot's rules on money

- The product must be registered, with the status Approved or Acknowledged,
  **before** it earns anything.
- There must be a free tier.
- Accepted: subscriptions, donations and crowdfunding.
- Paid content must be "transformative": it has to add something new, such as
  new insights.
- Prices must not be unfair, and Riot decides what is.
- No ads inside the game or the client, and no betting.

## Options without ads or a paid app

1. **Donations** (GitHub Sponsors, Ko-fi). Least work, fits an open-source app,
   and usually brings in little. Enough to aim for paying the server.
2. **Optional supporter subscription.** Everything that works today stays free.
   Supporters pay for what costs server money, such as season-long statistics,
   more history or sync between PCs.
3. **Indirectly:** a portfolio project for jobs and freelance work.

Start with donations after approval, and think about a subscription only once
there are regular users and a server that costs money.
