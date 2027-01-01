//! The rune pages in champ select: a line to save the page that is selected in
//! the client and to put the saved one back, and under it the pages that
//! League recommends.

use std::fmt::Write as _;

use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, FontSelection, Layout, RichText, Ui};

use crate::format;
use crate::model::{Command, RecommendedPage, RuneFailure, RuneLine, RuneStatus, Suggested};
use crate::style;

/// How many pages League nearly always recommends. Their place is kept free
/// while the client hasn't answered, so that the list under them doesn't jump
/// with every champion you hover.
const USUAL_PAGES: usize = 3;

/// `Runes for Ahri`, with the buttons for them on the right, a line under it
/// when something went wrong, and then the recommended pages.
pub fn show(ui: &mut Ui, runes: &RuneLine) -> Option<Command> {
    let colors = style::colors(ui);
    let RuneLine {
        champion,
        saved,
        recommended,
        status,
    } = runes;
    let name = &champion.name;
    let mut command = None;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(*status != RuneStatus::Busy, |ui| {
                // Named differently once there is a page to lose.
                let (save, hint) = if *saved {
                    (
                        "Replace saved",
                        format!(
                            "Save the page selected in the client for {name}, \
                             in place of the one saved before"
                        ),
                    )
                } else {
                    (
                        "Save current",
                        format!("Save the page selected in the client for {name}"),
                    )
                };
                if ui.button(save).on_hover_text(hint).clicked() {
                    command = Some(Command::SaveRunes(champion.id));
                }
                if *saved
                    && ui
                        .button("Import")
                        .on_hover_text(import_hint("the saved page"))
                        .clicked()
                {
                    command = Some(Command::ImportRunes(champion.id));
                }
            });
            let text = match status {
                RuneStatus::Saved => RichText::new(format!("Saved for {name}")).color(colors.win),
                RuneStatus::Imported => {
                    RichText::new(format!("Imported for {name}")).color(colors.win)
                }
                RuneStatus::Idle | RuneStatus::Busy | RuneStatus::Failed(_) => {
                    RichText::new(format!("Runes for {name}")).weak()
                }
            };
            // What is left of the line, for a long name in a narrow window.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(text).truncate());
            });
        });
    });
    if let RuneStatus::Failed(why) = status {
        ui.label(RichText::new(failure(*why)).color(colors.loss).small());
    }
    // Drawn whatever was clicked above.
    let busy = *status == RuneStatus::Busy;
    let import = recommended_pages(ui, recommended.as_deref(), busy);
    command.or(import)
}

fn import_hint(page: &str) -> String {
    format!(
        "Put {page} into the client and select it. It takes the place of \
         Oxward's earlier page; your own pages stay as they are."
    )
}

/// A row per page, or the empty place for them while `pages` is `None`.
fn recommended_pages(
    ui: &mut Ui,
    pages: Option<&[RecommendedPage]>,
    busy: bool,
) -> Option<Command> {
    if pages.is_some_and(<[_]>::is_empty) {
        return None;
    }
    ui.label(RichText::new("Recommended by League").weak().small());
    let Some(pages) = pages else {
        // Rows that can't be seen, so this is as high as the real ones.
        ui.scope(|ui| {
            ui.set_invisible();
            for _ in 0..USUAL_PAGES {
                page_row(ui, Row::default(), busy);
            }
        });
        return None;
    };
    let mut command = None;
    for page in pages {
        let row = Row {
            keystone: page.keystone(),
            about: about(page, pages),
            runes: all_runes(page),
            suggested: page.suggested.map(|why| reason(page, why, pages)),
        };
        if page_row(ui, row, busy) {
            command = Some(Command::ImportRecommended(page.id));
        }
    }
    command
}

/// The texts on the row of a page.
#[derive(Default)]
struct Row<'a> {
    keystone: &'a str,
    /// What comes after the keystone.
    about: String,
    /// Everything on the page, as hover text.
    runes: String,
    /// Why this is the page to suggest, if it is, as hover text.
    suggested: Option<String>,
}

/// Draws the row, with a button to import the page. Says whether that was
/// clicked.
fn page_row(ui: &mut Ui, row: Row, busy: bool) -> bool {
    let Row {
        keystone,
        about,
        runes,
        suggested,
    } = row;
    // One text, so that it wraps as one in a narrow window.
    let mut text = LayoutJob::default();
    for part in [
        RichText::new(format!("{keystone} ")),
        RichText::new(format!("· {about}")).weak(),
    ] {
        part.append_to(&mut text, ui.style(), FontSelection::Default, Align::Center);
    }
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            let button = ui
                .add_enabled(!busy, egui::Button::new("Import").small())
                .on_hover_text(import_hint("this page"));
            if let Some(why) = suggested {
                let mark = RichText::new("Suggested")
                    .color(style::colors(ui).accent)
                    .small();
                // Halfway the button: small letters at the top of the row
                // look out of line with the rest of it.
                let size = egui::vec2(ui.available_width(), button.rect.height());
                ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                    ui.label(mark).on_hover_text(why);
                });
            }
            ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                ui.add(egui::Label::new(text).wrap()).on_hover_text(runes);
            });
            button.clicked()
        })
        .inner
    })
    .inner
}

/// `2 of League's 3 pages use Electrocute.`
fn reason(page: &RecommendedPage, why: Suggested, pages: &[RecommendedPage]) -> String {
    // The rest on screen is for another role.
    let counted = if why.of < pages.len() {
        " for your role"
    } else {
        ""
    };
    format!(
        "{} of League's {} pages{counted} use {}.",
        why.pages,
        why.of,
        page.keystone()
    )
}

/// Every rune and stat shard on the page.
fn names(page: &RecommendedPage) -> impl Iterator<Item = &str> {
    page.runes().chain(page.shards.iter().map(String::as_str))
}

/// `Domination + Sorcery`, then `(mid)` when that isn't your role, and `with
/// Cosmic Insight` when that is how it differs from another of `pages`: two can
/// have the same keystone and trees.
fn about(page: &RecommendedPage, pages: &[RecommendedPage]) -> String {
    let mut about = format!("{} + {}", page.main.name, page.second.name);
    if let Some(role) = &page.role {
        let _ = write!(about, " ({})", format::position(role).to_lowercase());
    }
    let looks_like = |other: &&RecommendedPage| {
        other.id != page.id
            && other.role == page.role
            && other.keystone() == page.keystone()
            && other.main.name == page.main.name
            && other.second.name == page.second.name
    };
    let alike: Vec<_> = pages.iter().filter(looks_like).collect();
    let own: Vec<&str> = names(page)
        .filter(|name| alike.iter().any(|other| !names(other).any(|n| n == *name)))
        .collect();
    if !own.is_empty() {
        let _ = write!(about, " with {}", own.join(", "));
    }
    about
}

/// Everything on the page, a line per tree and one for the stat shards.
fn all_runes(page: &RecommendedPage) -> String {
    let RecommendedPage {
        main,
        second,
        shards,
        ..
    } = page;
    format!(
        "{}: {}\n{}: {}\nShards: {}",
        main.name,
        main.runes.join(", "),
        second.name,
        second.runes.join(", "),
        shards.join(", ")
    )
}

fn failure(why: RuneFailure) -> &'static str {
    match why {
        RuneFailure::NotRead => "Not saved: the client didn't say which page is selected.",
        RuneFailure::Unfinished => "Not saved: the selected page isn't finished.",
        RuneFailure::NotSaved => {
            "Not saved: runes.toml can't be read or written. See Oxward's log."
        }
        RuneFailure::NoRoom => "Not imported: no room for one more page. Delete one in the client.",
        RuneFailure::NotImported => {
            "Not imported: the client refused the page or didn't answer. Try again."
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crate::model::{Ally, ChampSelect, Champion, Position, RuneTree, Snapshot, Timer};
    use crate::settings::Theme;
    use crate::testing;
    use crate::textures::Textures;
    use crate::window;

    use super::*;

    /// A champ select without any players in it.
    fn champ_select() -> Snapshot {
        Snapshot {
            champ_select: Some(ChampSelect {
                queue: None,
                timer: Timer {
                    phase: "BAN_PICK".into(),
                    left: Duration::from_secs(20),
                    at: Instant::now(),
                },
                my_bans: vec![],
                their_bans: vec![],
                allies: vec![],
                enemies: vec![],
            }),
            ..Snapshot::default()
        }
    }

    fn with_runes(name: &str, saved: bool, status: RuneStatus) -> Snapshot {
        Snapshot {
            runes: Some(RuneLine {
                champion: Champion {
                    id: 103,
                    name: name.to_owned(),
                },
                saved,
                recommended: Some(vec![]),
                status,
            }),
            ..champ_select()
        }
    }

    /// What clicking on the text `on` asks the app shell to do.
    fn click(snapshot: &Snapshot, on: &str) -> Option<Command> {
        click_nth(snapshot, on, 0)
    }

    /// [`click`] on one of several texts that are the same, from the top.
    fn click_nth(snapshot: &Snapshot, on: &str, nth: usize) -> Option<Command> {
        let press = |pressed| {
            move |pos| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            }
        };
        point_at(snapshot, on, nth, &[&press(true), &press(false)]).0
    }

    /// The texts on screen while the pointer is on the text `on`.
    fn hover(snapshot: &Snapshot, on: &str) -> Vec<String> {
        // The tooltip takes a few frames.
        let stay: &dyn Fn(egui::Pos2) -> egui::Event = &|pos| egui::Event::PointerMoved(pos);
        point_at(snapshot, on, 0, &[stay; 3]).1
    }

    /// Moves the pointer to the `nth` text that says `on`, and then does
    /// `events` there, one per frame. Returns what that asks the app shell to
    /// do, and the texts on screen at the end.
    fn point_at(
        snapshot: &Snapshot,
        on: &str,
        nth: usize,
        events: &[&dyn Fn(egui::Pos2) -> egui::Event],
    ) -> (Option<Command>, Vec<String>) {
        let size = [380.0, 640.0];
        let mut places: Vec<_> = testing::draw(snapshot, size, 1.0)
            .texts
            .into_iter()
            .filter(|t| t.text == on)
            .map(|t| t.place)
            .collect();
        places.sort_by(|a, b| a.top.total_cmp(&b.top));
        let place = *places.get(nth).unwrap_or_else(|| panic!("{on} {nth}"));
        let pos = egui::pos2(
            f32::midpoint(place.left, place.right),
            f32::midpoint(place.top, place.bottom),
        );
        let ctx = egui::Context::default();
        style::apply(&ctx, Theme::Dark);
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let mut textures = Textures::default();
        let mut asked = None;
        let mut drawn = testing::Drawn::default();
        // The first frames lay everything out.
        let frames = [vec![], vec![], vec![egui::Event::PointerMoved(pos)]]
            .into_iter()
            .chain(events.iter().map(|event| vec![event(pos)]));
        for (time, events) in (0..).zip(frames) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                // A button held for most of a second isn't clicked.
                time: Some(f64::from(time) * 0.1),
                events,
                ..egui::RawInput::default()
            };
            let output = ctx.run_ui(input, |ui| {
                let no_settings = None::<fn(&mut Ui)>;
                let clicks =
                    window::contents(ui, snapshot, &mut textures, Instant::now(), no_settings);
                asked = asked.or(clicks.command);
            });
            drawn.texts.clear();
            for clipped in &output.shapes {
                testing::collect(&clipped.shape, clipped.clip_rect, &mut drawn);
            }
            output.drop_without_applying_deltas();
        }
        (asked, drawn.texts.into_iter().map(|t| t.text).collect())
    }

    #[test]
    fn the_rune_buttons_ask_for_the_champion_they_name() {
        let first = with_runes("Ahri", false, RuneStatus::Idle);
        assert_eq!(click(&first, "Save current"), Some(Command::SaveRunes(103)));
        assert_eq!(click(&first, "Runes for Ahri"), None);

        let saved = with_runes("Ahri", true, RuneStatus::Idle);
        assert_eq!(click(&saved, "Import"), Some(Command::ImportRunes(103)));
        assert_eq!(
            click(&saved, "Replace saved"),
            Some(Command::SaveRunes(103))
        );

        // One at a time.
        let busy = with_runes("Ahri", true, RuneStatus::Busy);
        assert_eq!(click(&busy, "Import"), None);
        assert_eq!(click(&busy, "Replace saved"), None);
    }

    #[test]
    fn the_rune_line_says_how_the_click_ended() {
        let shown = |saved, status| -> Vec<String> {
            let snapshot = with_runes("Ahri", saved, status);
            let drawn = testing::draw(&snapshot, [560.0, 720.0], 1.0);
            drawn.texts.into_iter().map(|t| t.text).collect()
        };
        let has = |texts: &[String], text: &str| texts.iter().any(|t| t == text);

        let idle = shown(false, RuneStatus::Idle);
        assert!(
            has(&idle, "Runes for Ahri") && !has(&idle, "Import"),
            "{idle:?}"
        );
        assert!(has(&shown(true, RuneStatus::Saved), "Saved for Ahri"));
        assert!(has(&shown(true, RuneStatus::Imported), "Imported for Ahri"));
        let failed = shown(true, RuneStatus::Failed(RuneFailure::NoRoom));
        assert!(has(&failed, failure(RuneFailure::NoRoom)), "{failed:?}");
        assert!(has(&failed, "Import"), "to try again: {failed:?}");
    }

    fn tree(name: &str, runes: &[&str]) -> RuneTree {
        RuneTree {
            name: name.to_owned(),
            runes: runes.iter().map(|&rune| rune.to_owned()).collect(),
        }
    }

    fn page(id: u64, keystone: &str) -> RecommendedPage {
        RecommendedPage {
            id,
            role: None,
            suggested: None,
            main: tree("Domination", &[keystone, "Cheap Shot", "Grisly Mementos"]),
            second: tree("Sorcery", &["Manaflow Band", "Scorch"]),
            shards: tree("", &["Attack Speed", "Adaptive Force", "Health"]).runes,
        }
    }

    fn with_recommended(saved: bool, pages: Option<Vec<RecommendedPage>>) -> Snapshot {
        let mut snapshot = with_runes("Ahri", saved, RuneStatus::Idle);
        snapshot.runes.as_mut().unwrap().recommended = pages;
        // Something under the runes.
        snapshot.champ_select.as_mut().unwrap().allies = vec![Ally::default()];
        snapshot
    }

    #[test]
    fn a_page_says_what_sets_it_apart() {
        let abouts = |pages: &[RecommendedPage]| -> Vec<String> {
            pages.iter().map(|page| about(page, pages)).collect()
        };
        let plain = page(1, "Electrocute");
        assert_eq!(plain.keystone(), "Electrocute");
        assert_eq!(
            abouts(&[plain.clone(), page(2, "Dark Harvest")]),
            ["Domination + Sorcery", "Domination + Sorcery"]
        );

        // Pages that would look the same name the rune that is different.
        let mut other = page(2, "Electrocute");
        other.second.runes[1] = "Transcendence".into();
        assert_eq!(
            abouts(&[plain.clone(), other, page(3, "Dark Harvest")]),
            [
                "Domination + Sorcery with Scorch",
                "Domination + Sorcery with Transcendence",
                "Domination + Sorcery",
            ]
        );
        // Also when that is only a stat shard.
        let mut shard = page(2, "Electrocute");
        shard.shards[2] = "Tenacity".into();
        assert_eq!(
            abouts(&[plain.clone(), shard]),
            [
                "Domination + Sorcery with Health",
                "Domination + Sorcery with Tenacity",
            ]
        );

        // For another role than yours, which is enough to tell them apart.
        let mut support = page(2, "Electrocute");
        support.role = Some(Position::Support);
        support.second.runes[1] = "Transcendence".into();
        assert_eq!(
            abouts(&[plain, support]),
            ["Domination + Sorcery", "Domination + Sorcery (support)"]
        );
    }

    #[test]
    fn a_suggested_page_says_so_and_why() {
        let mut pages = vec![
            page(1, "Electrocute"),
            page(2, "Dark Harvest"),
            page(3, "Dark Harvest"),
        ];
        let places = |pages: &[RecommendedPage], text: &str| -> Vec<testing::Place> {
            let snapshot = with_recommended(false, Some(pages.to_vec()));
            let drawn = testing::draw(&snapshot, [560.0, 720.0], 1.0);
            let texts = drawn.texts.iter().filter(|t| t.text == text);
            texts.map(|t| t.place).collect()
        };
        assert_eq!(places(&pages, "Suggested"), []);

        pages[1].suggested = Some(Suggested { pages: 2, of: 3 });
        let marks = places(&pages, "Suggested");
        let mut buttons = places(&pages, "Import");
        buttons.sort_by(|a, b| a.top.total_cmp(&b.top));
        // On the second row, and nowhere else.
        assert_eq!(marks.len(), 1);
        let middle = |place: testing::Place| f32::midpoint(place.top, place.bottom);
        assert!(
            (middle(marks[0]) - middle(buttons[1])).abs() < 2.0,
            "{marks:?}, {buttons:?}"
        );

        let why = |pages: &[RecommendedPage], expected: &str| {
            let shown = hover(&with_recommended(false, Some(pages.to_vec())), "Suggested");
            assert!(shown.iter().any(|t| t == expected), "{shown:?}");
        };
        why(&pages, "2 of League's 3 pages use Dark Harvest.");
        // A page for another role is on screen, but doesn't count.
        pages[0].role = Some(Position::Top);
        pages[1].suggested = Some(Suggested { pages: 2, of: 2 });
        why(
            &pages,
            "2 of League's 2 pages for your role use Dark Harvest.",
        );
    }

    #[test]
    fn hovering_a_page_lists_all_its_runes() {
        let pages = vec![page(1, "Electrocute"), page(2, "Dark Harvest")];
        let runes = all_runes(&pages[1]);
        assert_eq!(
            runes,
            "Domination: Dark Harvest, Cheap Shot, Grisly Mementos\n\
             Sorcery: Manaflow Band, Scorch\n\
             Shards: Attack Speed, Adaptive Force, Health"
        );
        let snapshot = with_recommended(false, Some(pages));
        // The line breaks are no letters, so they aren't in what is drawn.
        let tooltip = runes.replace('\n', "");
        let shown = hover(&snapshot, "Dark Harvest · Domination + Sorcery");
        assert!(shown.contains(&tooltip), "{shown:?}");
        let shown = hover(&snapshot, "Recommended by League");
        assert!(!shown.contains(&tooltip), "{shown:?}");
    }

    #[test]
    fn every_recommended_page_has_a_button_of_its_own() {
        let pages = vec![page(7, "Electrocute"), page(8, "Dark Harvest")];
        let snapshot = with_recommended(true, Some(pages.clone()));
        let on = |nth| click_nth(&snapshot, "Import", nth);
        // The saved page stays on top.
        assert_eq!(on(0), Some(Command::ImportRunes(103)));
        assert_eq!(on(1), Some(Command::ImportRecommended(7)));
        assert_eq!(on(2), Some(Command::ImportRecommended(8)));
        // Nothing happens without that button.
        let text = "Electrocute · Domination + Sorcery";
        assert_eq!(click(&snapshot, text), None);

        // One at a time.
        let mut busy = with_recommended(false, Some(pages));
        busy.runes.as_mut().unwrap().status = RuneStatus::Busy;
        assert_eq!(click(&busy, "Import"), None);
    }

    /// The list under the pages would otherwise jump for every champion you
    /// hover.
    #[test]
    fn the_place_of_the_pages_is_kept_until_they_arrive() {
        let draw = |pages| testing::draw(&with_recommended(false, pages), [560.0, 720.0], 1.0);
        let top = |drawn: &testing::Drawn| {
            let ally = drawn.texts.iter().find(|t| t.text == "(hidden)");
            ally.expect("the ally").place.top
        };
        let three = ["Electrocute", "Dark Harvest", "Hail of Blades"];
        let three = (1..).zip(three).map(|(id, name)| page(id, name)).collect();

        let waiting = draw(None);
        let arrived = draw(Some(three));
        let nothing = draw(Some(vec![]));

        assert!(
            (top(&waiting) - top(&arrived)).abs() < 0.5,
            "{} and {}",
            top(&waiting),
            top(&arrived)
        );
        assert!(top(&nothing) < top(&waiting) - 30.0);
        let has = |drawn: &testing::Drawn, text| drawn.texts.iter().any(|t| t.text == text);
        let title = "Recommended by League";
        assert!(has(&waiting, title) && !has(&waiting, "Import"));
        assert!(has(&arrived, title) && has(&arrived, "Import"));
        assert!(!has(&nothing, title) && !has(&nothing, "Import"));
    }

    #[test]
    fn recommended_pages_fit_whatever_the_width() {
        // The longest there are: look-alikes, for another role, one of them
        // suggested.
        let long = |id, rune: &str| RecommendedPage {
            id,
            role: Some(Position::Support),
            suggested: (id == 1).then_some(Suggested { pages: 2, of: 3 }),
            main: tree("Resolve", &["Grasp of the Undying", "Shield Bash"]),
            second: tree("Inspiration", &[rune, "Biscuit Delivery"]),
            shards: vec![],
        };
        let pages = vec![
            long(1, "Jack Of All Trades"),
            long(2, "Approach Velocity"),
            page(3, "Electrocute"),
        ];
        let snapshot = with_recommended(true, Some(pages));
        // The narrowest window, the default one and something in between.
        for width in [320.0, 436.0, 560.0] {
            let drawn = testing::draw(&snapshot, [width, 720.0], 1.0);
            let wrong = drawn.misplaced();
            assert!(wrong.is_empty(), "{width}: {wrong:?}");
            let texts: Vec<&str> = drawn.texts.iter().map(|t| t.text.as_str()).collect();
            // On two lines if need be, but never cut off: the end says what is
            // different.
            for end in ["with Jack Of All Trades", "with Approach Velocity"] {
                assert!(texts.iter().any(|t| t.ends_with(end)), "{width}: {texts:?}");
            }
            let count = |text: &str| texts.iter().filter(|&&t| t == text).count();
            assert_eq!((count("Import"), count("Suggested")), (4, 1), "{width}");
        }
    }

    #[test]
    fn without_runes_to_act_on_there_are_no_buttons() {
        let snapshot = champ_select();
        let drawn = testing::draw(&snapshot, [380.0, 640.0], 1.0);
        for text in ["Save current", "Import", "Replace saved"] {
            assert!(!drawn.texts.iter().any(|t| t.text == text), "{text}");
        }
    }

    #[test]
    fn the_rune_line_fits_whatever_the_width_and_the_name() {
        // The names with the texts beside the buttons, and then the failures,
        // whose own line has no name in it.
        let mut cases = Vec::new();
        for name in ["Vi", "Nunu & Willump", "A champion with a very long name"] {
            cases.push((name, RuneStatus::Idle));
            cases.push((name, RuneStatus::Imported));
        }
        cases.push(("Ahri", RuneStatus::Saved));
        for why in [
            RuneFailure::NotRead,
            RuneFailure::Unfinished,
            RuneFailure::NotSaved,
            RuneFailure::NoRoom,
            RuneFailure::NotImported,
        ] {
            cases.push(("Ahri", RuneStatus::Failed(why)));
        }
        for (name, status) in cases {
            // The narrowest window and the default one.
            for width in [320.0, 560.0] {
                let drawn = testing::draw(&with_runes(name, true, status), [width, 640.0], 1.0);
                let wrong = drawn.misplaced();
                assert!(wrong.is_empty(), "{name}, {width}, {status:?}: {wrong:?}");
                // Cutting the name off is fine, the buttons never.
                for button in ["Import", "Replace saved"] {
                    assert!(drawn.texts.iter().any(|t| t.text == button), "{button}");
                }
            }
        }
    }
}
