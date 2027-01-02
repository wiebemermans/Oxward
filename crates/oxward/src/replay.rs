//! Plays a recording of client traffic through the same state the live
//! client feeds, so the views can be worked on without a real champ select.
//!
//! A replay never connects to the League client or the Riot API: it makes no
//! network calls at all.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::Champions;
use oxward_ui::model::{RiotStatus, Snapshot, Source};
use tracing::{info, warn};

use crate::demo::Demo;
use crate::state::State;

/// The `RiotStatus::On` server shown while demo data stands in for the API.
const DEMO_SERVER: &str = "demo";

pub struct ReplayOptions {
    /// A recording: one client event frame per line, as the recorder in
    /// `oxward-lcu` writes them.
    pub path: PathBuf,
    /// Pace of the replay; positive and finite.
    pub events_per_second: f64,
    /// Fill in made-up rank, mastery and recent games for the players shown
    /// by name, and made-up icons and item prices.
    pub demo: bool,
    /// For champion names; replays can't ask a client.
    pub champions: Champions,
}

/// A recording, read and checked, ready to play.
pub struct Replay {
    name: String,
    events: Vec<LcuEvent>,
    events_per_second: f64,
    demo: bool,
    champions: Champions,
}

impl Replay {
    /// Reads the recording. Fails if the file can't be read or holds no
    /// events, so the caller can say so before opening a window.
    pub fn load(options: ReplayOptions) -> Result<Self> {
        let ReplayOptions {
            path,
            events_per_second,
            demo,
            champions,
        } = options;
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("could not read the recording {}", path.display()))?;
        let name = path.file_name().map_or_else(
            || "recording".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let (events, skipped) = parse(&text);
        for line in skipped {
            warn!("{name}, line {line} is not an event. Skipped.");
        }
        if events.is_empty() {
            bail!("{name} holds no events");
        }
        Ok(Self {
            name,
            events,
            events_per_second,
            demo,
            champions,
        })
    }

    /// Plays the recording, handing `publish` a snapshot at the start and
    /// after every event. After the last event it publishes once more,
    /// marked finished, and then waits forever, so the final state stays on
    /// screen until the caller stops it.
    pub async fn play(self, mut publish: impl FnMut(Snapshot)) -> Infallible {
        let Self {
            name,
            events,
            events_per_second,
            demo,
            champions,
        } = self;
        info!(
            "Replaying {name} at {events_per_second} events/s{}",
            if demo { " with demo data" } else { "" }
        );
        let interval = interval(events_per_second);
        let mut state = State::new(champions);
        state.connected();
        state.set_riot(if demo {
            RiotStatus::On(DEMO_SERVER.to_owned())
        } else {
            RiotStatus::NoKey
        });
        state.set_demo(demo);
        state.set_source(Source::Replay {
            name: name.clone(),
            finished: false,
        });
        let mut demo = demo.then(Demo::default);
        publish(state.snapshot());

        for event in &events {
            tokio::time::sleep(interval).await;
            state.handle(event);
            if let Some(demo) = &mut demo {
                demo.apply(&mut state);
            }
            publish(state.snapshot());
        }

        state.set_source(Source::Replay {
            name,
            finished: true,
        });
        publish(state.snapshot());
        info!("Replay finished.");
        // Never completes, so the final state stays on screen.
        std::future::pending::<Infallible>().await
    }
}

/// The events of a recording, and the numbers (from 1) of the lines that
/// are not events. Blank lines are skipped without a word.
fn parse(text: &str) -> (Vec<LcuEvent>, Vec<usize>) {
    let mut events = Vec::new();
    let mut skipped = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match LcuEvent::from_frame(line) {
            Some(event) => events.push(event),
            None => skipped.push(index + 1),
        }
    }
    (events, skipped)
}

/// The wait before each event.
fn interval(events_per_second: f64) -> Duration {
    // So slow that a `Duration` can't hold it: as good as forever.
    Duration::try_from_secs_f64(1.0 / events_per_second).unwrap_or(Duration::MAX)
}

/// Loads and plays in one go.
#[cfg(test)]
async fn run(options: ReplayOptions, publish: impl FnMut(Snapshot)) -> Result<Infallible> {
    let replay = Replay::load(options)?;
    match replay.play(publish).await {}
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oxward_lcu::champ_select::ChampionSummary;
    use oxward_ui::model::{Game, Lookup, TurningPoint};
    use oxward_ui::testing;
    use tokio::sync::mpsc;

    use super::*;
    use crate::icons::{CHAMPION_ICON_SIZE, ITEM_ICON_SIZE};

    const RECORDING: &str = "aram_mayhem.jsonl";

    fn recording(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../oxward-lcu/tests/fixtures")
            .join(name)
    }

    fn options(path: PathBuf, demo: bool) -> ReplayOptions {
        ReplayOptions {
            path,
            events_per_second: 1.0,
            demo,
            champions: Champions::default(),
        }
    }

    /// Every snapshot of a replay of the recording `name`, up to the finished
    /// one. Time is paused, so the replay runs at once.
    async fn play(name: &str, demo: bool) -> Vec<Snapshot> {
        play_with(options(recording(name), demo)).await
    }

    async fn play_with(options: ReplayOptions) -> Vec<Snapshot> {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let replay = run(options, move |snapshot| {
            let _ = sender.send(snapshot);
        });
        let collect = async move {
            let mut snapshots = Vec::new();
            while let Some(snapshot) = receiver.recv().await {
                let finished = matches!(snapshot.source, Source::Replay { finished: true, .. });
                snapshots.push(snapshot);
                if finished {
                    break;
                }
            }
            snapshots
        };
        // The replay waits forever when it is done, so it only ever loses
        // this race. The timeout (in paused time) keeps a bug from hanging.
        tokio::select! {
            result = replay => panic!("a replay never ends by itself: {result:?}"),
            snapshots = tokio::time::timeout(Duration::from_secs(3600), collect) => {
                snapshots.expect("the replay finishes")
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn replays_a_recording_with_demo_data() {
        let snapshots = play(RECORDING, true).await;

        assert!(snapshots.len() > 2, "the start, every event, the end");
        assert!(snapshots.iter().any(|s| s.champ_select.is_some()));
        assert!(snapshots.iter().all(|s| s.demo));
        assert!(
            snapshots
                .iter()
                .all(|s| s.riot == RiotStatus::On("demo".into()))
        );
        // The start is marked, and so is the end, with the file's name only.
        assert_eq!(
            snapshots[0].source,
            Source::Replay {
                name: RECORDING.into(),
                finished: false
            }
        );
        assert_eq!(
            snapshots.last().unwrap().source,
            Source::Replay {
                name: RECORDING.into(),
                finished: true
            }
        );

        let allies: Vec<_> = snapshots
            .iter()
            .filter_map(|s| s.champ_select.as_ref())
            .flat_map(|select| &select.allies)
            .collect();
        // Only players the game shows by name get data.
        for ally in &allies {
            if ally.riot_id.is_none() {
                assert_eq!(ally.lookup, Lookup::Off);
            }
        }
        assert!(allies.iter().any(|a| a.riot_id.is_some()));
        assert!(allies.iter().any(|a| a.lookup == Lookup::Loading));
        assert!(
            allies.iter().any(|a| matches!(a.lookup, Lookup::Done(_))),
            "the allies get their data"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn replays_a_game_with_its_players_looked_up() {
        let snapshots = play("normal.jsonl", true).await;
        let games: Vec<&Game> = snapshots.iter().filter_map(|s| s.game.as_ref()).collect();
        // Both teams get their data in one of the snapshots.
        assert!(games.iter().any(|game| {
            game.teams.iter().all(|team| {
                team.players
                    .iter()
                    .any(|p| matches!(p.lookup, Lookup::Done(_)))
            })
        }));
    }

    /// The champions in the game of `normal.jsonl`, which a replay only draws
    /// icons for when it knows their ids.
    fn champions_in_the_game() -> Champions {
        let champions = [
            (8, "Vladimir"),
            (35, "Shaco"),
            (56, "Nocturne"),
            (80, "Pantheon"),
            (110, "Varus"),
            (142, "Zoe"),
            (233, "Briar"),
            (497, "Rakan"),
            (498, "Xayah"),
            (897, "KSante"),
        ];
        Champions::from_summaries(champions.map(|(id, alias)| ChampionSummary {
            id,
            name: alias.to_owned(),
            alias: alias.to_owned(),
        }))
    }

    #[tokio::test(start_paused = true)]
    async fn demo_data_gives_a_game_its_icons_and_item_values() {
        let last_game = async |demo| {
            let options = ReplayOptions {
                champions: champions_in_the_game(),
                ..options(recording("normal.jsonl"), demo)
            };
            let snapshots = play_with(options).await;
            snapshots
                .into_iter()
                .rfind(|s| s.game.is_some())
                .expect("the recording has a game")
        };

        let snapshot = last_game(true).await;
        let game = snapshot.game.as_ref().unwrap();
        let (mut champions, mut items) = (0, 0);
        for player in game.teams.iter().flat_map(|team| &team.players) {
            let champion = player.champion.as_ref().expect("a champion");
            assert_eq!(snapshot.icons[&champion.picture()].size, CHAMPION_ICON_SIZE);
            champions += 1;
            for item in &player.items {
                assert_eq!(snapshot.icons[&item.picture()].size, ITEM_ICON_SIZE);
                items += 1;
            }
            assert!(player.item_value.is_some(), "{player:?}");
        }
        assert_eq!(champions, 10);
        assert!(items > 0, "the players have items");

        // Without demo data there is no client to ask, and nothing is made up.
        let snapshot = last_game(false).await;
        assert!(snapshot.icons.is_empty());
        let game = snapshot.game.unwrap();
        let mut players = game.teams.iter().flat_map(|team| &team.players);
        assert!(players.all(|p| p.item_value.is_none()));
    }

    #[tokio::test(start_paused = true)]
    async fn hidden_names_stay_hidden_in_a_game() {
        let snapshots = play("hidden_names.jsonl", true).await;
        let mut seen = 0;
        for game in snapshots.iter().filter_map(|s| s.game.as_ref()) {
            seen += 1;
            for player in game.teams.iter().flat_map(|team| &team.players) {
                if !player.me {
                    assert_eq!(player.lookup, Lookup::Off, "{player:?}");
                    assert!(player.riot_id.is_none(), "{player:?}");
                }
            }
        }
        assert!(seen > 0, "the recording has a game");
    }

    #[tokio::test(start_paused = true)]
    async fn the_window_shows_recorded_games_without_any_hidden_name() {
        // The recorder calls the players Player1#TAG1 and so on, also where the
        // game hides them: in the second game that is everyone but you.
        for (recording, names) in [("normal.jsonl", 10), ("hidden_names.jsonl", 1)] {
            let mut last = None;
            for snapshot in play(recording, true).await {
                if snapshot.game.is_none() || snapshot.game == last {
                    continue;
                }
                last.clone_from(&snapshot.game);
                for width in [480.0, 320.0] {
                    // Tall enough to need no scrolling.
                    let drawn = testing::draw(&snapshot, [width, 2000.0], 1.0);
                    assert_eq!(drawn.misplaced(), [""; 0], "{recording}, {width}");
                    let texts = drawn.texts.iter().map(|t| t.text.as_str());
                    let shown: Vec<&str> = texts
                        .filter(|t| t.contains("Player") || t.contains("TAG"))
                        .collect();
                    assert_eq!(shown.len(), names, "{recording}: {shown:?}");
                    assert!(shown.contains(&"Player1#TAG1"), "you: {shown:?}");
                }
            }
            assert!(last.is_some(), "{recording} has a game");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_game_with_demo_data_ends_on_a_look_back() {
        let options = |demo| ReplayOptions {
            champions: champions_in_the_game(),
            ..options(recording("normal.jsonl"), demo)
        };
        let snapshots = play_with(options(true)).await;
        let last = snapshots.last().unwrap();
        assert!(last.game.is_none() && last.missing.is_none());
        let review = last.review.as_ref().expect("a look back");
        assert!(review.won && review.opponent.is_some());
        let Some(TurningPoint::Found(turn)) = &review.turning_point else {
            panic!("{:?}", review.turning_point);
        };
        assert_eq!((turn.from, turn.to), (12, Some(15)));
        assert_eq!(turn.during.kills, [4, 1]);
        assert!(review.chart.as_ref().unwrap().marks.len() > 20);
        assert!(last.icons.contains_key(&review.champion.picture()));
        // The scoreboard was there until the end of the game.
        assert!(snapshots.iter().any(|s| s.game.is_some()));

        for size in [[560.0, 720.0], [320.0, 2000.0]] {
            let drawn = testing::draw(last, size, 1.0);
            assert_eq!(drawn.misplaced(), [""; 0], "{size:?}");
            let texts: Vec<&str> = drawn.texts.iter().map(|t| t.text.as_str()).collect();
            assert!(texts.contains(&"Turning point: 12 to 15 min"), "{texts:?}");
            let named = |text: &&&str| text.contains("Player") || text.contains("TAG");
            assert_eq!(texts.iter().find(named), None);
        }

        // Without demo data the scoreboard stays: nothing is made up.
        let snapshots = play_with(options(false)).await;
        let last = snapshots.last().unwrap();
        assert!(last.game.is_some() && last.review.is_none() && last.missing.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn replays_without_demo_data_by_leaving_the_lines_off() {
        let snapshots = play(RECORDING, false).await;
        assert!(snapshots.iter().any(|s| s.champ_select.is_some()));
        assert!(
            snapshots
                .iter()
                .all(|s| !s.demo && s.riot == RiotStatus::NoKey)
        );
        for select in snapshots.iter().filter_map(|s| s.champ_select.as_ref()) {
            assert!(select.allies.iter().all(|a| a.lookup == Lookup::Off));
        }
        assert!(matches!(
            snapshots.last().unwrap().source,
            Source::Replay { finished: true, .. }
        ));
    }

    #[tokio::test]
    async fn a_recording_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nothing.jsonl");
        let error = run(options(missing, false), |_| panic!("nothing to show"))
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("nothing.jsonl"), "{error:#}");
    }

    #[tokio::test]
    async fn a_file_without_events_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.jsonl");
        std::fs::write(&path, "just some text\n\n").unwrap();
        let error = run(options(path, false), |_| panic!("nothing to show"))
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("holds no events"),
            "{error:#}"
        );
    }

    #[test]
    fn lines_that_are_not_events_are_skipped_with_their_number() {
        let phase = r#"[8,"OnJsonApiEvent_lol-gameflow_v1_gameflow-phase",{"data":"Lobby","eventType":"Update","uri":"/lol-gameflow/v1/gameflow-phase"}]"#;
        let text = format!("{phase}\n\nnot json\n[5,\"subscribe\"]\n{phase}\n");
        let (events, skipped) = parse(&text);
        assert_eq!(events.len(), 2);
        assert_eq!(skipped, [3, 4]);
    }

    #[test]
    fn the_wait_per_event_follows_the_speed() {
        assert_eq!(interval(1.0), Duration::from_secs(1));
        assert_eq!(interval(4.0), Duration::from_millis(250));
        assert_eq!(interval(0.5), Duration::from_secs(2));
        assert_eq!(interval(1e300), Duration::ZERO);
        assert_eq!(interval(1e-300), Duration::MAX);
    }
}
