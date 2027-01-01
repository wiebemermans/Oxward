//! Integration tests for the rune pages against a fake LCU. Deleting the
//! wrong page can't be undone, so every test compares the complete list of
//! requests: that also shows what was not sent.

use oxward_lcu::perks::{self, Imported, NewPage, Page, RecommendedPage, Runes};
use oxward_lcu::{Credentials, Error, LcuClient};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PAGES: &str = "/lol-perks/v1/pages";
const CURRENT: &str = "/lol-perks/v1/currentpage";
const INVENTORY: &str = "/lol-perks/v1/inventory";

fn client_for(server: &MockServer) -> LcuClient {
    let port = server.address().port();
    let credentials = Credentials::parse(&format!("LeagueClient:1:{port}:pw:http")).unwrap();
    LcuClient::new(credentials).unwrap()
}

fn page(id: i64, name: &str) -> Value {
    json!({"id": id, "name": name, "isEditable": true, "isDeletable": true})
}

fn runes() -> Runes {
    Runes::new(8000, 8100, vec![1, 2, 3]).unwrap()
}

fn new_page() -> NewPage {
    NewPage::new("test", runes())
}

fn delete_path(id: i64) -> String {
    format!("{PAGES}/{id}")
}

async fn reply(server: &MockServer, verb: &str, at: &str, response: ResponseTemplate) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(response)
        .mount(server)
        .await;
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

/// A fake client with these pages, that accepts every change.
async fn server_with(pages: Value, inventory: Value) -> MockServer {
    let server = MockServer::start().await;
    reply(&server, "GET", PAGES, ok(pages.clone())).await;
    reply(&server, "GET", INVENTORY, ok(inventory)).await;
    reply(&server, "POST", PAGES, ok(json!({"id": 99}))).await;
    for id in pages
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_i64())
    {
        reply(
            &server,
            "DELETE",
            &delete_path(id),
            ResponseTemplate::new(204),
        )
        .await;
    }
    server
}

fn room() -> Value {
    json!({"canAddCustomPage": true, "ownedPageCount": 5})
}

/// Every request the server got, in order, as method and path.
async fn requests(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect()
}

async fn assert_requests(server: &MockServer, expected: &[(&str, &str)]) {
    let expected: Vec<String> = expected
        .iter()
        .map(|(verb, at)| format!("{verb} {at}"))
        .collect();
    assert_eq!(requests(server).await, expected);
}

/// The body of the last `POST`.
async fn posted(server: &MockServer) -> Value {
    let requests = server.received_requests().await.unwrap();
    let post = requests.iter().rfind(|r| r.method.as_str() == "POST");
    serde_json::from_slice(&post.unwrap().body).unwrap()
}

fn expected_body() -> Value {
    json!({
        "name": "Oxward: test",
        "primaryStyleId": 8000,
        "subStyleId": 8100,
        "selectedPerkIds": [1, 2, 3],
        "current": true,
    })
}

async fn assert_created(pages: Value) {
    let server = server_with(pages, room()).await;

    let imported = perks::import(&client_for(&server), &new_page()).await;

    assert_eq!(imported.unwrap(), Imported::Created);
    assert_requests(
        &server,
        &[("GET", PAGES), ("GET", INVENTORY), ("POST", PAGES)],
    )
    .await;
    assert_eq!(posted(&server).await, expected_body());
}

#[tokio::test]
async fn a_page_is_created_when_there_are_none() {
    assert_created(json!([])).await;
}

#[tokio::test]
async fn our_own_page_is_replaced_without_asking_for_room() {
    let pages = json!([page(1, "Mine"), page(2, "Oxward: old")]);
    // No room for one more, which replacing doesn't need.
    let server = server_with(pages, json!({"canAddCustomPage": false})).await;

    let imported = perks::import(&client_for(&server), &new_page()).await;

    assert_eq!(imported.unwrap(), Imported::Replaced);
    let delete = delete_path(2);
    assert_requests(
        &server,
        &[("GET", PAGES), ("DELETE", &delete), ("POST", PAGES)],
    )
    .await;
    assert_eq!(posted(&server).await, expected_body());
}

#[tokio::test]
async fn several_pages_of_ours_are_all_replaced_by_one() {
    let pages = json!([page(2, "Oxward: a"), page(3, "Mine"), page(4, "Oxward: b")]);
    let server = server_with(pages, room()).await;

    let imported = perks::import(&client_for(&server), &new_page()).await;

    assert_eq!(imported.unwrap(), Imported::Replaced);
    let (first, second) = (delete_path(2), delete_path(4));
    assert_requests(
        &server,
        &[
            ("GET", PAGES),
            ("DELETE", &first),
            ("DELETE", &second),
            ("POST", PAGES),
        ],
    )
    .await;
}

#[tokio::test]
async fn nothing_is_made_without_room() {
    for inventory in [
        json!({"canAddCustomPage": false}),
        json!({"canAddCustomPage": null}),
        json!({"ownedPageCount": 2}),
        json!({}),
    ] {
        let server = server_with(json!([page(1, "Mine")]), inventory).await;

        let imported = perks::import(&client_for(&server), &new_page()).await;

        assert_eq!(imported.unwrap(), Imported::NoRoom);
        assert_requests(&server, &[("GET", PAGES), ("GET", INVENTORY)]).await;
    }
}

#[tokio::test]
async fn a_page_of_the_player_is_never_deleted_or_changed() {
    let pages = json!([
        page(1, "Mine"),
        // A preset of the client.
        {"id": 2, "name": "Precision", "isEditable": false, "isDeletable": false},
        page(3, "Oxward"),
        page(4, "Oxward test"),
        page(5, "oxward: x"),
        page(6, " Oxward: x"),
        page(7, "Oxward:x"),
        {"id": 8, "name": "Oxward: locked", "isDeletable": false},
    ]);
    let server = server_with(pages.clone(), room()).await;
    let client = client_for(&server);

    assert_eq!(perks::remove_own(&client).await.unwrap(), 0);
    let imported = perks::import(&client, &new_page()).await;

    assert_eq!(imported.unwrap(), Imported::Created);
    assert_requests(
        &server,
        &[
            ("GET", PAGES),
            ("GET", PAGES),
            ("GET", INVENTORY),
            ("POST", PAGES),
        ],
    )
    .await;
}

/// `DELETE` on the list itself would remove every page the player has.
#[tokio::test]
async fn a_delete_always_names_one_of_our_pages_and_nothing_is_ever_put() {
    let pages = json!([
        page(1, "Mine"),
        page(2, "Oxward: old"),
        // Ours by name, but without an id there is nothing safe to delete.
        page(0, "Oxward: zero"),
        page(-1, "Oxward: negative"),
        {"name": "Oxward: no id", "isDeletable": true},
        {"id": null, "name": "Oxward: null id", "isDeletable": true},
    ]);
    let server = server_with(pages, room()).await;
    let client = client_for(&server);

    perks::import(&client, &new_page()).await.unwrap();
    assert_eq!(perks::remove_own(&client).await.unwrap(), 1);

    for request in requests(&server).await {
        assert!(!request.starts_with("PUT "), "{request}");
        if request.starts_with("DELETE ") {
            assert_eq!(request, format!("DELETE {PAGES}/2"));
        }
    }
    let delete = delete_path(2);
    assert_requests(
        &server,
        &[
            ("GET", PAGES),
            ("DELETE", &delete),
            ("POST", PAGES),
            ("GET", PAGES),
            ("DELETE", &delete),
        ],
    )
    .await;
}

#[tokio::test]
async fn unknown_missing_and_null_fields_are_fine_and_never_make_a_page_ours() {
    let pages = json!([
        {"id": 1, "name": "Oxward: full", "isEditable": true, "isDeletable": true,
         "unknown": {"nested": [1]}, "pageKeystone": null},
        {},
        {"id": null, "name": null, "isEditable": null, "isDeletable": null},
        {"id": 2, "name": "Oxward: no flags"},
        {"id": 3, "isDeletable": true},
    ]);
    let server = server_with(pages, room()).await;

    let pages = perks::pages(&client_for(&server)).await.unwrap();

    assert_eq!(pages.len(), 5);
    let ids: Vec<i64> = pages.iter().map(|p| p.id).collect();
    assert_eq!(ids, [1, 0, 0, 2, 3]);
    let own: Vec<bool> = pages.iter().map(Page::is_own).collect();
    assert_eq!(own, [true, false, false, false, false]);
    assert!(pages[0].is_editable && !pages[1].is_editable);
    assert_eq!(pages[0].name, "Oxward: full");
    assert_requests(&server, &[("GET", PAGES)]).await;
}

#[tokio::test]
async fn an_unexpected_reply_to_the_new_page_is_not_an_error() {
    for response in [
        ok(json!(["not", "a", "page"])),
        ok(json!("done")),
        ResponseTemplate::new(204),
    ] {
        let server = MockServer::start().await;
        reply(&server, "GET", PAGES, ok(json!([]))).await;
        reply(&server, "GET", INVENTORY, ok(room())).await;
        reply(&server, "POST", PAGES, response).await;

        let imported = perks::import(&client_for(&server), &new_page()).await;

        assert_eq!(imported.unwrap(), Imported::Created);
        assert_requests(
            &server,
            &[("GET", PAGES), ("GET", INVENTORY), ("POST", PAGES)],
        )
        .await;
    }
}

#[tokio::test]
async fn removing_deletes_only_our_own_pages() {
    for (pages, removed) in [
        (json!([]), vec![]),
        (json!([page(1, "Mine")]), vec![]),
        (
            json!([page(1, "Mine"), page(2, "Oxward: a"), page(3, "Oxward: b")]),
            vec![2, 3],
        ),
    ] {
        let server = server_with(pages, room()).await;

        let count = perks::remove_own(&client_for(&server)).await.unwrap();

        assert_eq!(count, removed.len());
        let mut expected = vec![format!("GET {PAGES}")];
        expected.extend(removed.iter().map(|id| format!("DELETE {PAGES}/{id}")));
        assert_eq!(requests(&server).await, expected);
    }
}

/// The names in these tests that no error or `Debug` output may show.
const SECRET: &str = "Zebra";

fn secret_pages(own: bool) -> Value {
    let mut pages = vec![page(1, SECRET)];
    if own {
        pages.push(page(2, "Oxward: Zebra"));
        pages.push(page(3, "Oxward: Zebra too"));
    }
    Value::Array(pages)
}

fn assert_hides_names(error: &Error) {
    for text in [format!("{error}"), format!("{error:?}")] {
        assert!(!text.contains(SECRET), "{text}");
    }
}

/// Runs an import in which `verb` on `at` fails; nothing may follow it.
async fn assert_stops_at(verb: &str, at: &str, own: bool, expected: &[(&str, &str)]) {
    let server = MockServer::start().await;
    // Mounted first, so it wins over the replies that succeed.
    reply(&server, verb, at, ResponseTemplate::new(403)).await;
    reply(&server, "GET", PAGES, ok(secret_pages(own))).await;
    reply(&server, "GET", INVENTORY, ok(room())).await;
    reply(&server, "POST", PAGES, ok(json!({}))).await;
    for id in [2, 3] {
        reply(
            &server,
            "DELETE",
            &delete_path(id),
            ResponseTemplate::new(204),
        )
        .await;
    }

    let error = perks::import(&client_for(&server), &new_page())
        .await
        .unwrap_err();

    assert!(
        matches!(&error, Error::Status { status, .. } if status.as_u16() == 403),
        "{error:?}"
    );
    assert_hides_names(&error);
    assert_requests(&server, expected).await;
}

#[tokio::test]
async fn a_refused_request_stops_the_import() {
    let (two, three) = (delete_path(2), delete_path(3));
    assert_stops_at("GET", PAGES, true, &[("GET", PAGES)]).await;
    assert_stops_at("DELETE", &two, true, &[("GET", PAGES), ("DELETE", &two)]).await;
    assert_stops_at(
        "DELETE",
        &three,
        true,
        &[("GET", PAGES), ("DELETE", &two), ("DELETE", &three)],
    )
    .await;
    assert_stops_at(
        "GET",
        INVENTORY,
        false,
        &[("GET", PAGES), ("GET", INVENTORY)],
    )
    .await;
    assert_stops_at(
        "POST",
        PAGES,
        false,
        &[("GET", PAGES), ("GET", INVENTORY), ("POST", PAGES)],
    )
    .await;
    assert_stops_at(
        "POST",
        PAGES,
        true,
        &[
            ("GET", PAGES),
            ("DELETE", &two),
            ("DELETE", &three),
            ("POST", PAGES),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_reply_that_cannot_be_read_stops_without_quoting_it() {
    let server = MockServer::start().await;
    let pages = json!([{"id": SECRET, "name": SECRET}]);
    reply(&server, "GET", PAGES, ok(pages)).await;

    let error = perks::import(&client_for(&server), &new_page())
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Json { .. }), "{error:?}");
    assert_hides_names(&error);
    assert_requests(&server, &[("GET", PAGES)]).await;
}

#[tokio::test]
async fn debug_output_leaves_the_names_out() {
    let server = server_with(secret_pages(true), room()).await;
    let pages = perks::pages(&client_for(&server)).await.unwrap();
    let new = NewPage::new(SECRET, runes());

    let text = format!("{pages:?} {new:?}");

    assert!(!text.contains(SECRET), "{text}");
    assert!(!text.contains(perks::OWN_PREFIX), "{text}");
    assert!(text.contains("is_deletable"), "{text}");
    assert_requests(&server, &[("GET", PAGES)]).await;
}

#[tokio::test]
async fn the_selected_page_gives_its_runes() {
    let selected = json!({
        "id": 7, "name": "Mine", "current": true, "isValid": true,
        "primaryStyleId": 8000, "subStyleId": 8100, "selectedPerkIds": [1, 2, 3],
    });
    let server = MockServer::start().await;
    reply(&server, "GET", CURRENT, ok(selected)).await;

    let page = perks::current(&client_for(&server)).await.unwrap();

    assert_eq!(page.runes(), Some(runes()));
    assert_requests(&server, &[("GET", CURRENT)]).await;
}

const RECOMMENDED: &str = "/lol-perks/v1/recommended-pages/champion/1/position";

/// A recommended page in the client's shape, with fields Oxward doesn't use.
fn recommended_page() -> Value {
    let perk = |id: i64, name: &str, style: i64, slot: &str| {
        json!({"id": id, "name": name, "styleId": style, "slotType": slot,
               "iconPath": "/x.png", "longDesc": "..."})
    };
    json!({
        "position": "UTILITY", "isDefaultPosition": false,
        "primaryPerkStyleId": 8000, "secondaryPerkStyleId": 8100,
        "keystone": perk(1, "First", 8000, "kKeyStone"),
        "perks": [
            perk(1, "First", 8000, "kKeyStone"),
            perk(2, "Second", 8100, "kMixedRegularSplashable"),
            perk(3, "Third", 8400, "kStatMod"),
        ],
        "recommendationId": "2026-11-30.1", "summonerSpellIds": [4, 14],
    })
}

/// League only knows roles in capitals. Anything else gets the pages of the
/// champion's main role, without an error.
#[tokio::test]
async fn recommended_pages_are_asked_for_with_the_role_in_capitals() {
    for (position, asked) in [
        ("top", "TOP"),
        ("jungle", "JUNGLE"),
        ("middle", "MIDDLE"),
        ("bottom", "BOTTOM"),
        ("utility", "UTILITY"),
        ("UTILITY", "UTILITY"),
        // No roles, as in ARAM, and one this version doesn't know.
        ("", "NONE"),
        ("none", "NONE"),
        ("../pages", "NONE"),
    ] {
        let server = MockServer::start().await;
        let at = format!("{RECOMMENDED}/{asked}/map/11");
        reply(&server, "GET", &at, ok(json!([recommended_page()]))).await;

        let pages = perks::recommended(&client_for(&server), 1, position, 11).await;

        assert_eq!(pages.unwrap().len(), 1, "{position:?}");
        assert_requests(&server, &[("GET", &at)]).await;
    }
}

#[tokio::test]
async fn a_recommended_page_gives_its_runes_in_order() {
    let server = MockServer::start().await;
    let at = format!("{RECOMMENDED}/UTILITY/map/11");
    reply(&server, "GET", &at, ok(json!([recommended_page()]))).await;

    let pages = perks::recommended(&client_for(&server), 1, "utility", 11).await;

    let page = &pages.unwrap()[0];
    assert_eq!(page.position, "UTILITY");
    assert_eq!(page.runes(), Some(runes()));
    let perks: Vec<_> = page
        .perks
        .iter()
        .map(|p| (p.name.as_str(), p.style_id, p.is_shard()))
        .collect();
    assert_eq!(
        perks,
        [
            ("First", 8000, false),
            ("Second", 8100, false),
            ("Third", 8400, true)
        ]
    );
}

#[test]
fn a_recommended_page_with_something_missing_has_no_runes() {
    for field in ["primaryPerkStyleId", "secondaryPerkStyleId", "perks"] {
        let mut page = recommended_page();
        page[field] = Value::Null;
        let page: RecommendedPage = serde_json::from_value(page).unwrap();
        assert_eq!(page.runes(), None, "{field}");
    }
    let mut page = recommended_page();
    page["perks"][1] = json!({"id": null, "name": null, "styleId": null, "slotType": null});
    let page: RecommendedPage = serde_json::from_value(page).unwrap();
    assert_eq!(page.runes(), None);
    assert_eq!(
        serde_json::from_value::<RecommendedPage>(json!({}))
            .unwrap()
            .runes(),
        None
    );
}

#[tokio::test]
async fn the_trees_have_a_name() {
    let server = MockServer::start().await;
    let trees = json!([
        {"id": 8100, "name": "Domination", "slots": [{"perks": [1]}], "idName": "domination"},
        {"id": null, "name": null},
        {},
    ]);
    reply(&server, "GET", "/lol-perks/v1/styles", ok(trees)).await;

    let styles = perks::styles(&client_for(&server)).await.unwrap();

    assert_eq!(
        (styles[0].id, styles[0].name.as_str()),
        (8100, "Domination")
    );
    assert_eq!(styles.len(), 3);
}

#[tokio::test]
async fn every_rune_and_shard_has_a_name() {
    let server = MockServer::start().await;
    let perks = json!([
        {"id": 8112, "name": "Electrocute", "styleId": 8100, "slotType": "kKeyStone",
         "tooltip": "...", "recommendationDescriptor": "Burst Damage"},
        {"id": 5008, "name": "Adaptive Force", "styleId": 8400, "slotType": "kStatMod"},
        {"id": null, "name": null, "styleId": null, "slotType": null},
    ]);
    reply(&server, "GET", "/lol-perks/v1/perks", ok(perks)).await;

    let perks = perks::perks(&client_for(&server)).await.unwrap();

    let read: Vec<_> = perks
        .iter()
        .map(|p| (p.id, p.name.as_str(), p.is_shard()))
        .collect();
    assert_eq!(
        read,
        [
            (8112, "Electrocute", false),
            (5008, "Adaptive Force", true),
            (0, "", false),
        ]
    );
}

#[test]
fn the_same_page_is_recognised_in_any_order() {
    let page = |main, second, perks: &[i64]| Runes::new(main, second, perks.to_vec()).unwrap();
    let saved = page(8000, 8100, &[1, 2, 3, 4, 5, 6, 8, 8, 9]);
    assert!(saved.same_as(&saved));
    // The second tree clicked the other way around.
    assert!(saved.same_as(&page(8000, 8100, &[1, 2, 3, 4, 6, 5, 8, 8, 9])));

    for other in [
        // Another rune, another number of the same shard, another tree.
        page(8000, 8100, &[1, 2, 3, 4, 5, 7, 8, 8, 9]),
        page(8000, 8100, &[1, 2, 3, 4, 5, 6, 8, 9, 9]),
        page(8000, 8200, &[1, 2, 3, 4, 5, 6, 8, 8, 9]),
        page(8100, 8000, &[1, 2, 3, 4, 5, 6, 8, 8, 9]),
        page(8000, 8100, &[1, 2, 3, 4, 5, 6, 8, 8]),
    ] {
        assert!(!saved.same_as(&other), "{other:?}");
        assert!(!other.same_as(&saved), "{other:?}");
    }
}

#[test]
fn a_page_that_is_not_finished_has_no_runes() {
    let full = json!({"primaryStyleId": 8000, "subStyleId": 8100, "selectedPerkIds": [1, 2, 3]});
    let with = |field: &str, value: Value| {
        let mut page = full.clone();
        page[field] = value;
        serde_json::from_value::<Page>(page).unwrap().runes()
    };
    // The client doesn't have to say that a page is valid.
    assert_eq!(with("isValid", Value::Null), Some(runes()));
    assert_eq!(with("isValid", json!(true)), Some(runes()));

    assert_eq!(with("isValid", json!(false)), None);
    for style in ["primaryStyleId", "subStyleId"] {
        assert_eq!(with(style, json!(0)), None, "{style}");
        assert_eq!(with(style, json!(-1)), None, "{style}");
        assert_eq!(with(style, Value::Null), None, "{style}");
    }
    for perks in [json!([]), json!([1, 0, 3]), json!([1, -1]), Value::Null] {
        assert_eq!(with("selectedPerkIds", perks.clone()), None, "{perks}");
    }
}
