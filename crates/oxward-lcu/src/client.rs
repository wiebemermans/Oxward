use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Credentials, Error, Result, tls};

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
            // Trust only Riot's pinned root; see the `tls` module.
            .tls_backend_preconfigured(tls::connector()?)
            .no_proxy()
            .build()?;
        Ok(Self { http, credentials })
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// `GET`s an LCU path such as `/lol-gameflow/v1/gameflow-phase`.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let response = self.request(Method::GET, path, None::<&()>).await?;
        parse(response).await
    }

    /// [`get`](Self::get) for what isn't always there: `None` when the client
    /// answers 404, `null` or nothing at all.
    pub async fn find<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>> {
        match self.get(path).await {
            Err(Error::Status { status, .. }) if status == StatusCode::NOT_FOUND => Ok(None),
            reply => reply,
        }
    }

    /// `GET`s an LCU path and returns the body as it is, for files such as
    /// the champion icons (`/lol-game-data/assets/...`) that aren't JSON.
    pub async fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let response = self.request(Method::GET, path, None::<&()>).await?;
        Ok(response.bytes().await?.to_vec())
    }

    /// `POST`s `body` as JSON to an LCU path and parses the JSON reply. Use
    /// `T = ()` for endpoints that reply with an empty body.
    pub async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let response = self.request(Method::POST, path, Some(body)).await?;
        parse(response).await
    }

    /// `PUT`s `body` as JSON to an LCU path and parses the JSON reply. Use
    /// `T = ()` for endpoints that reply with an empty body.
    pub async fn put<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let response = self.request(Method::PUT, path, Some(body)).await?;
        parse(response).await
    }

    /// `DELETE`s an LCU path. Any reply body is ignored.
    pub async fn delete(&self, path: &str) -> Result<()> {
        self.request(Method::DELETE, path, None::<&()>).await?;
        Ok(())
    }

    /// Sends one authenticated request. Non-2xx replies become
    /// [`Error::Status`].
    async fn request<B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<reqwest::Response> {
        let url = format!("{}{}", self.credentials.base_url(), path);
        let mut request = self
            .http
            .request(method, url)
            .basic_auth(LCU_USER, Some(&self.credentials.password));
        if let Some(body) = body {
            request = request.json(body);
        }
        check_status(request.send().await?, path)
    }
}

/// Turns a non-2xx reply into [`Error::Status`].
pub(crate) fn check_status(response: reqwest::Response, path: &str) -> Result<reqwest::Response> {
    let status = response.status();
    if !status.is_success() {
        return Err(Error::Status {
            path: path.to_owned(),
            status,
        });
    }
    Ok(response)
}

/// Parses a JSON reply. An empty body (such as a `204`) reads as `null`, so
/// `()` and `Option<_>` work as reply types.
pub(crate) async fn parse<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let bytes = response.bytes().await?;
    let json: &[u8] = if bytes.is_empty() { b"null" } else { &bytes };
    Ok(serde_json::from_slice(json)?)
}
