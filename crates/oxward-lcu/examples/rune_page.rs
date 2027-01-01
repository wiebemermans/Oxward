//! Tries the rune pages against a running League client.
//!
//! ```text
//! cargo run -p oxward-lcu --example rune_page -- list
//! cargo run -p oxward-lcu --example rune_page -- current
//! cargo run -p oxward-lcu --example rune_page -- recommended 103 middle 11
//! cargo run -p oxward-lcu --example rune_page -- test
//! cargo run -p oxward-lcu --example rune_page -- remove
//! ```
//!
//! `list` shows the pages, `current` the runes on the selected one,
//! `recommended` the pages League recommends for a champion (its id), a role
//! and a map (11 for the Rift, 12 for ARAM), `test` puts "Oxward: test" in the
//! client with the client's own default runes, and `remove` takes Oxward's page
//! away again. Only `test` and `remove` change anything.
//!
//! `list` and `current` print the names of your pages; don't paste them in an
//! issue.

use std::process::ExitCode;

use oxward_lcu::perks::{self, Imported, NewPage, Page, RecommendedPage, Runes};
use oxward_lcu::{Credentials, Error, LcuClient};
use serde::Deserialize;

const STYLES_PATH: &str = "/lol-perks/v1/styles";

const USAGE: &str = "usage: rune_page <list|current|recommended|test|remove>
  list    show the rune pages
  current show the selected page and its runes
  recommended <champion id> <role> <map id>
          show the pages League recommends, such as for 103 middle 11
  test    add the page \"Oxward: test\", in place of Oxward's earlier one
  remove  delete Oxward's own page";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    List,
    Current,
    Recommended {
        champion: i64,
        role: String,
        map: i64,
    },
    Test,
    Remove,
}

fn parse(args: impl Iterator<Item = String>) -> Option<Command> {
    let args: Vec<String> = args.collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Some(match args[..] {
        ["list"] => Command::List,
        ["current"] => Command::Current,
        ["recommended", champion, role, map] => Command::Recommended {
            champion: champion.parse().ok()?,
            role: role.to_owned(),
            map: map.parse().ok()?,
        },
        ["test"] => Command::Test,
        ["remove"] => Command::Remove,
        _ => return None,
    })
}

/// A rune style, as far as a test page needs it.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Style {
    id: Option<i64>,
    default_sub_style: Option<i64>,
    default_perks: Option<Vec<i64>>,
}

/// A valid page from the first style that comes with defaults, so that no
/// rune ids are written down here.
fn test_page(styles: &[Style]) -> Option<NewPage> {
    styles.iter().find_map(|style| {
        let primary = style.id.filter(|id| *id > 0)?;
        let sub = style.default_sub_style.filter(|id| *id > 0)?;
        let runes = style.default_perks.as_ref().filter(|p| !p.is_empty())?;
        Some(NewPage::new(
            "test",
            Runes::new(primary, sub, runes.clone())?,
        ))
    })
}

fn line(page: &Page) -> String {
    let editable = if page.is_editable {
        "editable"
    } else {
        "not editable"
    };
    let owner = if page.is_own() { ", Oxward's" } else { "" };
    format!("{} ({editable}{owner})", page.name)
}

fn recommended_line(page: &RecommendedPage) -> String {
    let names: Vec<&str> = page.perks.iter().map(|p| p.name.as_str()).collect();
    let note = match page.runes() {
        Some(_) => "",
        None => " (not complete, so Oxward leaves it out)",
    };
    format!("{}: {}{note}", page.position, names.join(", "))
}

async fn run(command: Command) -> Result<ExitCode, Error> {
    let client = LcuClient::new(Credentials::discover()?)?;
    match command {
        Command::List => {
            let pages = perks::pages(&client).await?;
            if pages.is_empty() {
                println!("No rune pages.");
            }
            for page in &pages {
                println!("{}", line(page));
            }
        }
        Command::Current => {
            let page = perks::current(&client).await?;
            println!("{}", line(&page));
            match page.runes() {
                Some(runes) => println!("{runes:?}"),
                None => println!("The page isn't finished, so Oxward can't save it."),
            }
        }
        Command::Recommended {
            champion,
            role,
            map,
        } => {
            let pages = perks::recommended(&client, champion, &role, map).await?;
            if pages.is_empty() {
                println!("League recommends nothing here.");
            }
            for page in &pages {
                println!("{}", recommended_line(page));
            }
        }
        Command::Test => {
            let styles: Vec<Style> = client.get(STYLES_PATH).await?;
            let Some(page) = test_page(&styles) else {
                eprintln!("error: no rune style of the client comes with default runes");
                return Ok(ExitCode::FAILURE);
            };
            let imported = perks::import(&client, &page).await.inspect_err(|_| {
                eprintln!("The test page was not added. Oxward's earlier page may be gone.");
            })?;
            match imported {
                Imported::Created => println!("Added the page \"Oxward: test\"."),
                Imported::Replaced => println!("Replaced Oxward's page with \"Oxward: test\"."),
                Imported::NoRoom => {
                    eprintln!("error: no room for one more rune page; nothing was changed");
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        Command::Remove => match perks::remove_own(&client).await? {
            0 => println!("There is no Oxward page to remove."),
            count => println!("Removed {count} Oxward page(s)."),
        },
    }
    Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn main() -> ExitCode {
    let Some(command) = parse(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(command).await {
        Ok(code) => code,
        // No lockfile, or one that a crashed client left behind. A certificate
        // problem is something else and keeps its own message.
        Err(e @ (Error::NotRunning(_) | Error::Http(_))) if !e.is_certificate_problem() => {
            eprintln!("error: cannot reach the League client; start it, log in and try again");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn parsed(args: &[&str]) -> Option<Command> {
        parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn takes_exactly_one_command() {
        assert_eq!(parsed(&["list"]), Some(Command::List));
        assert_eq!(parsed(&["current"]), Some(Command::Current));
        assert_eq!(parsed(&["test"]), Some(Command::Test));
        assert_eq!(parsed(&["remove"]), Some(Command::Remove));
        assert_eq!(parsed(&[]), None);
        assert_eq!(parsed(&["delete"]), None);
        assert_eq!(parsed(&["remove", "all"]), None);

        let ahri = Command::Recommended {
            champion: 103,
            role: "middle".to_owned(),
            map: 11,
        };
        assert_eq!(parsed(&["recommended", "103", "middle", "11"]), Some(ahri));
        assert_eq!(parsed(&["recommended", "Ahri", "middle", "11"]), None);
        assert_eq!(parsed(&["recommended", "103"]), None);
    }

    fn page_from(styles: Value) -> Option<Value> {
        let styles: Vec<Style> = serde_json::from_value(styles).unwrap();
        test_page(&styles).map(|page| serde_json::to_value(page).unwrap())
    }

    #[test]
    fn the_test_page_comes_from_the_first_style_with_defaults() {
        let unusable = json!([
            {},
            {"id": null, "defaultSubStyle": null, "defaultPerks": null},
            {"id": 1, "defaultSubStyle": 0, "defaultPerks": [1]},
            {"id": 2, "defaultSubStyle": 3, "defaultPerks": []},
            {"id": 0, "defaultSubStyle": 3, "defaultPerks": [1]},
            {"defaultSubStyle": 3, "defaultPerks": [1]},
        ]);
        assert_eq!(page_from(unusable.clone()), None);

        let mut styles = unusable.as_array().unwrap().clone();
        styles.push(json!({"id": 10, "defaultSubStyle": 20, "defaultPerks": [5, 6]}));
        styles.push(json!({"id": 30, "defaultSubStyle": 10, "defaultPerks": [7]}));
        assert_eq!(
            page_from(Value::Array(styles)),
            Some(json!({
                "name": "Oxward: test",
                "primaryStyleId": 10,
                "subStyleId": 20,
                "selectedPerkIds": [5, 6],
                "current": true,
            }))
        );
    }

    #[test]
    fn a_recommended_page_that_is_not_complete_says_so() {
        let page = |sub: i64| -> RecommendedPage {
            serde_json::from_value(json!({
                "position": "MIDDLE", "primaryPerkStyleId": 1, "secondaryPerkStyleId": sub,
                "perks": [{"id": 1, "name": "One"}, {"id": 2, "name": "Two"}],
            }))
            .unwrap()
        };
        assert_eq!(recommended_line(&page(2)), "MIDDLE: One, Two");
        assert_eq!(
            recommended_line(&page(0)),
            "MIDDLE: One, Two (not complete, so Oxward leaves it out)"
        );
    }

    #[test]
    fn a_line_says_whether_a_page_can_change_and_is_ours() {
        let page = |name: &str, editable| Page {
            id: 1,
            name: name.to_owned(),
            is_editable: editable,
            is_deletable: editable,
            ..Page::default()
        };
        assert_eq!(line(&page("Precision", false)), "Precision (not editable)");
        assert_eq!(line(&page("Mine", true)), "Mine (editable)");
        assert_eq!(
            line(&page("Oxward: test", true)),
            "Oxward: test (editable, Oxward's)"
        );
    }
}
