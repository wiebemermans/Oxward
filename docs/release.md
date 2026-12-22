# Going public, and making money

Checked on 2026-12-22 against Riot's
[general policies](https://developer.riotgames.com/policies/general) and
[League docs](https://developer.riotgames.com/docs/lol). Riot is refreshing its
policy pages, so check again before a release.

## What needs a key or a server

| Feature | Own use | Public release |
| --- | --- | --- |
| Champ select, live panel, overlay, rune and item set import | nothing | nothing, it is all local |
| Rank, mastery, form, win rate over 15 games | development or personal key | production key and a proxy |
| Builds and matchups | a script that samples matches | the same script on a server |
| Season win rates for everyone | not feasible | production key and stored matches |

Keys, limits and storage are in [riot-api.md](riot-api.md). Riot doesn't
officially support third-party use of the League client's own API, which most
of Oxward is built on, so a client update can break things.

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
