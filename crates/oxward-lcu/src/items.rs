//! Where the client keeps the icon of each item.

use std::collections::HashMap;

use serde::Deserialize;

use crate::{LcuClient, Result};

pub const ITEMS_PATH: &str = "/lol-game-data/assets/v1/items.json";

/// Where the client's game data lives. An icon path outside it is left out,
/// so nothing else is ever asked for because of this list.
const ASSETS_ROOT: &str = "/lol-game-data/assets/";

/// The list is some 680 KB, most of it descriptions, so only these two fields
/// are read into memory. An entry may lack either without spoiling the list.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Item {
    id: i64,
    icon_path: Option<String>,
}

/// Item id → the path of its icon on this client, letter case as the client
/// gives it. Unlike a champion's icon path, it can't be made from the id.
pub async fn icon_paths(client: &LcuClient) -> Result<HashMap<i64, String>> {
    let items: Vec<Item> = client.get(ITEMS_PATH).await?;
    Ok(items
        .into_iter()
        .filter_map(|item| Some((item.id, item.icon_path?)))
        .filter(|(id, path)| *id > 0 && is_asset(path))
        .collect())
}

/// Whether asking for `path` stays in the assets folder. The HTTP client
/// resolves `..` (also written `%2e%2e`, or with backslashes) before sending,
/// so it is the resolved path that counts. An encoded slash is left for the
/// server to decode, so no real path has one.
fn is_asset(path: &str) -> bool {
    // Without this, the path could change the host of the address.
    if !path.starts_with(ASSETS_ROOT) {
        return false;
    }
    // Any host will do: only the path is looked at.
    let Ok(url) = reqwest::Url::parse(&format!("http://localhost{path}")) else {
        return false;
    };
    let sent = url.path();
    let lower = sent.to_ascii_lowercase();
    sent.starts_with(ASSETS_ROOT) && !lower.contains("%2f") && !lower.contains("%5c")
}
