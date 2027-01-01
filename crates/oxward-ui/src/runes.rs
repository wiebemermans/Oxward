//! The rune pages in champ select, as one list: those League recommends, and
//! under them the one you saved, with the button to save one.

use std::fmt::Write as _;

use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Color32, FontSelection, Layout, Response, RichText, Ui};

use crate::format;
use crate::model::{
    Champion, Command, OwnPage, Position, RecommendedPage, RuneFailure, RuneList, RuneNames,
    RuneStatus, Suggested,
};
use crate::style;

/// How many pages League nearly always recommends. Their place is kept free
/// while the client hasn't answered, so that what is under them doesn't jump
/// with every champion you hover.
const USUAL_PAGES: usize = 3;

/// The list, with a line under it when something went wrong.
pub fn show(ui: &mut Ui, runes: &RuneList) -> Option<Command> {
    let RuneList {
        champion,
        recommended,
        own,
        status,
    } = runes;
    let pages = recommended.as_deref();
    let busy = *status == RuneStatus::Busy;
    title(ui, &champion.name, *status, pages);
    // All rows are drawn, whatever was clicked.
    let import = recommended_rows(ui, &champion.name, pages, busy);
    let own = own_row(ui, champion, own, pages.unwrap_or_default(), busy);
    if let RuneStatus::Failed(why) = status {
        let colors = style::colors(ui);
        ui.label(RichText::new(failure(*why)).color(colors.loss).small());
    }
    import.or(own)
}

/// `Runes for Ahri`, or how the last click ended. On the right whose the pages
/// under it are, if there are any.
fn title(ui: &mut Ui, champion: &str, status: RuneStatus, pages: Option<&[RecommendedPage]>) {
    let done = |text: &str| {
        let text = format!("{text} for {champion}");
        RichText::new(text).color(style::colors(ui).win)
    };
    let text = match status {
        RuneStatus::Saved => done("Saved"),
        RuneStatus::AlreadySaved => done("Already saved"),
        RuneStatus::Imported => done("Imported"),
        RuneStatus::Idle | RuneStatus::Busy | RuneStatus::Failed(_) => {
            RichText::new(format!("Runes for {champion}")).weak()
        }
    };
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pages.is_none_or(|pages| !pages.is_empty()) {
                ui.label(RichText::new("Recommended by League").weak().small());
            }
            // What is left of the line, for a long name in a narrow window.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(text).truncate());
            });
        });
    });
}

/// A row per page, or the empty place for them while `pages` is `None`.
fn recommended_rows(
    ui: &mut Ui,
    champion: &str,
    pages: Option<&[RecommendedPage]>,
    busy: bool,
) -> Option<Command> {
    let Some(pages) = pages else {
        // Rows that can't be seen, so this is as high as the real ones.
        ui.scope(|ui| {
            ui.set_invisible();
            for _ in 0..USUAL_PAGES {
                row(ui, vec![" ".into()], None, |ui| {
                    button(ui, "Import", String::new(), busy)
                });
            }
        });
        return None;
    };
    let colors = style::colors(ui);
    let mut command = None;
    for page in pages {
        let others = pages
            .iter()
            .filter(|other| other.id != page.id && other.role == page.role)
            .map(|other| &other.names);
        let text = named(&page.names, &about(&page.names, page.role.as_ref(), others));
        let clicked = row(ui, text, Some(all_runes(&page.names)), |ui| {
            let import = button(ui, "Import", import_hint("this page"), busy);
            if page.yours {
                let hint = format!("The page you saved for {champion}.");
                mark(ui, &import, "Yours", colors.win, hint);
            }
            if let Some(why) = page.suggested {
                let hint = reason(page, why, pages);
                mark(ui, &import, "Suggested", colors.accent, hint);
            }
            import.clicked()
        });
        if clicked {
            command = Some(Command::ImportRecommended(page.id));
        }
    }
    command
}

/// The page you saved, which is always the last row, also when there is none:
/// that shows what the button to save one is for.
fn own_row(
    ui: &mut Ui,
    champion: &Champion,
    own: &OwnPage,
    recommended: &[RecommendedPage],
    busy: bool,
) -> Option<Command> {
    let grey = |text: &str| RichText::new(text).weak();
    let (text, hover) = match own {
        OwnPage::Missing => (vec![grey("Your page: none yet")], None),
        OwnPage::Recommended => (vec![grey("Your page: marked above")], None),
        OwnPage::Unnamed => (vec![grey("Your page: saved")], None),
        OwnPage::Other(names) => {
            let others = recommended.iter().map(|page| &page.names);
            let mut text = vec![grey("Your page: ")];
            text.extend(named(names, &about(names, None, others)));
            (text, Some(all_runes(names)))
        }
    };
    let hint = format!("Save the page selected in the client for {}", champion.name);
    // Named differently once there is a page to lose.
    let (save, hint) = if *own == OwnPage::Missing {
        ("Save current", hint)
    } else {
        (
            "Replace",
            format!("{hint}, in place of the one saved before"),
        )
    };
    row(ui, text, hover, |ui| {
        let has_own_button = matches!(own, OwnPage::Other(_) | OwnPage::Unnamed);
        let import =
            has_own_button && button(ui, "Import", import_hint("the saved page"), busy).clicked();
        let save = button(ui, save, hint, busy).clicked();
        if import {
            Some(Command::ImportRunes(champion.id))
        } else {
            save.then_some(Command::SaveRunes(champion.id))
        }
    })
}

/// One row of the list: `text` on the left, with `hover` as its hover text, and
/// from the right edge what `right` adds.
fn row<R>(
    ui: &mut Ui,
    text: Vec<RichText>,
    hover: Option<String>,
    right: impl FnOnce(&mut Ui) -> R,
) -> R {
    // One text, so that it wraps as one in a narrow window.
    let mut job = LayoutJob::default();
    for part in text {
        part.append_to(&mut job, ui.style(), FontSelection::Default, Align::Center);
    }
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            let right = right(ui);
            ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                let label = ui.add(egui::Label::new(job).wrap());
                if let Some(hover) = hover {
                    label.on_hover_text(hover);
                }
            });
            right
        })
        .inner
    })
    .inner
}

fn button(ui: &mut Ui, text: &str, hint: String, busy: bool) -> Response {
    ui.add_enabled(!busy, egui::Button::new(text).small())
        .on_hover_text(hint)
}

/// A word about a page, in front of `button`.
fn mark(ui: &mut Ui, button: &Response, text: &str, color: Color32, hint: String) {
    // Halfway the button: small letters at the top of the row look out of line
    // with the rest of it.
    let size = egui::vec2(ui.available_width(), button.rect.height());
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.label(RichText::new(text).color(color).small())
            .on_hover_text(hint);
    });
}

fn import_hint(page: &str) -> String {
    format!(
        "Put {page} into the client and select it. It takes the place of \
         Oxward's earlier page; your own pages stay as they are."
    )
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
        page.names.keystone()
    )
}

/// The keystone, and in grey what else there is to say.
fn named(names: &RuneNames, about: &str) -> Vec<RichText> {
    vec![
        RichText::new(format!("{} ", names.keystone())),
        RichText::new(format!("· {about}")).weak(),
    ]
}

/// `Domination + Sorcery`, then `(mid)` for a `role`, and `with Cosmic Insight`
/// when that is how the page differs from one of `others`: two can have the
/// same keystone and trees.
fn about<'a>(
    names: &RuneNames,
    role: Option<&Position>,
    others: impl Iterator<Item = &'a RuneNames>,
) -> String {
    let mut about = format!("{} + {}", names.main.name, names.second.name);
    if let Some(role) = role {
        let _ = write!(about, " ({})", format::position(role).to_lowercase());
    }
    let looks_the_same = |other: &&RuneNames| {
        other.keystone() == names.keystone()
            && other.main.name == names.main.name
            && other.second.name == names.second.name
    };
    let mut different: Vec<&str> = Vec::new();
    for other in others.filter(looks_the_same) {
        let runes = names
            .runes()
            .filter(|rune| !other.runes().any(|r| r == *rune));
        // The same shard can be on a page twice, so for those the place counts.
        let shards = names.shards.iter().enumerate();
        let shards = shards
            .filter(|(place, shard)| other.shards.get(*place) != Some(*shard))
            .map(|(_, shard)| shard.as_str());
        for name in runes.chain(shards) {
            if !different.contains(&name) {
                different.push(name);
            }
        }
    }
    if let Some((first, rest)) = different.split_first() {
        let _ = write!(about, " with {first}");
        if !rest.is_empty() {
            let _ = write!(about, " and {} more", rest.len());
        }
    }
    about
}

/// Everything on the page, a line per tree and one for the stat shards.
fn all_runes(names: &RuneNames) -> String {
    let RuneNames {
        main,
        second,
        shards,
    } = names;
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

    use crate::model::{Ally, ChampSelect, RuneTree, Snapshot, Timer};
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

    fn tree(name: &str, runes: &[&str]) -> RuneTree {
        RuneTree {
            name: name.to_owned(),
            runes: runes.iter().map(|&rune| rune.to_owned()).collect(),
        }
    }

    fn names(keystone: &str) -> RuneNames {
        RuneNames {
            main: tree("Domination", &[keystone, "Cheap Shot", "Grisly Mementos"]),
            second: tree("Sorcery", &["Manaflow Band", "Scorch"]),
            shards: tree("", &["Adaptive Force", "Adaptive Force", "Health"]).runes,
        }
    }

    fn page(id: u64, keystone: &str) -> RecommendedPage {
        RecommendedPage {
            id,
            role: None,
            suggested: None,
            yours: false,
            names: names(keystone),
        }
    }

    /// The list for Ahri, with something under it.
    fn with(own: OwnPage, recommended: Option<Vec<RecommendedPage>>) -> Snapshot {
        let mut snapshot = champ_select();
        snapshot.runes = Some(RuneList {
            champion: Champion {
                id: 103,
                name: "Ahri".to_owned(),
            },
            recommended,
            own,
            status: RuneStatus::Idle,
        });
        snapshot.champ_select.as_mut().unwrap().allies = vec![Ally::default()];
        snapshot
    }

    fn with_status(mut snapshot: Snapshot, status: RuneStatus) -> Snapshot {
        snapshot.runes.as_mut().unwrap().status = status;
        snapshot
    }

    fn own(keystone: &str) -> OwnPage {
        OwnPage::Other(names(keystone))
    }

    /// Every text on screen, in the default window.
    fn texts(snapshot: &Snapshot) -> Vec<String> {
        let drawn = testing::draw(snapshot, [560.0, 720.0], 1.0);
        drawn.texts.into_iter().map(|t| t.text).collect()
    }

    fn count(texts: &[String], text: &str) -> usize {
        texts.iter().filter(|t| *t == text).count()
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
    fn your_row_is_always_there_with_the_buttons_it_needs() {
        let pages = vec![page(7, "Electrocute"), page(8, "Dark Harvest")];
        let list = |own, pages: &[RecommendedPage]| with(own, Some(pages.to_vec()));
        let buttons = |snapshot: &Snapshot| {
            let texts = texts(snapshot);
            ["Import", "Replace", "Save current"].map(|button| count(&texts, button))
        };

        let none = list(OwnPage::Missing, &pages);
        assert_eq!(count(&texts(&none), "Your page: none yet"), 1);
        assert_eq!(buttons(&none), [2, 0, 1]);
        assert_eq!(click(&none, "Save current"), Some(Command::SaveRunes(103)));

        let other = list(own("Hail of Blades"), &pages);
        let text = "Your page: Hail of Blades · Domination + Sorcery";
        assert_eq!(count(&texts(&other), text), 1);
        assert_eq!(buttons(&other), [3, 1, 0]);
        assert_eq!(click(&other, "Replace"), Some(Command::SaveRunes(103)));

        let unnamed = list(OwnPage::Unnamed, &pages);
        assert_eq!(count(&texts(&unnamed), "Your page: saved"), 1);
        assert_eq!(buttons(&unnamed), [3, 1, 0]);

        // On a map that League recommends nothing for, it is the only row.
        let alone = list(own("Hail of Blades"), &[]);
        assert_eq!(buttons(&alone), [1, 1, 0]);
        assert_eq!(count(&texts(&alone), "Recommended by League"), 0);
        assert_eq!(click(&alone, "Import"), Some(Command::ImportRunes(103)));
    }

    #[test]
    fn a_page_you_saved_that_league_recommends_is_there_once() {
        let mut pages = vec![page(7, "Electrocute"), page(8, "Dark Harvest")];
        pages[1].yours = true;
        pages[1].suggested = Some(Suggested { pages: 2, of: 3 });
        let snapshot = with(OwnPage::Recommended, Some(pages));
        let texts = texts(&snapshot);
        for (text, times) in [
            ("Dark Harvest · Domination + Sorcery", 1),
            ("Yours", 1),
            ("Suggested", 1),
            ("Your page: marked above", 1),
            // Its button is that of League's row.
            ("Import", 2),
            ("Replace", 1),
        ] {
            assert_eq!(count(&texts, text), times, "{text} in {texts:?}");
        }
        let shown = hover(&snapshot, "Yours");
        assert_eq!(
            count(&shown, "The page you saved for Ahri."),
            1,
            "{shown:?}"
        );
    }

    #[test]
    fn every_page_has_a_button_of_its_own() {
        let pages = vec![page(7, "Electrocute"), page(8, "Dark Harvest")];
        let snapshot = with(own("Hail of Blades"), Some(pages));
        let on = |nth| click_nth(&snapshot, "Import", nth);
        assert_eq!(on(0), Some(Command::ImportRecommended(7)));
        assert_eq!(on(1), Some(Command::ImportRecommended(8)));
        // Yours comes last.
        assert_eq!(on(2), Some(Command::ImportRunes(103)));
        // Nothing happens without a button.
        for text in [
            "Runes for Ahri",
            "Electrocute · Domination + Sorcery",
            "Your page: Hail of Blades · Domination + Sorcery",
        ] {
            assert_eq!(click(&snapshot, text), None, "{text}");
        }

        // One at a time.
        let busy = with_status(snapshot, RuneStatus::Busy);
        for nth in 0..3 {
            assert_eq!(click_nth(&busy, "Import", nth), None);
        }
        assert_eq!(click(&busy, "Replace"), None);
    }

    #[test]
    fn the_title_says_how_the_click_ended() {
        let shown = |status| {
            let pages = Some(vec![page(7, "Electrocute")]);
            texts(&with_status(with(own("Dark Harvest"), pages), status))
        };
        for (status, text) in [
            (RuneStatus::Idle, "Runes for Ahri"),
            (RuneStatus::Saved, "Saved for Ahri"),
            (RuneStatus::AlreadySaved, "Already saved for Ahri"),
            (RuneStatus::Imported, "Imported for Ahri"),
        ] {
            assert_eq!(count(&shown(status), text), 1, "{status:?}");
        }
        let failed = shown(RuneStatus::Failed(RuneFailure::NoRoom));
        assert_eq!(count(&failed, failure(RuneFailure::NoRoom)), 1);
        // To try again.
        assert_eq!(count(&failed, "Import"), 2, "{failed:?}");
    }

    #[test]
    fn a_page_says_what_sets_it_apart() {
        let about_first = |pages: &[&RuneNames]| about(pages[0], None, pages[1..].iter().copied());
        let plain = names("Electrocute");
        assert_eq!(plain.keystone(), "Electrocute");
        assert_eq!(
            about_first(&[&plain, &names("Dark Harvest")]),
            "Domination + Sorcery"
        );

        // Pages that would look the same name the rune that is different.
        let mut other = names("Electrocute");
        other.second.runes[1] = "Transcendence".into();
        let (one, two) = (
            about_first(&[&plain, &other]),
            about_first(&[&other, &plain]),
        );
        assert_eq!(one, "Domination + Sorcery with Scorch");
        assert_eq!(two, "Domination + Sorcery with Transcendence");

        // Also when that is only a stat shard, or how often one is there.
        let mut shard = names("Electrocute");
        shard.shards[0] = "Attack Speed".into();
        let (one, two) = (
            about_first(&[&plain, &shard]),
            about_first(&[&shard, &plain]),
        );
        assert_eq!(one, "Domination + Sorcery with Adaptive Force");
        assert_eq!(two, "Domination + Sorcery with Attack Speed");

        // More would be too long for a row.
        other.main.runes[1] = "Sudden Impact".into();
        other.shards[2] = "Tenacity".into();
        assert_eq!(
            about_first(&[&other, &plain, &shard]),
            "Domination + Sorcery with Sudden Impact and 3 more"
        );
        let support = about(&plain, Some(&Position::Support), std::iter::empty());
        assert_eq!(support, "Domination + Sorcery (support)");
    }

    #[test]
    fn only_pages_for_the_same_role_have_to_be_told_apart() {
        let mut support = page(2, "Electrocute");
        support.role = Some(Position::Support);
        support.names.second.runes[1] = "Transcendence".into();
        let mut yours = names("Electrocute");
        yours.second.runes[1] = "Absolute Focus".into();
        let pages = vec![page(1, "Electrocute"), support];
        let shown = texts(&with(OwnPage::Other(yours), Some(pages)));
        for text in [
            "Electrocute · Domination + Sorcery",
            "Electrocute · Domination + Sorcery (support)",
            // Yours is next to all of them.
            "Your page: Electrocute · Domination + Sorcery with Absolute Focus",
        ] {
            assert_eq!(count(&shown, text), 1, "{text} in {shown:?}");
        }
    }

    #[test]
    fn a_suggested_page_says_so_and_why() {
        let mut pages = vec![
            page(1, "Electrocute"),
            page(2, "Dark Harvest"),
            page(3, "Dark Harvest"),
        ];
        let places = |pages: &[RecommendedPage], text: &str| -> Vec<testing::Place> {
            let snapshot = with(OwnPage::Missing, Some(pages.to_vec()));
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
            let snapshot = with(OwnPage::Missing, Some(pages.to_vec()));
            let shown = hover(&snapshot, "Suggested");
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
        let runes = all_runes(&names("Dark Harvest"));
        assert_eq!(
            runes,
            "Domination: Dark Harvest, Cheap Shot, Grisly Mementos\n\
             Sorcery: Manaflow Band, Scorch\n\
             Shards: Adaptive Force, Adaptive Force, Health"
        );
        let pages = vec![page(1, "Electrocute"), page(2, "Dark Harvest")];
        let snapshot = with(own("Hail of Blades"), Some(pages));
        // The line breaks are no letters, so they aren't in what is drawn.
        let tooltip = |keystone: &str| all_runes(&names(keystone)).replace('\n', "");
        for (over, keystone) in [
            ("Dark Harvest · Domination + Sorcery", "Dark Harvest"),
            (
                "Your page: Hail of Blades · Domination + Sorcery",
                "Hail of Blades",
            ),
        ] {
            let shown = hover(&snapshot, over);
            assert_eq!(count(&shown, &tooltip(keystone)), 1, "{shown:?}");
        }
        let shown = hover(&snapshot, "Recommended by League");
        assert_eq!(count(&shown, &tooltip("Dark Harvest")), 0, "{shown:?}");
    }

    /// The list under the pages would otherwise jump for every champion you
    /// hover.
    #[test]
    fn nothing_moves_while_the_pages_arrive_or_when_you_save_one() {
        let three = ["Electrocute", "Dark Harvest", "Hail of Blades"];
        let three: Vec<_> = (1..).zip(three).map(|(id, name)| page(id, name)).collect();
        let draw = |own, pages| testing::draw(&with(own, pages), [560.0, 720.0], 1.0);
        let top = |drawn: &testing::Drawn| {
            let ally = drawn.texts.iter().find(|t| t.text == "(hidden)");
            ally.expect("the ally").place.top
        };
        let has = |drawn: &testing::Drawn, text| drawn.texts.iter().any(|t| t.text == text);
        let title = "Recommended by League";

        let waiting = draw(OwnPage::Missing, None);
        assert!(has(&waiting, title) && !has(&waiting, "Import"));
        assert!(has(&waiting, "Save current"));
        for own in [
            OwnPage::Missing,
            OwnPage::Recommended,
            OwnPage::Unnamed,
            own("Fleet Footwork"),
        ] {
            let arrived = draw(own.clone(), Some(three.clone()));
            assert!(has(&arrived, title) && has(&arrived, "Import"));
            let moved = (top(&waiting) - top(&arrived)).abs();
            assert!(moved < 0.5, "{own:?}: {moved}");
        }

        let nothing = draw(OwnPage::Missing, Some(vec![]));
        assert!(top(&nothing) < top(&waiting) - 30.0);
        assert!(!has(&nothing, title) && !has(&nothing, "Import"));
    }

    #[test]
    fn the_list_fits_whatever_the_width() {
        // The longest there are: look-alikes for another role, one of them
        // suggested and yours.
        let long = |rune: &str| RuneNames {
            main: tree("Resolve", &["Grasp of the Undying", "Shield Bash"]),
            second: tree("Inspiration", &[rune, "Biscuit Delivery"]),
            shards: vec![],
        };
        let look_alike = |id, rune: &str| RecommendedPage {
            id,
            role: Some(Position::Support),
            suggested: (id == 1).then_some(Suggested { pages: 2, of: 3 }),
            yours: id == 1,
            names: long(rune),
        };
        let pages = vec![
            look_alike(1, "Jack Of All Trades"),
            look_alike(2, "Approach Velocity"),
            page(3, "Electrocute"),
        ];
        let yours = OwnPage::Other(long("Magical Footwear"));
        let snapshot = with(yours, Some(pages));
        // The narrowest window, the default one and something in between.
        for width in [320.0, 436.0, 560.0] {
            let drawn = testing::draw(&snapshot, [width, 720.0], 1.0);
            let wrong = drawn.misplaced();
            assert!(wrong.is_empty(), "{width}: {wrong:?}");
            let texts: Vec<String> = drawn.texts.into_iter().map(|t| t.text).collect();
            // On more lines if need be, but never cut off: the end says what
            // is different.
            for end in [
                "with Jack Of All Trades",
                "with Approach Velocity",
                "with Magical Footwear",
            ] {
                assert!(texts.iter().any(|t| t.ends_with(end)), "{width}: {texts:?}");
            }
            for (text, times) in [
                ("Import", 4),
                ("Replace", 1),
                ("Suggested", 1),
                ("Yours", 1),
            ] {
                assert_eq!(count(&texts, text), times, "{width}: {text}");
            }
        }
    }

    #[test]
    fn the_title_fits_whatever_the_width_and_the_name() {
        // The names with the longest texts, and then the failures, whose own
        // line has no name in it.
        let mut cases = Vec::new();
        for name in ["Vi", "Nunu & Willump", "A champion with a very long name"] {
            cases.push((name, RuneStatus::Idle));
            cases.push((name, RuneStatus::AlreadySaved));
        }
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
            let pages = Some(vec![page(1, "Electrocute")]);
            let mut snapshot = with_status(with(own("Dark Harvest"), pages), status);
            name.clone_into(&mut snapshot.runes.as_mut().unwrap().champion.name);
            // The narrowest window and the default one.
            for width in [320.0, 560.0] {
                let drawn = testing::draw(&snapshot, [width, 640.0], 1.0);
                let wrong = drawn.misplaced();
                assert!(wrong.is_empty(), "{name}, {width}, {status:?}: {wrong:?}");
                // Cutting the name off is fine, the rest never.
                for text in ["Import", "Replace", "Recommended by League"] {
                    assert!(drawn.texts.iter().any(|t| t.text == text), "{text}");
                }
            }
        }
    }

    #[test]
    fn without_runes_to_act_on_there_are_no_buttons() {
        let texts = texts(&champ_select());
        for text in ["Save current", "Import", "Replace", "Recommended by League"] {
            assert_eq!(count(&texts, text), 0, "{text}");
        }
    }
}
