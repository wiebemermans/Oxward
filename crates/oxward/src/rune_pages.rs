//! The rune buttons of champ select: saving the client's selected page for a
//! champion, and putting the saved one, or one that League recommends, into the
//! client.
//!
//! The requests run in a task of their own, one at a time, so a slow client
//! never holds up the backend.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use oxward_lcu::LcuClient;
use oxward_lcu::perks::{self, Imported, NewPage, Page, Runes};
use oxward_ui::model::{Champion, RuneFailure, RuneList, RuneStatus};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::recommended::Recommended;
use crate::rune_book::RuneBook;

/// How long the client gets. Without a limit, one lost reply would keep the
/// buttons off for the rest of the run.
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct RunePages {
    book: RuneBook,
    job: Option<Job>,
    /// How the last click ended, for the champion with this id.
    last: Option<(i64, RuneStatus)>,
}

/// A click being carried out.
struct Job {
    champion: Champion,
    reply: JoinHandle<Reply>,
}

enum Reply {
    Selected(Result<Page>),
    Imported(Result<Imported>),
}

impl RunePages {
    /// `path` is the file with the saved pages.
    pub fn load(path: Option<PathBuf>) -> Self {
        Self {
            book: RuneBook::load(path),
            job: None,
            last: None,
        }
    }

    /// Saves the page that is selected in the client for `champion`. Ignored
    /// while an earlier click is being carried out.
    ///
    /// Needs a running tokio runtime, as do the imports.
    pub fn save_current(&mut self, client: &LcuClient, champion: Champion) {
        let client = client.clone();
        self.start(champion, async move {
            Reply::Selected(in_time(perks::current(&client)).await)
        });
    }

    /// Puts the page saved for `champion` into the client, selected. Ignored
    /// without one, and while an earlier click is being carried out.
    pub fn import_saved(&mut self, client: &LcuClient, champion: Champion) {
        if let Some(runes) = self.book.get(champion.id) {
            self.import(client, champion, runes);
        }
    }

    /// Puts a page with these runes for `champion` into the client, selected.
    /// Ignored while an earlier click is being carried out.
    pub fn import(&mut self, client: &LcuClient, champion: Champion, runes: Runes) {
        let page = NewPage::new(&champion.name, runes);
        let client = client.clone();
        self.start(champion, async move {
            Reply::Imported(in_time(perks::import(&client, &page)).await)
        });
    }

    fn start(&mut self, champion: Champion, work: impl Future<Output = Reply> + Send + 'static) {
        if self.job.is_none() {
            self.last = None;
            self.job = Some(Job {
                champion,
                reply: tokio::spawn(work),
            });
        }
    }

    /// Returns when a click has been carried out. Waits forever when there is
    /// none, so it can sit in a `select!`; dropping it there loses nothing.
    pub async fn finished(&mut self) {
        let Some(job) = &mut self.job else {
            return std::future::pending().await;
        };
        let reply = (&mut job.reply).await;
        let Some(Job { champion, .. }) = self.job.take() else {
            return;
        };
        let status = match reply {
            Ok(Reply::Selected(page)) => self.selected(&champion, page),
            Ok(Reply::Imported(result)) => imported(result),
            // The task panicked, which ends a release build anyway.
            Err(e) => {
                warn!("the rune task failed: {e}");
                RuneStatus::Idle
            }
        };
        self.last = Some((champion.id, status));
    }

    /// Saves the page the client says is selected.
    fn selected(&mut self, champion: &Champion, page: Result<Page>) -> RuneStatus {
        let page = match page {
            Ok(page) => page,
            Err(e) => {
                warn!("could not read the selected rune page: {e:#}");
                return RuneStatus::Failed(RuneFailure::NotRead);
            }
        };
        let Some(runes) = page.runes() else {
            return RuneStatus::Failed(RuneFailure::Unfinished);
        };
        match self.book.save(champion, &runes) {
            Ok(true) => {
                info!("Saved a rune page for {}.", champion.name);
                RuneStatus::Saved
            }
            Ok(false) => RuneStatus::AlreadySaved,
            Err(e) => {
                warn!("could not save the runes: {e:#}");
                RuneStatus::Failed(RuneFailure::NotSaved)
            }
        }
    }

    /// What to show for the champion the player has now, with the pages that
    /// are `recommended` for it. `None` for no champion. How a click ended is
    /// only shown until the player has another one.
    pub fn list(
        &mut self,
        champion: Option<Champion>,
        recommended: &Recommended,
    ) -> Option<RuneList> {
        let shown = champion.as_ref().map(|c| c.id);
        self.last = self.last.take().filter(|(id, _)| Some(*id) == shown);
        let champion = champion?;
        let status = match &self.last {
            _ if self.job.is_some() => RuneStatus::Busy,
            Some((_, status)) => *status,
            None => RuneStatus::Idle,
        };
        let saved = self.book.get(champion.id);
        let (recommended, own) = recommended.with_own(saved.as_ref());
        Some(RuneList {
            champion,
            recommended,
            own,
            status,
        })
    }
}

fn imported(result: Result<Imported>) -> RuneStatus {
    match result {
        Ok(Imported::Created | Imported::Replaced) => {
            info!("Put a rune page into the client.");
            RuneStatus::Imported
        }
        Ok(Imported::NoRoom) => RuneStatus::Failed(RuneFailure::NoRoom),
        Err(e) => {
            warn!("could not import the rune page: {e:#}");
            RuneStatus::Failed(RuneFailure::NotImported)
        }
    }
}

/// The client's answer, or an error when it takes too long.
pub(crate) async fn in_time<T>(request: impl Future<Output = oxward_lcu::Result<T>>) -> Result<T> {
    let reply = tokio::time::timeout(TIMEOUT, request).await;
    Ok(reply.context("the client didn't answer in time")??)
}

#[cfg(test)]
mod tests {
    use oxward_lcu::Credentials;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use oxward_ui::model::OwnPage;

    use super::*;
    use crate::rune_book::FILE_NAME;

    const PAGES: &str = "/lol-perks/v1/pages";
    const CURRENT: &str = "/lol-perks/v1/currentpage";
    const INVENTORY: &str = "/lol-perks/v1/inventory";

    async fn answer(server: &MockServer, verb: &str, at: &str, reply: ResponseTemplate) {
        Mock::given(method(verb))
            .and(path(at))
            .respond_with(reply)
            .mount(server)
            .await;
    }

    fn ok(body: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(body)
    }

    fn selected() -> ResponseTemplate {
        ok(json!({
            "id": 1, "name": "Mine",
            "primaryStyleId": 8100, "subStyleId": 8000, "selectedPerkIds": [1, 2, 3],
        }))
    }

    fn client_for(server: &MockServer) -> LcuClient {
        let port = server.address().port();
        let lockfile = format!("LeagueClient:1:{port}:pw:http");
        LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap()
    }

    fn ahri() -> Champion {
        Champion {
            id: 103,
            name: "Ahri".into(),
        }
    }

    fn jinx() -> Champion {
        Champion {
            id: 222,
            name: "Jinx".into(),
        }
    }

    /// Whether there is a page saved for the champion, and how the last click
    /// ended.
    fn line(pages: &mut RunePages, champion: Champion) -> (bool, RuneStatus) {
        let list = pages.list(Some(champion), &Recommended::default()).unwrap();
        (list.own != OwnPage::Missing, list.status)
    }

    async fn finish(pages: &mut RunePages) {
        tokio::time::timeout(Duration::from_secs(5), pages.finished())
            .await
            .expect("the click is carried out");
    }

    #[tokio::test]
    async fn saves_the_selected_page_and_puts_it_back() {
        let server = MockServer::start().await;
        answer(&server, "GET", CURRENT, selected()).await;
        answer(&server, "GET", PAGES, ok(json!([]))).await;
        let room = json!({"canAddCustomPage": true});
        answer(&server, "GET", INVENTORY, ok(room)).await;
        answer(&server, "POST", PAGES, ok(json!({}))).await;
        let client = client_for(&server);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        let mut pages = RunePages::load(Some(file.clone()));
        assert_eq!(pages.list(None, &Recommended::default()), None);
        assert_eq!(line(&mut pages, ahri()), (false, RuneStatus::Idle));

        pages.save_current(&client, ahri());
        assert_eq!(line(&mut pages, ahri()), (false, RuneStatus::Busy));
        finish(&mut pages).await;
        assert_eq!(line(&mut pages, ahri()), (true, RuneStatus::Saved));
        // Another champion has none, and what was said about Ahri is over.
        assert_eq!(line(&mut pages, jinx()), (false, RuneStatus::Idle));
        assert_eq!(line(&mut pages, ahri()), (true, RuneStatus::Idle));

        // Also after a restart.
        let mut pages = RunePages::load(Some(file));
        pages.import_saved(&client, ahri());
        finish(&mut pages).await;
        assert_eq!(line(&mut pages, ahri()), (true, RuneStatus::Imported));
        let requests = server.received_requests().await.unwrap();
        let posted: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert_eq!(
            posted,
            json!({
                "name": "Oxward: Ahri", "primaryStyleId": 8100, "subStyleId": 8000,
                "selectedPerkIds": [1, 2, 3], "current": true,
            })
        );
    }

    #[tokio::test]
    async fn the_same_page_is_not_saved_twice() {
        let server = MockServer::start().await;
        answer(&server, "GET", CURRENT, selected()).await;
        let client = client_for(&server);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        let mut pages = RunePages::load(Some(file.clone()));
        pages.save_current(&client, ahri());
        finish(&mut pages).await;
        assert_eq!(line(&mut pages, ahri()), (true, RuneStatus::Saved));
        // Would be gone if the file was written again.
        let text = std::fs::read_to_string(&file).unwrap() + "# a note\n";
        std::fs::write(&file, &text).unwrap();

        pages.save_current(&client, ahri());
        finish(&mut pages).await;
        assert_eq!(line(&mut pages, ahri()), (true, RuneStatus::AlreadySaved));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

        // It is a new page for another champion.
        pages.save_current(&client, jinx());
        finish(&mut pages).await;
        assert_eq!(line(&mut pages, jinx()), (true, RuneStatus::Saved));
    }

    #[tokio::test]
    async fn one_click_at_a_time_and_no_import_without_a_saved_page() {
        let server = MockServer::start().await;
        answer(&server, "GET", CURRENT, selected()).await;
        let client = client_for(&server);
        let dir = tempfile::tempdir().unwrap();
        let mut pages = RunePages::load(Some(dir.path().join(FILE_NAME)));

        pages.import_saved(&client, ahri());
        assert_eq!(line(&mut pages, ahri()), (false, RuneStatus::Idle));

        pages.save_current(&client, ahri());
        pages.save_current(&client, jinx());
        finish(&mut pages).await;
        assert_eq!(line(&mut pages, jinx()), (false, RuneStatus::Idle));
        assert!(line(&mut pages, ahri()).0);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// Clicks "save" with this reply from the client.
    async fn saving(reply: ResponseTemplate, file: Option<PathBuf>) -> (bool, RuneStatus) {
        let server = MockServer::start().await;
        answer(&server, "GET", CURRENT, reply).await;
        let mut pages = RunePages::load(file);
        pages.save_current(&client_for(&server), ahri());
        finish(&mut pages).await;
        line(&mut pages, ahri())
    }

    #[tokio::test]
    async fn says_why_a_page_was_not_saved() {
        let failed = |why| (false, RuneStatus::Failed(why));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        assert_eq!(
            saving(ResponseTemplate::new(404), Some(file.clone())).await,
            failed(RuneFailure::NotRead)
        );
        assert_eq!(
            saving(ok(json!({"id": 1})), Some(file.clone())).await,
            failed(RuneFailure::Unfinished)
        );
        std::fs::write(&file, "not toml").unwrap();
        assert_eq!(
            saving(selected(), Some(file)).await,
            failed(RuneFailure::NotSaved)
        );
        assert_eq!(
            saving(selected(), None).await,
            failed(RuneFailure::NotSaved)
        );
    }

    #[tokio::test]
    async fn says_why_a_page_was_not_imported() {
        for (room, post, why) in [
            (false, 200, RuneFailure::NoRoom),
            (true, 400, RuneFailure::NotImported),
        ] {
            let server = MockServer::start().await;
            answer(&server, "GET", CURRENT, selected()).await;
            answer(&server, "GET", PAGES, ok(json!([]))).await;
            let inventory = json!({"canAddCustomPage": room});
            answer(&server, "GET", INVENTORY, ok(inventory)).await;
            answer(&server, "POST", PAGES, ResponseTemplate::new(post)).await;
            let client = client_for(&server);
            let dir = tempfile::tempdir().unwrap();
            let mut pages = RunePages::load(Some(dir.path().join(FILE_NAME)));
            pages.save_current(&client, ahri());
            finish(&mut pages).await;

            pages.import_saved(&client, ahri());
            finish(&mut pages).await;
            // The saved page is still there to try again with.
            assert_eq!(line(&mut pages, ahri()), (true, RuneStatus::Failed(why)));
        }
    }
}
