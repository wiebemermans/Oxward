//! The rune pages League recommends for the champion you show in champ select.
//!
//! The client has them per champion, role and map, so it is asked again each
//! time one of those changes. The request runs in a task of its own, so a slow
//! client never holds up the backend.

use anyhow::Result;
use oxward_lcu::perks::{self, Runes, Style};
use oxward_lcu::{Credentials, LcuClient};
use oxward_ui::model::{Champion, Position, RecommendedPage, RuneTree};
use tokio::task::JoinHandle;
use tracing::warn;

use crate::rune_pages::in_time;
use crate::state::position_from_client;
use crate::suggest::suggest;

/// What to ask the client for the pages of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub champion: Champion,
    /// Your role as champ select names it: `utility`, or empty without roles.
    pub role: String,
    pub map: i64,
}

#[derive(Default)]
pub struct Recommended {
    /// What the pages are for, or will be, and which client was asked.
    asked: Option<(Credentials, Ask)>,
    job: Option<JoinHandle<Result<Reply>>>,
    pages: Vec<(RecommendedPage, Runes)>,
    /// How many pages there have been, which is the id of the next one.
    count: u64,
}

struct Reply {
    pages: Vec<perks::RecommendedPage>,
    /// For the names of the trees, which aren't on the pages.
    styles: Vec<Style>,
}

impl Recommended {
    /// Asks `client` for these pages, which drops those of the last `ask`.
    /// Repeating the same request is free. Says whether an answer is on its
    /// way that wasn't before.
    ///
    /// Needs a running tokio runtime.
    pub fn want(&mut self, client: Option<&LcuClient>, ask: Option<Ask>) -> bool {
        let wanted = client.zip(ask);
        // The same credentials are the same client.
        let asked = wanted
            .as_ref()
            .map(|(client, ask)| (client.credentials().clone(), ask.clone()));
        if self.asked == asked {
            return false;
        }
        self.asked = asked;
        self.pages.clear();
        if let Some(job) = self.job.take() {
            job.abort();
        }
        self.job = wanted.map(|(client, ask)| tokio::spawn(fetch(client.clone(), ask)));
        self.job.is_some()
    }

    /// Returns when the client has answered. Waits forever when nothing was
    /// asked, so it can sit in a `select!`; dropping it there loses nothing.
    pub async fn arrived(&mut self) {
        let Some(job) = &mut self.job else {
            return std::future::pending().await;
        };
        let reply = job.await;
        self.job = None;
        match reply {
            Ok(Ok(reply)) => self.read(&reply),
            // Not asked again until something changes: the next champion you
            // hover, for one.
            Ok(Err(e)) => warn!("could not read the runes League recommends: {e:#}"),
            // The task panicked, which ends a release build anyway.
            Err(e) => warn!("the task for the recommended runes failed: {e}"),
        }
    }

    fn read(&mut self, reply: &Reply) {
        let Some((_, ask)) = &self.asked else { return };
        let mine = position_from_client(&ask.role);
        let mut pages: Vec<_> = reply
            .pages
            .iter()
            .filter_map(|page| to_show(page, &reply.styles, &mine))
            .collect();
        // One reply can have pages for two roles. Yours go first, and a page
        // that is in there twice is the one for your role.
        pages.sort_by_key(|(page, _)| page.role.is_some());
        for (mut page, runes) in pages {
            if self.pages.iter().all(|(_, known)| *known != runes) {
                page.id = self.count;
                self.count += 1;
                self.pages.push((page, runes));
            }
        }
        if let Some((id, why)) = suggest(self.pages.iter().map(|(page, _)| page), &mine) {
            for (page, _) in &mut self.pages {
                page.suggested = (page.id == id).then_some(why);
            }
        }
    }

    /// The pages to show; `None` while the client hasn't answered.
    pub fn shown(&self) -> Option<Vec<RecommendedPage>> {
        let pages = self.pages.iter().map(|(page, _)| page.clone());
        self.job.is_none().then(|| pages.collect())
    }

    /// What is on the page with this id, and for which champion. `None` when
    /// other pages took its place.
    pub fn get(&self, id: u64) -> Option<(Champion, Runes)> {
        let (_, ask) = self.asked.as_ref()?;
        let (_, runes) = self.pages.iter().find(|(page, _)| page.id == id)?;
        Some((ask.champion.clone(), runes.clone()))
    }
}

async fn fetch(client: LcuClient, ask: Ask) -> Result<Reply> {
    let (pages, styles) = in_time(async {
        tokio::try_join!(
            perks::recommended(&client, ask.champion.id, &ask.role, ask.map),
            perks::styles(&client),
        )
    })
    .await?;
    Ok(Reply { pages, styles })
}

/// The page for a player whose role is `mine`, without an id yet. `None` when
/// something is missing: the client wouldn't take such a page, or the player
/// couldn't see what it is.
fn to_show(
    page: &perks::RecommendedPage,
    styles: &[Style],
    mine: &Position,
) -> Option<(RecommendedPage, Runes)> {
    let runes = page.runes()?;
    let tree = |id: i64| {
        let style = styles.iter().find(|style| style.id == id)?;
        let of_tree = |perk: &&perks::Perk| !perk.is_shard() && perk.style_id == id;
        let runes: Vec<_> = page.perks.iter().filter(of_tree).collect();
        let named = !style.name.is_empty() && runes.iter().all(|rune| !rune.name.is_empty());
        (named && !runes.is_empty()).then(|| RuneTree {
            name: style.name.clone(),
            runes: runes.iter().map(|rune| rune.name.clone()).collect(),
        })
    };
    let role = position_from_client(&page.position);
    let shown = RecommendedPage {
        id: 0,
        role: (role != Position::None && role != *mine).then_some(role),
        suggested: None,
        main: tree(page.primary_perk_style_id)?,
        second: tree(page.secondary_perk_style_id)?,
        shards: page
            .perks
            .iter()
            .filter(|perk| perk.is_shard())
            .map(|perk| perk.name.clone())
            .collect(),
    };
    Some((shown, runes))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const STYLES: &str = "/lol-perks/v1/styles";

    fn recommended_path(champion: i64, role: &str) -> String {
        format!("/lol-perks/v1/recommended-pages/champion/{champion}/position/{role}/map/11")
    }

    async fn answer(server: &MockServer, at: &str, reply: ResponseTemplate) {
        Mock::given(path(at))
            .respond_with(reply)
            .mount(server)
            .await;
    }

    fn ok(body: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(body)
    }

    /// A fake client that knows a few trees, one of them without a name.
    async fn server() -> MockServer {
        let server = MockServer::start().await;
        let styles = json!([
            {"id": 8100, "name": "Domination"}, {"id": 8200, "name": "Sorcery"},
            {"id": 8300, "name": "Inspiration"}, {"id": 8400, "name": null},
        ]);
        answer(&server, STYLES, ok(styles)).await;
        server
    }

    fn client_for(server: &MockServer, password: &str) -> LcuClient {
        let port = server.address().port();
        let lockfile = format!("LeagueClient:1:{port}:{password}:http");
        LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap()
    }

    fn ask(champion: i64, role: &str) -> Ask {
        Ask {
            champion: Champion {
                id: champion,
                name: format!("Champion {champion}"),
            },
            role: role.to_owned(),
            map: 11,
        }
    }

    /// A page for `role` with the keystone `keystone`, in the client's shape.
    fn page(role: &str, keystone: i64) -> Value {
        let perk = |id: i64, style: i64, slot: &str| json!({"id": id, "name": format!("Rune {id}"), "styleId": style, "slotType": slot});
        json!({
            "position": role, "primaryPerkStyleId": 8100, "secondaryPerkStyleId": 8200,
            "perks": [
                perk(keystone, 8100, "kKeyStone"),
                perk(2, 8100, "kMixedRegularSplashable"),
                perk(3, 8200, "kMixedRegularSplashable"),
                // A shard can carry the id of any tree.
                perk(4, 8200, "kStatMod"),
            ],
        })
    }

    async fn arrive(recommended: &mut Recommended) {
        tokio::time::timeout(Duration::from_secs(5), recommended.arrived())
            .await
            .expect("the client's answer");
    }

    /// The pages for champion 1 and this role, when the client has `pages`.
    async fn read(role: &str, pages: Value) -> Recommended {
        let server = server().await;
        let at = recommended_path(1, &role.to_ascii_uppercase());
        answer(&server, &at, ok(pages)).await;
        let mut recommended = Recommended::default();
        recommended.want(Some(&client_for(&server, "pw")), Some(ask(1, role)));
        arrive(&mut recommended).await;
        recommended
    }

    /// The keystone and the role of each page on screen.
    fn shown(recommended: &Recommended) -> Vec<(String, Option<Position>)> {
        let pages = recommended.shown().expect("an answer");
        pages
            .into_iter()
            .map(|page| (page.main.runes[0].clone(), page.role))
            .collect()
    }

    #[tokio::test]
    async fn a_page_has_its_runes_per_tree_and_can_be_imported() {
        let recommended = read("utility", json!([page("UTILITY", 1)])).await;

        let pages = recommended.shown().unwrap();
        let tree = |name: &str, runes: &[&str]| RuneTree {
            name: name.to_owned(),
            runes: runes.iter().map(|&rune| rune.to_owned()).collect(),
        };
        assert_eq!(
            pages,
            [RecommendedPage {
                id: pages[0].id,
                role: None,
                suggested: None,
                main: tree("Domination", &["Rune 1", "Rune 2"]),
                second: tree("Sorcery", &["Rune 3"]),
                shards: vec!["Rune 4".to_owned()],
            }]
        );
        let runes = Runes::new(8100, 8200, vec![1, 2, 3, 4]).unwrap();
        assert_eq!(
            recommended.get(pages[0].id),
            Some((ask(1, "").champion, runes))
        );
        assert_eq!(recommended.get(pages[0].id + 1), None);
    }

    #[tokio::test]
    async fn a_page_for_another_role_says_so_and_comes_last() {
        let pages = json!([page("TOP", 1), page("JUNGLE", 5), page("TOP", 5)]);
        let recommended = read("jungle", pages).await;
        // The page that is there twice is the one for your role.
        assert_eq!(
            shown(&recommended),
            [
                ("Rune 5".to_owned(), None),
                ("Rune 1".to_owned(), Some(Position::Top)),
            ]
        );
    }

    #[tokio::test]
    async fn one_page_is_suggested_when_most_have_its_keystone() {
        let other = |role: &str| {
            let mut page = page(role, 5);
            // Another rune than the two pages have in common.
            page["perks"][1]["id"] = json!(6);
            page["perks"][1]["name"] = json!("Rune 6");
            page
        };
        let suggested = |recommended: &Recommended| -> Vec<Option<(usize, usize)>> {
            let pages = recommended.shown().unwrap().into_iter();
            pages
                .map(|page| page.suggested.map(|why| (why.pages, why.of)))
                .collect()
        };
        let pages = json!([page("TOP", 1), page("TOP", 5), other("TOP")]);
        let recommended = read("top", pages).await;
        // Of the two with keystone 5, the one that is most like the first.
        assert_eq!(suggested(&recommended), [None, Some((2, 3)), None]);

        let pages = json!([page("TOP", 1), page("TOP", 5)]);
        assert_eq!(suggested(&read("top", pages).await), [None, None]);
    }

    #[tokio::test]
    async fn without_a_role_every_page_names_its_own() {
        let server = server().await;
        let pages = json!([page("MIDDLE", 1), page("NONE", 5)]);
        answer(&server, &recommended_path(1, "NONE"), ok(pages)).await;
        let mut recommended = Recommended::default();
        recommended.want(Some(&client_for(&server, "pw")), Some(ask(1, "")));
        arrive(&mut recommended).await;
        // `NONE` is what the pages for ARAM say.
        assert_eq!(
            shown(&recommended),
            [
                ("Rune 5".to_owned(), None),
                ("Rune 1".to_owned(), Some(Position::Middle)),
            ]
        );
    }

    #[tokio::test]
    async fn pages_with_something_missing_and_doubles_are_left_out() {
        let with = |change: fn(&mut Value)| {
            let mut page = page("TOP", 1);
            change(&mut page);
            page
        };
        // The rune of the second tree belongs to this one instead.
        fn second_tree(page: &mut Value, id: i64) {
            page["secondaryPerkStyleId"] = json!(id);
            page["perks"][2]["styleId"] = json!(id);
        }
        let pages = json!([
            with(|page| page["perks"] = json!([])),
            with(|page| page["perks"][1]["id"] = json!(0)),
            with(|page| page["perks"][0]["name"] = json!(null)),
            // No tree, one without a name, one the client doesn't know, and one
            // the page has no runes of.
            with(|page| second_tree(page, 0)),
            with(|page| second_tree(page, 8400)),
            with(|page| second_tree(page, 8500)),
            with(|page| page["secondaryPerkStyleId"] = json!(8300)),
            page("TOP", 5),
            page("TOP", 5),
        ]);
        let recommended = read("top", pages).await;
        assert_eq!(shown(&recommended), [("Rune 5".to_owned(), None)]);
    }

    #[tokio::test]
    async fn the_client_is_asked_once_until_something_changes() {
        let server = server().await;
        for (champion, role) in [(1, "TOP"), (2, "TOP"), (2, "UTILITY")] {
            let at = recommended_path(champion, role);
            answer(&server, &at, ok(json!([page(role, 1)]))).await;
        }
        let client = client_for(&server, "pw");
        let mut recommended = Recommended::default();
        // Nothing to show is not the same as no answer yet.
        assert_eq!(recommended.shown(), Some(vec![]));

        let mut ids = Vec::new();
        let asks = [ask(1, "top"), ask(2, "top"), ask(2, "utility")];
        for ask in asks {
            assert!(recommended.want(Some(&client), Some(ask.clone())));
            assert_eq!(recommended.shown(), None);
            assert!(!recommended.want(Some(&client), Some(ask.clone())));
            arrive(&mut recommended).await;
            assert!(!recommended.want(Some(&client), Some(ask)));
            ids.push(recommended.shown().unwrap()[0].id);
        }
        // The pages look the same, but an old button doesn't work any more.
        assert_eq!(ids, [0, 1, 2]);
        assert_eq!(recommended.get(ids[1]), None);
        assert!(recommended.get(ids[2]).is_some());
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 6, "{requests:?}");

        // A client that restarted has to be asked again.
        recommended.want(Some(&client_for(&server, "new")), Some(ask(2, "utility")));
        assert_eq!(recommended.shown(), None);
        // Champ select ended, or the client closed.
        assert!(!recommended.want(Some(&client), None));
        assert_eq!(recommended.shown(), Some(vec![]));
        recommended.want(None, Some(ask(2, "utility")));
        assert_eq!(recommended.shown(), Some(vec![]));
        let wait = Duration::from_millis(50);
        assert!(
            tokio::time::timeout(wait, recommended.arrived())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn an_answer_for_the_last_champion_never_shows_for_the_next() {
        let server = server().await;
        let slow = ok(json!([page("TOP", 1)])).set_delay(Duration::from_millis(150));
        answer(&server, &recommended_path(1, "TOP"), slow).await;
        answer(
            &server,
            &recommended_path(2, "TOP"),
            ok(json!([page("TOP", 5)])),
        )
        .await;
        let client = client_for(&server, "pw");
        let mut recommended = Recommended::default();

        recommended.want(Some(&client), Some(ask(1, "top")));
        tokio::time::sleep(Duration::from_millis(30)).await;
        recommended.want(Some(&client), Some(ask(2, "top")));
        arrive(&mut recommended).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(shown(&recommended), [("Rune 5".to_owned(), None)]);
        let id = recommended.shown().unwrap()[0].id;
        assert_eq!(recommended.get(id).unwrap().0.id, 2);
    }

    #[tokio::test]
    async fn without_an_answer_there_are_no_pages() {
        let at = recommended_path(1, "TOP");
        for (pages, styles) in [(500, 200), (200, 500)] {
            let server = MockServer::start().await;
            let reply = ResponseTemplate::new(pages).set_body_json(json!([page("TOP", 1)]));
            answer(&server, &at, reply).await;
            let reply = ResponseTemplate::new(styles).set_body_json(json!([]));
            answer(&server, STYLES, reply).await;
            let mut recommended = Recommended::default();
            recommended.want(Some(&client_for(&server, "pw")), Some(ask(1, "top")));
            arrive(&mut recommended).await;
            assert_eq!(recommended.shown(), Some(vec![]));
        }
    }
}
