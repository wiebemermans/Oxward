//! The LCU's WebSocket event stream.
//!
//! The client speaks a small subset of WAMP 1.0. We send
//! `[5, "<event name>"]` to subscribe and receive
//! `[8, "<event name>", { "uri": ..., "eventType": ..., "data": ... }]`.

use std::fmt;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use crate::client::LCU_USER;
use crate::{Credentials, Result, tls};

const WAMP_SUBSCRIBE: u8 = 5;
const WAMP_EVENT: u8 = 8;

/// Every JSON API event (the firehose). Prefer the narrower names below.
pub const ALL_JSON_API_EVENTS: &str = "OnJsonApiEvent";
/// Game phase changes: Lobby, ChampSelect, InProgress, ...
pub const GAMEFLOW_PHASE: &str = "OnJsonApiEvent_lol-gameflow_v1_gameflow-phase";
/// Champ select session updates.
pub const CHAMP_SELECT_SESSION: &str = "OnJsonApiEvent_lol-champ-select_v1_session";
/// Gameflow session: queue, map and game data for the current game.
pub const GAMEFLOW_SESSION: &str = "OnJsonApiEvent_lol-gameflow_v1_session";
/// Somebody signed in. The client is up for a while before that.
pub const CURRENT_SUMMONER: &str = "OnJsonApiEvent_lol-summoner_v1_current-summoner";
/// The post-game screen opens, changes or closes.
pub const END_OF_GAME_STATS: &str = "OnJsonApiEvent_lol-end-of-game_v1_eog-stats-block";
/// What a ranked game gave or cost, while the post-game screens are open.
pub const LP_CHANGE: &str = "OnJsonApiEvent_lol-ranked_v1_current-lp-change-notification";

/// One update from the client.
#[derive(Clone, PartialEq, Deserialize)]
pub struct LcuEvent {
    /// The REST path that changed, e.g. `/lol-champ-select/v1/session`.
    pub uri: String,
    /// `Create`, `Update` or `Delete`.
    #[serde(rename = "eventType")]
    pub event_type: String,
    #[serde(default)]
    pub data: Value,
}

// The raw data can hold names, ids and chat credentials: keep it out of logs.
impl fmt::Debug for LcuEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LcuEvent")
            .field("uri", &self.uri)
            .field("event_type", &self.event_type)
            .finish_non_exhaustive()
    }
}

impl LcuEvent {
    pub fn is_delete(&self) -> bool {
        self.event_type == "Delete"
    }

    /// Parses one WebSocket text frame. Returns `None` for frames that are
    /// not events (the client sends an empty frame after each subscribe).
    pub fn from_frame(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let frame = value.as_array()?;
        if frame.first()?.as_u64()? != u64::from(WAMP_EVENT) {
            return None;
        }
        serde_json::from_value(frame.get(2)?.clone()).ok()
    }
}

/// An open, subscribed connection to the event stream.
pub struct EventStream {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl EventStream {
    /// Connects and subscribes to the given event names.
    pub async fn connect(credentials: &Credentials, subscriptions: &[&str]) -> Result<Self> {
        let mut request = credentials.websocket_url().into_client_request()?;
        let token = base64::engine::general_purpose::STANDARD
            .encode(format!("{LCU_USER}:{}", credentials.password));
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Basic {token}")).expect("base64 is a valid header"),
        );

        // Ignored by tokio-tungstenite for plain `ws://` URLs (used in tests).
        let (mut socket, _response) = tokio_tungstenite::connect_async_tls_with_config(
            request,
            None,
            false,
            Some(Connector::NativeTls(tls::connector()?)),
        )
        .await?;

        for name in subscriptions {
            let frame = serde_json::json!([WAMP_SUBSCRIBE, name]).to_string();
            socket.send(Message::text(frame)).await?;
        }
        Ok(Self { socket })
    }

    /// Waits for the next event. `None` means the client closed the
    /// connection (usually because League was closed).
    pub async fn next(&mut self) -> Option<Result<LcuEvent>> {
        loop {
            match self.socket.next().await? {
                Ok(Message::Text(text)) => {
                    if let Some(event) = LcuEvent::from_frame(&text) {
                        return Some(Ok(event));
                    }
                }
                Ok(Message::Close(_)) => return None,
                Ok(_) => {}
                Err(e) => return Some(Err(e.into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_event_frame() {
        let frame = r#"[8,"OnJsonApiEvent_lol-gameflow_v1_gameflow-phase",{"data":"ChampSelect","eventType":"Update","uri":"/lol-gameflow/v1/gameflow-phase"}]"#;
        let event = LcuEvent::from_frame(frame).unwrap();
        assert_eq!(event.uri, "/lol-gameflow/v1/gameflow-phase");
        assert_eq!(event.event_type, "Update");
        assert_eq!(event.data, Value::String("ChampSelect".into()));
        assert!(!event.is_delete());
    }

    #[test]
    fn ignores_non_event_frames() {
        assert_eq!(LcuEvent::from_frame(""), None);
        assert_eq!(LcuEvent::from_frame("not json"), None);
        assert_eq!(LcuEvent::from_frame(r#"[0,"session","1",""]"#), None);
    }

    #[test]
    fn debug_never_shows_the_data() {
        let frame = r#"[8,"x",{"data":{"gameName":"Alice"},"eventType":"Update","uri":"/x"}]"#;
        let text = format!("{:?}", LcuEvent::from_frame(frame).unwrap());
        assert!(!text.contains("Alice"), "{text}");
        assert!(text.contains("/x") && text.contains("Update"), "{text}");
    }
}
