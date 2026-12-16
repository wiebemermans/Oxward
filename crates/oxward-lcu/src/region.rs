//! Which League server the client is signed in to.

use serde::Deserialize;

use crate::{LcuClient, Result};

pub const REGION_LOCALE_PATH: &str = "/riotclient/region-locale";

/// The client's region and language, such as `{"region": "EUW", "locale":
/// "en_GB", ...}`. The region is the server's short name (`EUW`, `EUNE`,
/// `NA`), not a Riot API routing value.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RegionLocale {
    pub region: String,
    pub locale: String,
}

impl RegionLocale {
    pub async fn fetch(client: &LcuClient) -> Result<Self> {
        client.get(REGION_LOCALE_PATH).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_client_reply() {
        // As a live client replied (December 2026).
        let reply = r#"{"locale":"en_GB","region":"EUW","webLanguage":"en","webRegion":"euw"}"#;
        let parsed: RegionLocale = serde_json::from_str(reply).unwrap();
        assert_eq!(parsed.region, "EUW");
        assert_eq!(parsed.locale, "en_GB");
        assert_eq!(
            serde_json::from_str::<RegionLocale>("{}").unwrap(),
            RegionLocale::default()
        );
    }
}
