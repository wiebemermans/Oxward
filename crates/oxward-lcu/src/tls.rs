//! TLS setup shared by the REST client and the event stream.
//!
//! The LCU's certificate is issued by Riot's own private root, which is not in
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

/// Builds the one TLS connector used for every connection to the client.
///
/// It trusts only Riot's root. With `disable_built_in_roots`, the Windows
/// (Schannel) backend validates against the given roots and then requires
/// that root to be in the final certificate chain.
pub(crate) fn connector() -> Result<TlsConnector> {
    let riot_root = Certificate::from_pem(RIOT_ROOT_PEM)?;
    Ok(TlsConnector::builder()
        .add_root_certificate(riot_root)
        .disable_built_in_roots(true)
        // We always connect to 127.0.0.1, and the trust comes from the pinned
        // private Riot root above, not from the host name. The LCU
        // certificate's name may not match an IP address, so skip only the
        // host name check. If the real client turns out to present a matching
        // name, drop this one line.
        .danger_accept_invalid_hostnames(true)
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn riot_root_parses() {
        Certificate::from_pem(RIOT_ROOT_PEM).unwrap();
    }

    #[test]
    fn connector_builds() {
        connector().unwrap();
    }
}
