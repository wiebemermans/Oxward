//! What the client knows about each item: where it keeps the icon, what the
//! item costs, and whether it is a pair of boots.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::{LcuClient, Result};

pub const ITEMS_PATH: &str = "/lol-game-data/assets/v1/items.json";

/// Where the client's game data lives. An icon path outside it is left out,
/// so nothing else is ever asked for because of this list.
const ASSETS_ROOT: &str = "/lol-game-data/assets/";

const BOOTS: &str = "Boots";

/// One item of the client's list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    /// The path of the icon on this client, letter case as the client gives
    /// it. Unlike a champion's icon path, it can't be made from the id.
    pub icon_path: Option<String>,
    /// What the item costs in the shop, the items it is built from included.
    /// `None` when the list doesn't say, never 0 for that: some items really
    /// are free.
    pub price: Option<u32>,
    pub boots: bool,
}

/// The list is some 680 KB, most of it descriptions, so only these five
/// fields are read into memory. An entry may lack any of them without
/// spoiling the list.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Entry {
    id: i64,
    icon_path: Option<String>,
    // Not `price`, which is only the last step of building the item.
    price_total: Option<i64>,
    categories: Option<Vec<String>>,
    /// The items it is built from.
    from: Option<Vec<i64>>,
}

/// Item id → what the client knows about it.
pub async fn fetch(client: &LcuClient) -> Result<HashMap<i64, Item>> {
    let entries: Vec<Entry> = client.get(ITEMS_PATH).await?;
    let in_category: HashSet<i64> = entries
        .iter()
        .filter(|entry| entry.categories.iter().flatten().any(|c| c == BOOTS))
        .map(|entry| entry.id)
        .collect();
    Ok(entries
        .into_iter()
        .filter(|entry| entry.id > 0)
        .map(|entry| {
            let item = Item {
                icon_path: entry.icon_path.filter(|path| is_asset(path)),
                price: entry
                    .price_total
                    .and_then(|price| u32::try_from(price).ok()),
                // Gunmetal Greaves, built from Berserker's Greaves, are not in
                // the category.
                boots: in_category.contains(&entry.id)
                    || entry
                        .from
                        .iter()
                        .flatten()
                        .any(|id| in_category.contains(id)),
            };
            (entry.id, item)
        })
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
