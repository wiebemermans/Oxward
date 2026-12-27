//! The pinned root must reject every certificate that Riot didn't sign.
//!
//! A local TLS server presents a self-signed test certificate
//! (`fixtures/tls/not-riot.pem`, made for these tests only, with a key that
//! protects nothing). A connector that trusts that certificate gets through,
//! which proves the server works; Oxward's REST client, event stream and game
//! client must refuse it, and never send it a request (which would carry the
//! League Client's password).
//!
//! The server can't tell whether the client accepted its certificate: with
//! TLS 1.3 its side of the handshake may finish before the client checks the
//! certificate and hangs up. So the tests look at what the server received.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};

use native_tls::{Certificate, Identity, TlsAcceptor, TlsConnector};
use oxward_lcu::{Credentials, Error, EventStream, LcuClient, LiveClient};

const CERT: &[u8] = include_bytes!("fixtures/tls/not-riot.pem");
const KEY: &[u8] = include_bytes!("fixtures/tls/not-riot.key");

/// Serves one TLS connection with a fixed HTTP reply. Returns the port and
/// the bytes of the request the client sent, if any.
fn serve_once() -> (u16, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let acceptor = TlsAcceptor::new(Identity::from_pkcs8(CERT, KEY).unwrap()).unwrap();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let Ok(mut tls) = acceptor.accept(stream) else {
            return Vec::new();
        };
        let mut request = vec![0u8; 4096];
        let received = tls.read(&mut request).unwrap_or(0);
        request.truncate(received);
        if received > 0 {
            let _ = tls.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                  Content-Length: 2\r\nConnection: close\r\n\r\n42",
            );
        }
        request
    });
    (port, handle)
}

fn credentials(port: u16) -> Credentials {
    Credentials::parse(&format!("LeagueClient:1:{port}:pw:https")).unwrap()
}

#[test]
fn the_test_server_works_for_a_client_that_trusts_it() {
    let (port, server) = serve_once();
    let connector = TlsConnector::builder()
        .add_root_certificate(Certificate::from_pem(CERT).unwrap())
        .disable_built_in_roots(true)
        .build()
        .unwrap();
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut tls = connector.connect("127.0.0.1", stream).unwrap();
    tls.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .unwrap();
    let mut reply = String::new();
    let _ = tls.read_to_string(&mut reply);
    assert!(reply.ends_with("42"), "{reply}");
    assert!(!server.join().unwrap().is_empty());
}

#[tokio::test]
async fn rest_client_rejects_a_certificate_riot_did_not_sign() {
    let (port, server) = serve_once();
    let client = LcuClient::new(credentials(port)).unwrap();
    let result = client.get::<u32>("/lol-gameflow/v1/gameflow-phase").await;
    assert!(matches!(result, Err(Error::Http(_))), "{result:?}");
    assert!(result.unwrap_err().is_certificate_problem());
    assert!(
        server.join().unwrap().is_empty(),
        "a request reached the server"
    );
}

#[tokio::test]
async fn game_client_rejects_a_certificate_riot_did_not_sign() {
    let (port, server) = serve_once();
    let client = LiveClient::with_base_url(format!("https://127.0.0.1:{port}")).unwrap();
    let result = client.player_list().await;
    assert!(matches!(result, Err(Error::Http(_))), "{result:?}");
    assert!(result.unwrap_err().is_certificate_problem());
    assert!(
        server.join().unwrap().is_empty(),
        "a request reached the server"
    );
}

#[tokio::test]
async fn event_stream_rejects_a_certificate_riot_did_not_sign() {
    let (port, server) = serve_once();
    let result = EventStream::connect(&credentials(port), &[]).await;
    assert!(
        matches!(result, Err(Error::WebSocket(_))),
        "{:?}",
        result.as_ref().err()
    );
    assert!(result.err().unwrap().is_certificate_problem());
    assert!(
        server.join().unwrap().is_empty(),
        "a request reached the server"
    );
}
