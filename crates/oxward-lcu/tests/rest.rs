//! Integration tests for the REST client against a fake LCU (a local plain
//! HTTP server; the lockfile's `http` protocol points the client at it).

use std::collections::HashMap;

use oxward_lcu::items::{self, ITEMS_PATH};
use oxward_lcu::{Credentials, Error, LcuClient};
use serde::{Deserialize, Serialize};
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// `base64("riot:pw")`
const BASIC_AUTH: &str = "Basic cmlvdDpwdw==";

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Item {
    name: String,
    count: u32,
}

fn client_for(server: &MockServer) -> LcuClient {
    let port = server.address().port();
    let credentials = Credentials::parse(&format!("LeagueClient:1:{port}:pw:http")).unwrap();
    LcuClient::new(credentials).unwrap()
}

#[tokio::test]
async fn get_sends_basic_auth_and_parses_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/lol-gameflow/v1/gameflow-phase"))
        .and(header("authorization", BASIC_AUTH))
        .respond_with(ResponseTemplate::new(200).set_body_json("ChampSelect"))
        .expect(1)
        .mount(&server)
        .await;

    let phase: String = client_for(&server)
        .get("/lol-gameflow/v1/gameflow-phase")
        .await
        .unwrap();
    assert_eq!(phase, "ChampSelect");
}

#[tokio::test]
async fn get_bytes_returns_the_body_untouched() {
    // Not JSON, and not UTF-8: the first bytes of a PNG file.
    let image = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0x00];
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/lol-game-data/assets/v1/champion-icons/266.png"))
        .and(header("authorization", BASIC_AUTH))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(image))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lol-game-data/assets/v1/champion-icons/0.png"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let client = client_for(&server);

    let bytes = client
        .get_bytes("/lol-game-data/assets/v1/champion-icons/266.png")
        .await
        .unwrap();
    assert_eq!(bytes, image);

    // The same status handling as the JSON calls.
    match client
        .get_bytes("/lol-game-data/assets/v1/champion-icons/0.png")
        .await
    {
        Err(Error::Status { status, .. }) => assert_eq!(status.as_u16(), 404),
        other => panic!("expected Error::Status, got {other:?}"),
    }
}

#[tokio::test]
async fn post_sends_json_body_and_parses_reply() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/items"))
        .and(header("authorization", BASIC_AUTH))
        .and(body_json(json!({ "name": "ward", "count": 2 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "ward",
            "count": 3,
            "unknown": "ignored",
        })))
        .expect(1)
        .mount(&server)
        .await;

    let sent = Item {
        name: "ward".to_owned(),
        count: 2,
    };
    let reply: Item = client_for(&server).post("/items", &sent).await.unwrap();
    assert_eq!(
        reply,
        Item {
            name: "ward".to_owned(),
            count: 3
        }
    );
}

#[tokio::test]
async fn put_sends_json_body_and_parses_reply() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/items/7"))
        .and(header("authorization", BASIC_AUTH))
        .and(body_json(json!({ "name": "lens", "count": 1 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "lens",
            "count": 1,
        })))
        .expect(1)
        .mount(&server)
        .await;

    let sent = json!({ "name": "lens", "count": 1 });
    let reply: Item = client_for(&server).put("/items/7", &sent).await.unwrap();
    assert_eq!(reply.name, "lens");
}

#[tokio::test]
async fn delete_with_204_is_ok() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/items/7"))
        .and(header("authorization", BASIC_AUTH))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    client_for(&server).delete("/items/7").await.unwrap();
}

#[tokio::test]
async fn empty_204_reply_parses_as_unit_or_none() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/lol-lobby/v2/lobby/matchmaking/search"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    let client = client_for(&server);

    let path = "/lol-lobby/v2/lobby/matchmaking/search";
    client.post::<_, ()>(path, &json!({})).await.unwrap();
    let none: Option<Item> = client.post(path, &json!({})).await.unwrap();
    assert_eq!(none, None);
}

#[tokio::test]
async fn non_success_status_becomes_status_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/missing"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/busy"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/forbidden"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let client = client_for(&server);

    match client.get::<String>("/missing").await {
        Err(Error::Status { path, status }) => {
            assert_eq!(path, "/missing");
            assert_eq!(status.as_u16(), 404);
        }
        other => panic!("expected Error::Status, got {other:?}"),
    }
    match client.post::<_, ()>("/busy", &json!({})).await {
        Err(Error::Status { path, status }) => {
            assert_eq!(path, "/busy");
            assert_eq!(status.as_u16(), 503);
        }
        other => panic!("expected Error::Status, got {other:?}"),
    }
    match client.delete("/forbidden").await {
        Err(Error::Status { path, status }) => {
            assert_eq!(path, "/forbidden");
            assert_eq!(status.as_u16(), 403);
        }
        other => panic!("expected Error::Status, got {other:?}"),
    }
}

#[tokio::test]
async fn malformed_json_reply_becomes_json_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/broken"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;

    let result = client_for(&server).get::<Item>("/broken").await;
    assert!(matches!(result, Err(Error::Json { .. })), "{result:?}");
}

#[tokio::test]
async fn the_item_list_gives_each_items_icon_path_and_full_price() {
    let server = MockServer::start().await;
    let icon = "/lol-game-data/assets/ASSETS/Items/Icons2D/1001_Icon.png";
    let list = json!([
        // `price` is only the last step of building it.
        {"id": 3006, "name": "Greaves", "iconPath": icon, "price": 500, "priceTotal": 1100,
         "from": [1001], "unknown": {"nested": true}},
        {"id": 3340, "iconPath": icon, "priceTotal": 0},
        {"id": 1, "iconPath": icon, "price": 300},
        {"id": 2, "iconPath": icon, "priceTotal": null},
        {"id": 3, "iconPath": icon, "priceTotal": -1},
        {"id": 4, "iconPath": "/lol-summoner/v1/current-summoner", "priceTotal": 400},
        {"id": 5},
        {"id": 0, "iconPath": icon, "priceTotal": 100},
        {"id": -1, "iconPath": icon, "priceTotal": 100},
        {"name": "no id", "priceTotal": 100},
    ]);
    Mock::given(method("GET"))
        .and(path(ITEMS_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .expect(1)
        .mount(&server)
        .await;

    let items = items::fetch(&client_for(&server)).await.unwrap();
    let item = |icon_path: Option<&str>, price| items::Item {
        icon_path: icon_path.map(str::to_owned),
        price,
        boots: false,
    };
    let expected = HashMap::from([
        (3006, item(Some(icon), Some(1100))),
        (3340, item(Some(icon), Some(0))),
        (1, item(Some(icon), None)),
        (2, item(Some(icon), None)),
        (3, item(Some(icon), None)),
        (4, item(None, Some(400))),
        (5, item(None, None)),
    ]);
    assert_eq!(items, expected);
}

#[tokio::test]
async fn the_item_list_says_which_items_are_boots() {
    let server = MockServer::start().await;
    let list = json!([
        {"id": 1001, "categories": ["Boots"], "from": []},
        {"id": 3006, "categories": ["AttackSpeed", "Boots"], "from": [1001, 1042]},
        // Boots by what they are built from only, as the client has them.
        {"id": 3172, "categories": ["AttackSpeed", "NonbootsMovement"], "from": [3006]},
        {"id": 1042, "categories": ["AttackSpeed"], "from": []},
        {"id": 3085, "categories": ["NonbootsMovement"], "from": [1042]},
        {"id": 1, "categories": null, "from": null},
        {"id": 2},
    ]);
    Mock::given(method("GET"))
        .and(path(items::ITEMS_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(&server)
        .await;

    let items = items::fetch(&client_for(&server)).await.unwrap();

    assert_eq!(items.len(), 7);
    let boots = items.iter().filter(|(_, item)| item.boots);
    let mut boots: Vec<i64> = boots.map(|(id, _)| *id).collect();
    boots.sort_unstable();
    assert_eq!(boots, [1001, 3006, 3172]);
}

/// The HTTP client resolves `..` before sending, so a path that only looks
/// like it is in the assets folder is left out.
#[tokio::test]
async fn item_icon_paths_stay_inside_the_assets_folder() {
    let inside = [
        "/lol-game-data/assets/ASSETS/Items/Icons2D/1001_Boots.png",
        "/lol-game-data/assets/ASSETS/Items/Icons2D/A name with..dots.png",
    ];
    let outside = [
        "/lol-summoner/v1/current-summoner",
        // Appended to the client's address, this would name another host.
        "@example.invalid/lol-game-data/assets/1001.png",
        "/lol-game-data/assets/../../lol-summoner/v1/current-summoner",
        "/lol-game-data/assets/%2e%2e/%2E%2E/lol-summoner/v1/current-summoner",
        "/lol-game-data/assets/.%2e/.%2E/lol-summoner/v1/current-summoner",
        r"/lol-game-data/assets/..\..\lol-summoner/v1/current-summoner",
        "/lol-game-data/assets/..%2F..%2Flol-summoner/v1/current-summoner",
        "/lol-game-data/assets/..%5c..%5clol-summoner/v1/current-summoner",
    ];
    let list: Vec<_> = inside
        .iter()
        .chain(&outside)
        .zip(1..)
        .map(|(path, id)| json!({"id": id, "iconPath": path}))
        .collect();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(items::ITEMS_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(&server)
        .await;

    let items = items::fetch(&client_for(&server)).await.unwrap();

    assert_eq!(items.len(), inside.len() + outside.len());
    let mut kept: Vec<(i64, &str)> = items
        .iter()
        .filter_map(|(id, item)| Some((*id, item.icon_path.as_deref()?)))
        .collect();
    kept.sort_unstable();
    assert_eq!(kept, [(1, inside[0]), (2, inside[1])]);
}
