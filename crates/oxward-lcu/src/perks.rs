//! Rune pages: reading the selected one, those League recommends, and putting
//! Oxward's page into the client.
//!
//! Oxward keeps at most one page of its own and never touches another. The
//! name is the contract: a page whose name starts with [`OWN_PREFIX`] is
//! Oxward's, also when the player named it that way.

use std::fmt;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{LcuClient, Result};

/// The start of the name of every page Oxward makes.
pub const OWN_PREFIX: &str = "Oxward: ";

const PAGES_PATH: &str = "/lol-perks/v1/pages";
const CURRENT_PATH: &str = "/lol-perks/v1/currentpage";
const INVENTORY_PATH: &str = "/lol-perks/v1/inventory";
const STYLES_PATH: &str = "/lol-perks/v1/styles";
const PERKS_PATH: &str = "/lol-perks/v1/perks";

/// The maps League has recommended pages for: Summoner's Rift and the Howling
/// Abyss. For any other map it answers with those of the Rift.
pub const RECOMMENDED_MAPS: [i64; 2] = [11, 12];

/// What is on a rune page, apart from its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runes {
    pub primary_style: i64,
    pub sub_style: i64,
    /// The runes and the stat shards, in the client's order.
    pub perks: Vec<i64>,
}

impl Runes {
    /// `None` when something isn't filled in: the client has 0 or less there.
    pub fn new(primary_style: i64, sub_style: i64, perks: Vec<i64>) -> Option<Self> {
        let filled_in = primary_style > 0
            && sub_style > 0
            && !perks.is_empty()
            && perks.iter().all(|id| *id > 0);
        filled_in.then_some(Self {
            primary_style,
            sub_style,
            perks,
        })
    }

    /// Whether this is the same page. The order says nothing: the client keeps
    /// the two runes of the second tree in the order they were clicked.
    pub fn same_as(&self, other: &Self) -> bool {
        let sorted = |runes: &Self| {
            let mut perks = runes.perks.clone();
            perks.sort_unstable();
            perks
        };
        self.primary_style == other.primary_style
            && self.sub_style == other.sub_style
            && sorted(self) == sorted(other)
    }
}

/// A page to put into the client. Its name always starts with [`OWN_PREFIX`].
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPage {
    name: String,
    primary_style_id: i64,
    sub_style_id: i64,
    selected_perk_ids: Vec<i64>,
    /// Whether the client selects the page.
    current: bool,
}

impl NewPage {
    /// `title` is the name without [`OWN_PREFIX`].
    pub fn new(title: &str, runes: Runes) -> Self {
        Self {
            name: format!("{OWN_PREFIX}{title}"),
            primary_style_id: runes.primary_style,
            sub_style_id: runes.sub_style,
            selected_perk_ids: runes.perks,
            current: true,
        }
    }
}

// The player typed the names of pages, so they stay out of logs.
impl fmt::Debug for NewPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewPage")
            .field("primary_style_id", &self.primary_style_id)
            .field("sub_style_id", &self.sub_style_id)
            .field("selected_perk_ids", &self.selected_perk_ids)
            .finish_non_exhaustive()
    }
}

/// A page the client has, a preset or one of the player's. A field that is
/// missing or `null` reads as 0, empty or `false`, so such a page is never
/// taken for one that Oxward may delete.
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    #[serde(deserialize_with = "or_default")]
    pub id: i64,
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(deserialize_with = "or_default")]
    pub is_editable: bool,
    #[serde(deserialize_with = "or_default")]
    pub is_deletable: bool,
    /// Whether the game accepts the page; `None` when the client doesn't say.
    pub is_valid: Option<bool>,
    #[serde(deserialize_with = "or_default")]
    pub primary_style_id: i64,
    #[serde(deserialize_with = "or_default")]
    pub sub_style_id: i64,
    #[serde(deserialize_with = "or_default")]
    pub selected_perk_ids: Vec<i64>,
}

impl Page {
    /// Whether this is Oxward's page, which it may delete.
    pub fn is_own(&self) -> bool {
        self.name.starts_with(OWN_PREFIX) && self.is_deletable && self.id > 0
    }

    /// The runes on this page; `None` when the page isn't finished.
    pub fn runes(&self) -> Option<Runes> {
        if self.is_valid == Some(false) {
            return None;
        }
        Runes::new(
            self.primary_style_id,
            self.sub_style_id,
            self.selected_perk_ids.clone(),
        )
    }
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("id", &self.id)
            .field("is_editable", &self.is_editable)
            .field("is_deletable", &self.is_deletable)
            .field("is_valid", &self.is_valid)
            .field("primary_style_id", &self.primary_style_id)
            .field("sub_style_id", &self.sub_style_id)
            .field("selected_perk_ids", &self.selected_perk_ids)
            .finish_non_exhaustive()
    }
}

/// Reads `null` like a field that is missing.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// A page that League recommends for a champion.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RecommendedPage {
    /// The role it is for, such as `UTILITY`, which isn't always the one asked
    /// for; `NONE` on the Howling Abyss.
    #[serde(deserialize_with = "or_default")]
    pub position: String,
    #[serde(deserialize_with = "or_default")]
    pub primary_perk_style_id: i64,
    #[serde(deserialize_with = "or_default")]
    pub secondary_perk_style_id: i64,
    /// The runes and the stat shards, in the order of [`Runes::perks`].
    #[serde(deserialize_with = "or_default")]
    pub perks: Vec<Perk>,
}

impl RecommendedPage {
    /// The runes on this page; `None` when something is missing.
    pub fn runes(&self) -> Option<Runes> {
        Runes::new(
            self.primary_perk_style_id,
            self.secondary_perk_style_id,
            self.perks.iter().map(|perk| perk.id).collect(),
        )
    }
}

/// A rune or a stat shard.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Perk {
    #[serde(deserialize_with = "or_default")]
    pub id: i64,
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    /// The tree it belongs to. Says nothing for a stat shard.
    #[serde(deserialize_with = "or_default")]
    pub style_id: i64,
    #[serde(deserialize_with = "or_default")]
    slot_type: String,
}

impl Perk {
    pub fn is_shard(&self) -> bool {
        self.slot_type == "kStatMod"
    }
}

/// A tree of runes, such as Domination.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Style {
    #[serde(deserialize_with = "or_default")]
    pub id: i64,
    #[serde(deserialize_with = "or_default")]
    pub name: String,
}

/// What [`import`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Imported {
    /// The page was added.
    Created,
    /// The page took the place of Oxward's earlier one.
    Replaced,
    /// The player has no room for one more page; nothing changed.
    NoRoom,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Inventory {
    can_add_custom_page: Option<bool>,
}

/// The pages the client has.
pub async fn pages(client: &LcuClient) -> Result<Vec<Page>> {
    client.get(PAGES_PATH).await
}

/// The page that is selected in the client, also in champ select.
pub async fn current(client: &LcuClient) -> Result<Page> {
    client.get(CURRENT_PATH).await
}

/// The trees of runes.
pub async fn styles(client: &LcuClient) -> Result<Vec<Style>> {
    client.get(STYLES_PATH).await
}

/// Every rune and stat shard there is.
pub async fn perks(client: &LcuClient) -> Result<Vec<Perk>> {
    client.get(PERKS_PATH).await
}

/// The pages League recommends for `champion`: mostly three, sometimes fewer
/// or none, and now and then the same one twice.
///
/// `position` is what champ select calls the role: `utility`, or empty
/// without one. When the champion isn't played there, League answers with the
/// pages for its main role, so look at [`RecommendedPage::position`]. `map` is
/// one of [`RECOMMENDED_MAPS`].
pub async fn recommended(
    client: &LcuClient,
    champion: i64,
    position: &str,
    map: i64,
) -> Result<Vec<RecommendedPage>> {
    // In capitals, or League takes it for a role it doesn't know and answers
    // with the main role, without a word. An empty one is a 400.
    let position = match position.to_ascii_uppercase().as_str() {
        "TOP" => "TOP",
        "JUNGLE" => "JUNGLE",
        "MIDDLE" => "MIDDLE",
        "BOTTOM" => "BOTTOM",
        "UTILITY" => "UTILITY",
        _ => "NONE",
    };
    let path = format!(
        "/lol-perks/v1/recommended-pages/champion/{champion}/position/{position}/map/{map}"
    );
    client.get(&path).await
}

/// Puts `page` into the client in place of Oxward's earlier page, or as a new
/// one when there is room.
///
/// The earlier page is deleted first, to free its place. If adding the new one
/// then fails, the earlier one is gone.
pub async fn import(client: &LcuClient, page: &NewPage) -> Result<Imported> {
    let replaced = remove_own(client).await? > 0;
    if !replaced {
        let inventory: Inventory = client.get(INVENTORY_PATH).await?;
        if inventory.can_add_custom_page != Some(true) {
            return Ok(Imported::NoRoom);
        }
    }
    // The reply isn't needed, and its shape mustn't turn a page that was
    // added into an error.
    client.post::<_, IgnoredAny>(PAGES_PATH, page).await?;
    Ok(if replaced {
        Imported::Replaced
    } else {
        Imported::Created
    })
}

/// Deletes Oxward's own pages and says how many there were.
pub async fn remove_own(client: &LcuClient) -> Result<usize> {
    let own: Vec<Page> = pages(client)
        .await?
        .into_iter()
        .filter(Page::is_own)
        .collect();
    for page in &own {
        // Always with an id: `DELETE` on `PAGES_PATH` itself removes every
        // page the player has.
        client.delete(&format!("{PAGES_PATH}/{}", page.id)).await?;
    }
    Ok(own.len())
}
