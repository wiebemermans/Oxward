//! Live check against the real Riot API, for development only.
//!
//! ```text
//! cargo run -p oxward-riot --example lookup
//! ```
//!
//! Needs the League client running and signed in: it takes the signed-in
//! player's Riot ID, PUUID and region from there. Reads `RIOT_API_KEY` from
//! the environment or from `.env` in the current folder. Prints the shape of
//! each reply: field names, and values only where they identify nobody
//! (tiers, counts, queue ids). It writes nothing to disk and never prints
//! PUUIDs, names or match ids (errors name the endpoint, not the path), so
//! its output is safe to paste.

use oxward_lcu::{Credentials, LcuClient, lockfile};
use oxward_riot::{ApiKey, Platform, RiotClient, Target, segment};
use serde_json::Value;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let install_dir = lockfile::install_dir();
    let credentials = Credentials::read_from(&install_dir).unwrap_or_else(|e| fail(e));
    let lcu = LcuClient::new(credentials).unwrap_or_else(|e| fail(e));
    let me: Value = lcu
        .get("/lol-summoner/v1/current-summoner")
        .await
        .unwrap_or_else(|e| fail(e));
    let name = me["gameName"].as_str().unwrap_or_default().to_owned();
    let tag = me["tagLine"].as_str().unwrap_or_default().to_owned();
    let lcu_puuid = me["puuid"].as_str().unwrap_or_default().to_owned();
    for path in [
        "/riotclient/region-locale",
        "/lol-platform-config/v1/namespaces/LoginDataPacket/platformId",
    ] {
        match lcu.get::<Value>(path).await {
            Ok(v) => println!("client {path}: {v}"),
            Err(e) => println!("client {path}: FAILED: {e}"),
        }
    }
    let region: Value = lcu
        .get("/riotclient/region-locale")
        .await
        .unwrap_or_default();
    let platform = region["region"]
        .as_str()
        .and_then(Platform::from_client_region)
        .unwrap_or_else(|| fail("could not read the platform from the client"));
    println!("platform: {platform}");

    let key = std::env::var("RIOT_API_KEY")
        .ok()
        .or_else(key_from_dotenv)
        .and_then(|k| ApiKey::new(&k))
        .unwrap_or_else(|| fail("RIOT_API_KEY is not set (environment or .env)"));
    let client = RiotClient::new(Target::Riot, Some(key)).unwrap_or_else(|e| fail(e));
    let account_region = platform.account_region();
    let match_region = platform.match_region();

    let account: Value = step(
        &client
            .get(
                account_region,
                "account-v1.by-riot-id",
                &format!(
                    "/riot/account/v1/accounts/by-riot-id/{}/{}",
                    segment(&name),
                    segment(&tag)
                ),
            )
            .await,
        "account-v1 by Riot ID",
    );
    let puuid = account["puuid"].as_str().unwrap_or_default().to_owned();
    println!("  API puuid length: {}", puuid.len());

    {
        println!("  LCU puuid length: {}", lcu_puuid.len());
        println!("  LCU puuid == API puuid: {}", lcu_puuid == puuid);
        step(
            &client
                .get::<Value>(
                    platform,
                    "league-v4.entries-by-puuid",
                    &format!("/lol/league/v4/entries/by-puuid/{}", segment(&lcu_puuid)),
                )
                .await,
            "league-v4 with the LCU puuid",
        );
    }

    step(
        &client
            .get::<Value>(
                platform,
                "league-v4.entries-by-puuid",
                &format!("/lol/league/v4/entries/by-puuid/{}", segment(&puuid)),
            )
            .await,
        "league-v4 entries",
    );
    let masteries: Value = step(
        &client
            .get(
                platform,
                "champion-mastery-v4.by-puuid",
                &format!(
                    "/lol/champion-mastery/v4/champion-masteries/by-puuid/{}",
                    segment(&puuid)
                ),
            )
            .await,
        "champion-mastery-v4 (all champions)",
    );
    println!("  entries: {}", masteries.as_array().map_or(0, Vec::len));
    let ids: Value = step(
        &client
            .get(
                match_region,
                "match-v5.ids-by-puuid",
                &format!(
                    "/lol/match/v5/matches/by-puuid/{}/ids?count=5",
                    segment(&puuid)
                ),
            )
            .await,
        "match-v5 ids",
    );
    if let Some(id) = ids
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
    {
        println!("  match id prefix: {}", id.split('_').next().unwrap_or(""));
        let game: Value = step(
            &client
                .get(
                    match_region,
                    "match-v5.by-id",
                    &format!("/lol/match/v5/matches/{}", segment(id)),
                )
                .await,
            "match-v5 match",
        );
        if let Some(me) = game["info"]["participants"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["puuid"] == puuid.as_str()))
        {
            println!(
                "  your participant entry has {} fields",
                me.as_object().map_or(0, |o| o.len())
            );
            for field in [
                "championId",
                "win",
                "kills",
                "deaths",
                "assists",
                "gameEndedInEarlySurrender",
            ] {
                println!("    {field}: {}", me[field]);
            }
        }
        for field in ["queueId", "gameDuration", "gameEndTimestamp", "gameMode"] {
            println!("  info.{field}: {}", game["info"][field]);
        }
    }
}

/// Prints a reply's shape and returns it.
fn step(result: &oxward_riot::Result<Value>, what: &str) -> Value {
    match result {
        Ok(value) => {
            println!("{what}: OK");
            println!("  shape: {}", shape(value, 0));
            if let Some(first) = value.as_array().and_then(|a| a.first()) {
                for field in [
                    "queueType",
                    "tier",
                    "rank",
                    "leaguePoints",
                    "wins",
                    "losses",
                    "championId",
                    "championLevel",
                    "championPoints",
                ] {
                    if let Some(v) = first.get(field) {
                        println!("  [0].{field}: {v}");
                    }
                }
            }
            value.clone()
        }
        Err(e) => {
            println!("{what}: FAILED: {e}");
            Value::Null
        }
    }
}

/// Field names and types, without values.
fn shape(value: &Value, depth: usize) -> String {
    match value {
        Value::Object(map) if depth < 2 => {
            let fields: Vec<_> = map
                .iter()
                .map(|(k, v)| format!("{k}: {}", shape(v, depth + 1)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        Value::Object(map) => format!("{{{} fields}}", map.len()),
        Value::Array(items) => match items.first() {
            Some(first) => format!("[{} x {}]", items.len(), shape(first, depth + 1)),
            None => "[]".to_owned(),
        },
        Value::String(_) => "string".to_owned(),
        Value::Number(_) => "number".to_owned(),
        Value::Bool(_) => "bool".to_owned(),
        Value::Null => "null".to_owned(),
    }
}

fn key_from_dotenv() -> Option<String> {
    let text = std::fs::read_to_string(".env").ok()?;
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("RIOT_API_KEY="))
        .map(|v| v.trim().trim_matches('"').to_owned())
        .next()
}

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}
