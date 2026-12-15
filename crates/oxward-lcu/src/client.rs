use serde::de::DeserializeOwned;

use crate::{Credentials, Error, Result};

/// The client always logs in with this user name; the password is per session.
pub(crate) const LCU_USER: &str = "riot";

/// HTTP client for the League Client's local REST API.
#[derive(Clone, Debug)]
pub struct LcuClient {
    http: reqwest::Client,
    credentials: Credentials,
}

impl LcuClient {
    pub fn new(credentials: Credentials) -> Result<Self> {
        let http = reqwest::Client::builder()
            // The LCU's certificate is signed by Riot's own root, not a public
            // CA. Every URL this client builds points at 127.0.0.1, so nothing
            // leaves the machine. TODO: pin Riot's root certificate instead.
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .build()?;
        Ok(Self { http, credentials })
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// `GET`s an LCU path such as `/lol-gameflow/v1/gameflow-phase`.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let url = format!("{}{}", self.credentials.base_url(), path);
        let response = self
            .http
            .get(url)
            .basic_auth(LCU_USER, Some(&self.credentials.password))
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Status {
                path: path.to_owned(),
                status,
            });
        }
        Ok(response.json().await?)
    }
}
