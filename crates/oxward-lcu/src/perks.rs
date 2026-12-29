//! Rune pages: putting Oxward's page into the client.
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
const INVENTORY_PATH: &str = "/lol-perks/v1/inventory";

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
    pub fn new(title: &str, primary_style: i64, sub_style: i64, perks: Vec<i64>) -> Self {
        Self {
            name: format!("{OWN_PREFIX}{title}"),
            primary_style_id: primary_style,
            sub_style_id: sub_style,
            selected_perk_ids: perks,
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
}

impl Page {
    /// Whether this is Oxward's page, which it may delete.
    pub fn is_own(&self) -> bool {
        self.name.starts_with(OWN_PREFIX) && self.is_deletable && self.id > 0
    }
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("id", &self.id)
            .field("is_editable", &self.is_editable)
            .field("is_deletable", &self.is_deletable)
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
