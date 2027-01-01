//! The rune pages in champ select: a line to save the page that is selected in
//! the client, and to put the saved one back.

use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::model::{Command, RuneFailure, RuneLine, RuneStatus};
use crate::style;

/// `Runes for Ahri`, with the buttons for them on the right, and a line under
/// it when something went wrong.
pub fn show(ui: &mut Ui, runes: &RuneLine) -> Option<Command> {
    let colors = style::colors(ui);
    let RuneLine {
        champion,
        saved,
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
                        .on_hover_text(
                            "Put the saved page into the client and select it. It takes the \
                             place of Oxward's earlier page; your own pages stay as they are.",
                        )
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
    command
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

    use crate::model::{ChampSelect, Champion, Snapshot, Timer};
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
                status,
            }),
            ..champ_select()
        }
    }

    /// What clicking on the text `on` asks the app shell to do.
    fn click(snapshot: &Snapshot, on: &str) -> Option<Command> {
        let size = [380.0, 640.0];
        let place = testing::draw(snapshot, size, 1.0)
            .texts
            .into_iter()
            .find(|t| t.text == on)
            .unwrap_or_else(|| panic!("{on}"))
            .place;
        let pos = egui::pos2(
            f32::midpoint(place.left, place.right),
            f32::midpoint(place.top, place.bottom),
        );
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let ctx = egui::Context::default();
        style::apply(&ctx, Theme::Dark);
        let mut textures = Textures::default();
        let mut asked = None;
        // The first frames lay everything out.
        for events in [
            vec![],
            vec![],
            vec![egui::Event::PointerMoved(pos)],
            vec![press(true)],
            vec![press(false)],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                events,
                ..egui::RawInput::default()
            };
            ctx.run_ui(input, |ui| {
                let no_settings = None::<fn(&mut Ui)>;
                let clicks =
                    window::contents(ui, snapshot, &mut textures, Instant::now(), no_settings);
                asked = asked.or(clicks.command);
            })
            .drop_without_applying_deltas();
        }
        asked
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
