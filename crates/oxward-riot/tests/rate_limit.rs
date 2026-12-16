//! Rate limiting through `RiotClient`, against a fake Riot server. These use
//! real time (a second or two each), because the client sleeps for real.

use std::time::{Duration, Instant};

use oxward_riot::{ApiKey, Error, Platform, RiotClient, Target};
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "RGAPI-00000000-test-key";

fn client(server: &MockServer) -> RiotClient {
    RiotClient::new(Target::Base(server.uri()), ApiKey::new(KEY)).unwrap()
}

#[tokio::test]
async fn a_429_waits_for_retry_after_then_retries_once() {
    let server = MockServer::start().await;
    // Mounted first, and only good once: the retry reaches the 200 below.
    Mock::given(path("/euw1/x"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "1")
                .insert_header("X-Rate-Limit-Type", "application"),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/euw1/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    let start = Instant::now();
    let reply: Value = client(&server)
        .get(Platform::Euw1, "test", "/x")
        .await
        .unwrap();
    let elapsed = start.elapsed();
    assert_eq!(reply, json!({"ok": true}));
    assert!(elapsed >= Duration::from_millis(990), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

#[tokio::test]
async fn two_429s_in_a_row_are_a_rate_limit_error() {
    let server = MockServer::start().await;
    Mock::given(path("/euw1/x"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "1")
                .insert_header("X-Rate-Limit-Type", "method"),
        )
        .expect(2)
        .mount(&server)
        .await;

    let start = Instant::now();
    let e = client(&server)
        .get::<Value>(Platform::Euw1, "test", "/x")
        .await
        .unwrap_err();
    assert!(matches!(e, Error::RateLimited { endpoint: "test" }), "{e}");
    // It waited once between the two tries, and no more.
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_millis(990), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

#[tokio::test]
async fn limits_learned_from_a_reply_delay_the_next_request() {
    let server = MockServer::start().await;
    // Riot says: one request per second to this endpoint, and one is counted.
    Mock::given(path("/euw1/a"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!(1))
                .insert_header("X-App-Rate-Limit", "20:1,100:120")
                .insert_header("X-App-Rate-Limit-Count", "1:1,1:120")
                .insert_header("X-Method-Rate-Limit", "1:1")
                .insert_header("X-Method-Rate-Limit-Count", "1:1"),
        )
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(path("/euw1/b"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(2)))
        .expect(1)
        .mount(&server)
        .await;

    let client = client(&server);
    let start = Instant::now();
    assert_eq!(
        client
            .get::<u8>(Platform::Euw1, "method-a", "/a")
            .await
            .unwrap(),
        1
    );

    // Another endpoint is not held back by the first one's limit.
    let other = Instant::now();
    assert_eq!(
        client
            .get::<u8>(Platform::Euw1, "method-b", "/b")
            .await
            .unwrap(),
        2
    );
    assert!(other.elapsed() < Duration::from_millis(500));

    // The same endpoint again has to wait for its window.
    client
        .get::<u8>(Platform::Euw1, "method-a", "/a")
        .await
        .unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_millis(990), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}
