//! TLS setup shared by the REST client, the event stream and the game's local
//! API.
//!
//! Their certificates are issued by Riot's own private root, which is not in
//! any OS trust store. Instead of switching certificate checks off, we trust
//! exactly that one root and nothing else.

use native_tls::{Certificate, TlsConnector};

use crate::Result;

/// Riot's root certificate for local game clients.
///
/// Source: <https://static.developer.riotgames.com/docs/lol/riotgames.pem>
/// SHA-256 of the file: `da884275737f024b33c93ae5d28bdb002768a3cb73752ab40254a32218193521`.
/// (Certificate fingerprint, SHA-256:
/// `CA:8C:9D:32:5B:4C:DC:46:4C:6C:94:A5:85:C8:5E:91:EC:23:D4:0B:A5:BF:3A:E2:82:2B:95:1A:4A:50:4E:A3`.)
///
/// It is a v1 certificate signed with SHA-1. That is fine for a root: a root
/// is trusted by being pinned here, not by its own signature.
const RIOT_ROOT_PEM: &[u8] = include_bytes!("../certs/riotgames.pem");

/// Builds the one TLS connector used for every connection to the client and
/// the game.
///
/// It trusts only Riot's root. With `disable_built_in_roots`, the Windows
/// (Schannel) backend validates against the given roots and then requires
/// that root to be in the final certificate chain.
///
/// The host name is checked too. The certificates of the League Client and of
/// the game on port 2999 both list `127.0.0.1` and `localhost`; Riot doesn't
/// document that, it was checked with both running.
pub(crate) fn connector() -> Result<TlsConnector> {
    connector_for(RIOT_ROOT_PEM)
}

/// [`connector`] for any root, so a test can check these settings with a
/// server it holds the key of.
fn connector_for(root_pem: &[u8]) -> Result<TlsConnector> {
    let root = Certificate::from_pem(root_pem)?;
    Ok(TlsConnector::builder()
        .add_root_certificate(root)
        .disable_built_in_roots(true)
        // The host name is checked too: the client's certificate lists
        // `127.0.0.1` and `localhost` (checked against a live client,
        // December 2026).
        .build()?)
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    use native_tls::{Identity, TlsAcceptor};

    use super::*;

    /// The self-signed test certificate of `tests/tls.rs`, which lists
    /// `localhost` and `127.0.0.1`.
    const TEST_CERT: &[u8] = include_bytes!("../tests/fixtures/tls/not-riot.pem");
    const TEST_KEY: &[u8] = include_bytes!("../tests/fixtures/tls/not-riot.key");

    /// Whether a connection succeeds to a server with the test certificate,
    /// when `host` is the name asked for.
    fn connects_as(host: &str) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let identity = Identity::from_pkcs8(TEST_CERT, TEST_KEY).unwrap();
        let acceptor = TlsAcceptor::new(identity).unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // Fails when the client hangs up, which is up to the client.
            let _ = acceptor.accept(stream);
        });
        let stream = TcpStream::connect(address).unwrap();
        let connected = connector_for(TEST_CERT)
            .unwrap()
            .connect(host, stream)
            .is_ok();
        server.join().unwrap();
        connected
    }

    #[test]
    fn a_wrong_host_name_is_refused() {
        // The root is trusted, so only the name can be what is wrong.
        assert!(connects_as("localhost"));
        assert!(!connects_as("oxward.invalid"));
    }

    #[test]
    fn riot_root_parses() {
        Certificate::from_pem(RIOT_ROOT_PEM).unwrap();
    }

    #[test]
    fn connector_builds() {
        connector().unwrap();
    }
}
