//! The HTTP layer against a fake Riot server. Nothing here calls the real API.

use oxward_riot::{ApiKey, Error, Platform, Region, RiotClient, Target};
use serde_json::{Value, json};
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "RGAPI-00000000-test-key";

async fn client(server: &MockServer, key: Option<&str>) -> RiotClient {
    RiotClient::new(Target::Base(server.uri()), key.and_then(ApiKey::new)).unwrap()
}

#[tokio::test]
async fn sends_the_key_as_a_header_and_routes_by_host() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/euw1/lol/status"))
        .and(header("X-Riot-Token", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/europe/riot/thing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([1, 2])))
        .expect(1)
        .mount(&server)
        .await;

    let client = client(&server, Some(KEY)).await;
    let reply: Value = client
        .get(Platform::Euw1, "test", "/lol/status")
        .await
        .unwrap();
    assert_eq!(reply, json!({"ok": true}));
    let reply: Vec<u8> = client
        .get(Region::Europe, "test", "/riot/thing")
        .await
        .unwrap();
    assert_eq!(reply, [1, 2]);
}

#[tokio::test]
async fn sends_no_key_header_without_a_key() {
    let server = MockServer::start().await;
    Mock::given(header_exists("X-Riot-Token"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(path("/euw1/x"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let reply: Option<Value> = client(&server, None)
        .await
        .get(Platform::Euw1, "test", "/x")
        .await
        .unwrap();
    assert_eq!(reply, None);
}

#[tokio::test]
async fn maps_error_statuses() {
    let server = MockServer::start().await;
    for (status, route) in [
        (401, "/euw1/401"),
        (403, "/euw1/403"),
        (404, "/euw1/404"),
        (503, "/euw1/503"),
    ] {
        Mock::given(path(route))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
    }
    let client = client(&server, Some(KEY)).await;
    let get = |p: &'static str| {
        let client = client.clone();
        async move {
            client
                .get::<Value>(Platform::Euw1, "test", p)
                .await
                .unwrap_err()
        }
    };

    let e = get("/401").await;
    assert!(e.is_unauthorized(), "{e}");
    assert!(get("/403").await.is_unauthorized());
    assert!(matches!(get("/404").await, Error::NotFound { .. }));
    let e = get("/503").await;
    assert!(
        matches!(e, Error::Status { status, .. } if status == 503),
        "{e}"
    );
    assert!(!e.to_string().contains(KEY), "{e}");
}

#[tokio::test]
async fn the_key_never_shows_in_errors_or_debug() {
    let server = MockServer::start().await;
    Mock::given(path("/euw1/x"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;
    let client = client(&server, Some(KEY)).await;
    let e = client
        .get::<Value>(Platform::Euw1, "test", "/x")
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Json { .. }), "{e}");
    for text in [e.to_string(), format!("{e:?}"), format!("{client:?}")] {
        assert!(!text.contains(KEY), "{text}");
    }

    // An unreachable server (nothing listens on port 1): the reqwest error
    // carries the URL, which must not carry the key.
    let unreachable =
        RiotClient::new(Target::Base("http://127.0.0.1:1".into()), ApiKey::new(KEY)).unwrap();
    let e = unreachable
        .get::<Value>(Platform::Euw1, "test", "/x")
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Http(_)), "{e}");
    assert!(!format!("{e} {e:?}").contains(KEY));
}

#[tokio::test]
async fn errors_name_the_endpoint_not_the_path() {
    let server = MockServer::start().await;
    Mock::given(path("/euw1/lol/by-puuid/puuid-secret"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let client = client(&server, Some(KEY)).await;
    let e = client
        .get::<Value>(
            Platform::Euw1,
            "test-endpoint",
            "/lol/by-puuid/puuid-secret",
        )
        .await
        .unwrap_err();
    let text = format!("{e} {e:?}");
    assert!(
        text.contains("test-endpoint") && !text.contains("puuid-secret"),
        "{text}"
    );

    let unreachable =
        RiotClient::new(Target::Base("http://127.0.0.1:1".into()), ApiKey::new(KEY)).unwrap();
    let e = unreachable
        .get::<Value>(Platform::Euw1, "test", "/lol/by-puuid/puuid-secret")
        .await
        .unwrap_err();
    let text = format!("{e} {e:?}");
    assert!(!text.contains("puuid-secret"), "{text}");
}

#[tokio::test]
async fn never_follows_a_redirect() {
    // reqwest would keep `X-Riot-Token` on a redirect to another host.
    let server = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    Mock::given(path("/euw1/x"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("{}/steal", elsewhere.uri())),
        )
        .mount(&server)
        .await;
    Mock::given(path("/steal"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&elsewhere)
        .await;
    let e = client(&server, Some(KEY))
        .await
        .get::<Value>(Platform::Euw1, "test", "/x")
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Status { status, .. } if status == 302),
        "{e}"
    );
}
