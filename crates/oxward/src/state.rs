//! What Oxward knows right now, from the client and the Riot API. Views
//! never see this directly: they get a [`Snapshot`], built here, which is
//! the one place that decides what may be shown about a player.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxward_lcu::LcuEvent;
use oxward_lcu::champ_select::{self, Champions, Player, Session};
use oxward_riot::league::{FLEX_QUEUE_ID, LeagueEntry, RANKED_FLEX};
use oxward_riot::players::{FORM_GAMES, PlayerInfo, RiotId};
use oxward_ui::model::{
    Ally, ChampSelect, Champion, ChampionStats, Client, Enemy, Icon, Lookup, Mastery, Phase,
    Picture, PlayerStats, Position, Rank, RiotStatus, Snapshot, Source, Timer,
};
use tracing::debug;

use crate::riot::Wanted;

pub const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";

pub struct State {
    champions: Champions,
    connected: bool,
    phase: Option<Phase>,
    /// The champ select going on, and when the client last reported it.
    session: Option<(Session, Instant)>,
    /// Riot API data for the allies of this champ select; `None` when the
    /// lookup failed.
    players: HashMap<RiotId, Option<PlayerInfo>>,
    riot: RiotStatus,
    /// Icons fetched so far, kept for the whole run. Behind an
    /// `Arc` so a snapshot is one pointer clone; adding an icon copies the
    /// map (of pointers to pixels) only while a snapshot still holds it.
    icons: Arc<HashMap<Picture, Icon>>,
    source: Source,
    demo: bool,
}

impl State {
    pub fn new(champions: Champions) -> Self {
        Self {
            champions,
            connected: false,
            phase: None,
            session: None,
            players: HashMap::new(),
            riot: RiotStatus::default(),
            icons: Arc::default(),
            source: Source::default(),
            demo: false,
        }
    }

    /// Swaps the champion names, for example after a patch.
    pub fn set_champions(&mut self, champions: Champions) {
        self.champions = champions;
    }

    pub fn set_riot(&mut self, riot: RiotStatus) {
        self.riot = riot;
    }

    /// An icon arrived.
    pub fn icon(&mut self, picture: Picture, icon: Icon) {
        Arc::make_mut(&mut self.icons).insert(picture, icon);
    }

    /// Live client or a replay; views label what isn't live.
    pub fn set_source(&mut self, source: Source) {
        self.source = source;
    }

    /// Whether the player data shown is made up (a replay with `--demo`).
    pub fn set_demo(&mut self, demo: bool) {
        self.demo = demo;
    }

    /// A client is connected. A reconnect to the same client keeps what is
    /// known; the caller catches up on what changed meanwhile.
    pub fn connected(&mut self) {
        self.connected = true;
    }

    /// The client closed: forget everything about it.
    pub fn disconnected(&mut self) {
        self.connected = false;
        self.phase = None;
        self.end_champ_select();
    }

    pub fn handle(&mut self, event: &LcuEvent) {
        match event.uri.as_str() {
            GAMEFLOW_PHASE_PATH => {
                if let Some(phase) = event.data.as_str() {
                    self.set_phase(phase);
                }
            }
            champ_select::SESSION_PATH if event.is_delete() => self.end_champ_select(),
            champ_select::SESSION_PATH => match serde_json::from_value(event.data.clone()) {
                Ok(session) => self.champ_select(session),
                // `Error` leaves out what serde's message could quote.
                Err(e) => debug!("champ select update: {}", oxward_lcu::Error::from(e)),
            },
            _ => {}
        }
    }

    pub fn set_phase(&mut self, phase: &str) {
        self.phase = Some(phase_from_client(phase));
    }

    pub fn champ_select(&mut self, session: Session) {
        self.session = Some((session, Instant::now()));
    }

    /// Riot API data for one ally arrived.
    pub fn player_info(&mut self, id: RiotId, mut info: PlayerInfo) {
        if !self.in_session(&id) {
            return;
        }
        // A new pass (after the team changed) sends rank and mastery before
        // recent games. Keep the games already known until then: the queue
        // doesn't change within one champ select.
        if info.recent.is_none()
            && let Some(Some(old)) = self.players.get_mut(&id)
        {
            info.recent = old.recent.take();
        }
        self.players.insert(id, Some(info));
    }

    /// One ally couldn't be looked up.
    pub fn player_unavailable(&mut self, id: RiotId) {
        if self.in_session(&id) && !matches!(self.players.get(&id), Some(Some(_))) {
            self.players.insert(id, None);
        }
    }

    pub fn in_champ_select(&self) -> bool {
        self.session.is_some()
    }

    fn in_session(&self, id: &RiotId) -> bool {
        self.session
            .as_ref()
            .is_some_and(|(s, _)| Wanted::from_session(s).players.contains(id))
    }

    /// The allies to look up: those the game shows by name.
    pub fn wanted(&self) -> Wanted {
        self.session
            .as_ref()
            .map(|(s, _)| Wanted::from_session(s))
            .unwrap_or_default()
    }

    /// The allies to look up, each with the champion they show (0 for
    /// none). Same gate as [`wanted`](Self::wanted): hidden players are not
    /// in it.
    pub fn wanted_champions(&self) -> Vec<(RiotId, i64)> {
        self.session
            .as_ref()
            .map(|(s, _)| {
                s.my_team
                    .iter()
                    .filter(|p| p.lookup_allowed())
                    .map(|p| (RiotId::new(&p.game_name, &p.tag_line), p.shown_champion().0))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The icons the screen shows, in the order to fetch them: the allies' (hovered
    /// or locked) first, then the locked enemies, then the bans. Each once.
    pub fn wanted_icons(&self) -> Vec<Picture> {
        let Some((session, _)) = &self.session else {
            return Vec::new();
        };
        let allies = session.my_team.iter().map(|p| p.shown_champion().0);
        let enemies = session.their_team.iter().map(|p| p.champion_id);
        let bans = session.shown_bans();
        let bans = bans
            .my_team_bans
            .iter()
            .chain(&bans.their_team_bans)
            .copied();
        let mut pictures = Vec::new();
        // 0 and -1 mean "no champion", the same test as `champion` below.
        for id in allies.chain(enemies).chain(bans).filter(|id| *id > 0) {
            let picture = Picture::Champion(id);
            if !pictures.contains(&picture) {
                pictures.push(picture);
            }
        }
        pictures
    }

    fn end_champ_select(&mut self) {
        self.session = None;
        self.players.clear();
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            client: if self.connected {
                Client::Connected(self.phase.clone())
            } else {
                Client::Waiting
            },
            riot: self.riot.clone(),
            champ_select: self
                .session
                .as_ref()
                .map(|(session, at)| self.champ_select_snapshot(session, *at)),
            game: None,
            source: self.source.clone(),
            demo: self.demo,
            icons: Arc::clone(&self.icons),
        }
    }

    fn champ_select_snapshot(&self, session: &Session, at: Instant) -> ChampSelect {
        let queue = (session.queue_id > 0).then_some(session.queue_id);
        let left = u64::try_from(session.timer.adjusted_time_left_in_phase).unwrap_or(0);
        let bans = session.shown_bans();
        let champions = |ids: &[i64]| ids.iter().filter_map(|id| self.champion(*id)).collect();
        ChampSelect {
            queue,
            timer: Timer {
                phase: session.timer.phase.clone(),
                left: Duration::from_millis(left),
                at,
            },
            my_bans: champions(&bans.my_team_bans),
            their_bans: champions(&bans.their_team_bans),
            allies: session
                .my_team
                .iter()
                .map(|p| self.ally(p, session.local_player_cell_id, queue))
                .collect(),
            enemies: session
                .their_team
                .iter()
                .map(|p| Enemy {
                    position: position_from_client(&p.assigned_position),
                    champion: self.champion(p.champion_id),
                })
                .collect(),
        }
    }

    fn ally(&self, player: &Player, me: i64, queue: Option<i64>) -> Ally {
        let (champion_id, locked) = player.shown_champion();
        let champion = self.champion(champion_id);
        Ally {
            position: position_from_client(&player.assigned_position),
            locked: locked && champion.is_some(),
            champion,
            me: player.cell_id == me,
            // The one gate for names: `None` unless the game shows it.
            riot_id: player.riot_id(),
            lookup: self.lookup(player, champion_id, queue),
        }
    }

    fn lookup(&self, player: &Player, champion_id: i64, queue: Option<i64>) -> Lookup {
        let lookups_on = matches!(self.riot, RiotStatus::Starting | RiotStatus::On(_));
        if !lookups_on || !player.lookup_allowed() {
            return Lookup::Off;
        }
        match self
            .players
            .get(&RiotId::new(&player.game_name, &player.tag_line))
        {
            None => Lookup::Loading,
            Some(None) => Lookup::Failed,
            Some(Some(info)) => Lookup::Done(player_stats(info, champion_id, queue)),
        }
    }

    /// `None` for "no champion" (0, or -1 for an empty ban); `#id` when the
    /// name isn't known.
    fn champion(&self, id: i64) -> Option<Champion> {
        (id > 0).then(|| Champion {
            id,
            name: self
                .champions
                .name(id)
                .map_or_else(|| format!("#{id}"), str::to_owned),
        })
    }
}

/// What to show about one ally while they show `champion_id` in `queue`.
fn player_stats(info: &PlayerInfo, champion_id: i64, queue: Option<i64>) -> PlayerStats {
    let shown = (champion_id > 0).then_some(champion_id);
    PlayerStats {
        // A rank that didn't load is left out, rather than shown as unranked.
        rank: info.rank(queue).map(|entry| rank(entry, queue)),
        mastery: shown.and_then(|id| info.mastery(id)).map(|m| Mastery {
            level: m.champion_level,
            points: m.champion_points,
        }),
        recent: info.recent.as_ref().map(|games| {
            games
                .iter()
                .take(FORM_GAMES as usize)
                .map(|g| g.win)
                .collect()
        }),
        on_champion: shown
            .and_then(|id| info.champion_stats(id))
            .map(|s| ChampionStats {
                games: s.games,
                wins: s.wins,
                kills: s.kills,
                deaths: s.deaths,
                assists: s.assists,
                out_of: info.recent.as_ref().map_or(0, Vec::len),
            }),
    }
}

/// "(flex)" only shows outside the flex queue, where it isn't obvious.
fn rank(entry: Option<&LeagueEntry>, queue: Option<i64>) -> Rank {
    match entry {
        None => Rank::Unranked,
        Some(entry) => Rank::Ranked {
            tier: entry.tier.clone(),
            division: entry.rank.clone(),
            lp: entry.league_points,
            flex: entry.queue_type == RANKED_FLEX && queue != Some(FLEX_QUEUE_ID),
        },
    }
}

fn phase_from_client(phase: &str) -> Phase {
    match phase {
        "None" => Phase::Idle,
        "Lobby" => Phase::Lobby,
        "Matchmaking" => Phase::Matchmaking,
        "ReadyCheck" => Phase::ReadyCheck,
        "ChampSelect" => Phase::ChampSelect,
        "GameStart" | "InProgress" => Phase::InGame,
        "Reconnect" => Phase::Reconnect,
        "WaitingForStats" | "PreEndOfGame" | "EndOfGame" => Phase::PostGame,
        other => Phase::Other(other.to_owned()),
    }
}

fn position_from_client(position: &str) -> Position {
    match position {
        "" => Position::None,
        "top" => Position::Top,
        "jungle" => Position::Jungle,
        "middle" => Position::Middle,
        "bottom" => Position::Bottom,
        "utility" => Position::Support,
        other => Position::Other(other.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use oxward_riot::league::RANKED_SOLO;
    use oxward_riot::mastery::ChampionMastery;
    use oxward_riot::players::GameResult;
    use oxward_ui::{format, text};

    use super::*;

    const SESSION_JSON: &str =
        include_str!("../../oxward-lcu/tests/fixtures/champ_select_session.json");

    fn entry(queue: &str, tier: &str, division: &str, lp: i32) -> LeagueEntry {
        LeagueEntry {
            queue_type: queue.into(),
            tier: tier.into(),
            rank: division.into(),
            league_points: lp,
            ..LeagueEntry::default()
        }
    }

    fn game(champion_id: i64, win: bool) -> GameResult {
        GameResult {
            champion_id,
            win,
            kills: 6,
            deaths: 3,
            assists: 8,
        }
    }

    /// One visible ally, `Player1#TAG1`, hovering `champion_id`.
    fn session(champion_id: i64) -> Session {
        serde_json::from_str(&format!(
            r#"{{"localPlayerCellId": 0, "myTeam": [{{"cellId": 0, "gameName": "Player1",
                "tagLine": "TAG1", "nameVisibilityType": "VISIBLE",
                "championPickIntent": {champion_id}}}]}}"#
        ))
        .unwrap()
    }

    fn state_with(session: Session) -> State {
        let mut state = State::new(Champions::from_pairs([(103, "Ahri".to_owned())]));
        state.connected();
        state.set_riot(RiotStatus::On("euw1".into()));
        state.champ_select(session);
        state
    }

    fn only_ally(state: &State) -> Ally {
        state.snapshot().champ_select.unwrap().allies.remove(0)
    }

    #[test]
    fn shows_the_rank_of_the_queue_being_played() {
        let solo = entry(RANKED_SOLO, "GOLD", "II", 45);
        let flex = entry(RANKED_FLEX, "SILVER", "I", 10);
        let info = PlayerInfo {
            ranks: Some(vec![solo, flex.clone()]),
            ..PlayerInfo::default()
        };
        let shown = |info: &PlayerInfo, queue| {
            info.rank(queue)
                .map(|entry| format::rank(&rank(entry, queue)))
        };
        assert_eq!(shown(&info, Some(420)).as_deref(), Some("Gold II 45 LP"));
        assert_eq!(shown(&info, Some(440)).as_deref(), Some("Silver I 10 LP"));
        assert_eq!(shown(&info, Some(400)).as_deref(), Some("Gold II 45 LP"));
        assert_eq!(shown(&info, None).as_deref(), Some("Gold II 45 LP"));

        let flex_only = PlayerInfo {
            ranks: Some(vec![flex]),
            ..PlayerInfo::default()
        };
        assert_eq!(shown(&flex_only, Some(420)).as_deref(), Some("Unranked"));
        assert_eq!(
            shown(&flex_only, Some(450)).as_deref(),
            Some("Silver I 10 LP (flex)")
        );
    }

    #[test]
    fn builds_the_ally_line_from_player_info() {
        let mut state = state_with(session(103));
        assert_eq!(only_ally(&state).lookup, Lookup::Loading);

        let info = PlayerInfo {
            ranks: Some(vec![entry(RANKED_SOLO, "GOLD", "II", 45)]),
            masteries: HashMap::from([(
                103,
                ChampionMastery {
                    champion_id: 103,
                    champion_level: 7,
                    champion_points: 312_000,
                },
            )]),
            recent: Some(vec![
                game(103, true),
                game(1, true),
                game(103, false),
                game(1, true),
                game(1, false),
            ]),
        };
        state.player_info(RiotId::new("Player1", "TAG1"), info.clone());
        assert_eq!(
            text::ally_line(&only_ally(&state)).as_deref(),
            Some("Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 1W 1L 6.0/3.0/8.0")
        );

        // Older games count for the champion, not for the form.
        let mut more = info.clone();
        more.recent.as_mut().unwrap().extend([game(103, true); 3]);
        state.player_info(RiotId::new("Player1", "TAG1"), more);
        assert_eq!(
            text::ally_line(&only_ally(&state)).as_deref(),
            Some("Gold II 45 LP · Ahri M7 312k · WWLWL · Ahri 5 games 80% 6.0/3.0/8.0")
        );

        // Nothing hovered: only rank and form.
        let mut state = state_with(session(0));
        state.player_info(RiotId::new("Player1", "TAG1"), info);
        assert_eq!(
            text::ally_line(&only_ally(&state)).as_deref(),
            Some("Gold II 45 LP · WWLWL")
        );

        state.player_unavailable(RiotId::new("Player1", "TAG1"));
        assert!(matches!(only_ally(&state).lookup, Lookup::Done(_)));
        let mut state = state_with(session(0));
        state.player_unavailable(RiotId::new("Player1", "TAG1"));
        assert_eq!(only_ally(&state).lookup, Lookup::Failed);
    }

    #[test]
    fn no_lines_without_lookups() {
        for riot in [
            RiotStatus::NoKey,
            RiotStatus::Rejected,
            RiotStatus::UnknownServer,
        ] {
            let mut state = state_with(session(103));
            state.set_riot(riot);
            assert_eq!(only_ally(&state).lookup, Lookup::Off);
        }
    }

    #[test]
    fn a_new_pass_keeps_the_recent_games_already_known() {
        let mut state = state_with(session(0));
        let id = RiotId::new("Player1", "TAG1");
        let full = PlayerInfo {
            ranks: Some(vec![]),
            recent: Some(vec![game(1, true)]),
            ..PlayerInfo::default()
        };
        state.player_info(id.clone(), full.clone());
        state.player_info(
            id.clone(),
            PlayerInfo {
                recent: None,
                ..full.clone()
            },
        );
        assert_eq!(state.players[&id], Some(full.clone()));
        // A failure after success doesn't wipe what was known.
        state.player_unavailable(id.clone());
        assert_eq!(state.players[&id], Some(full));
        // Someone not in this champ select is ignored.
        state.player_info(RiotId::new("Other", "X"), PlayerInfo::default());
        assert_eq!(state.players.len(), 1);
    }

    #[test]
    fn hidden_players_are_nameless_even_when_a_name_came_along() {
        let mut session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        for p in session.my_team.iter_mut().chain(&mut session.their_team) {
            p.name_visibility_type = "HIDDEN".into();
            p.game_name = "Sneaky".into();
            p.tag_line = "SNK".into();
        }
        let state = state_with(session);
        assert!(state.wanted().players.is_empty());
        let select = state.snapshot().champ_select.unwrap();
        for ally in &select.allies {
            assert_eq!(ally.riot_id, None);
            assert_eq!(ally.lookup, Lookup::Off);
        }
        let text = text::champ_select(&select);
        assert!(!text.contains("Sneaky") && !text.contains("SNK"), "{text}");
    }

    fn icon(size: u32) -> Icon {
        Icon {
            size,
            rgba: vec![255; (size * size * 4) as usize].into(),
        }
    }

    fn champions(ids: &[i64]) -> Vec<Picture> {
        ids.iter().copied().map(Picture::Champion).collect()
    }

    #[test]
    fn wants_icons_for_what_the_screen_shows_and_nothing_else() {
        let session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        let mut state = State::new(Champions::default());
        assert_eq!(state.wanted_icons(), []);

        state.champ_select(session);
        // The allies' (locked 266, hovered 64), then the enemy's 86, then the
        // bans; the empty ban (0) and the unpicked slots are left out.
        assert_eq!(state.wanted_icons(), champions(&[266, 64, 86, 238, 157]));

        // A champion shown twice is wanted once.
        state.champ_select(
            serde_json::from_str(
                r#"{"myTeam": [{"championId": 5}, {"championPickIntent": 5}],
                    "theirTeam": [{"championId": 5}], "bans": {"myTeamBans": [5, -1]}}"#,
            )
            .unwrap(),
        );
        assert_eq!(state.wanted_icons(), champions(&[5]));

        // In a draft the bans are only in the actions. The hover isn't shown.
        state.champ_select(
            serde_json::from_str(
                r#"{"actions": [[
                    {"type": "ban", "championId": 7, "completed": true, "isAllyAction": true},
                    {"type": "ban", "championId": 8, "completed": false, "isAllyAction": true},
                    {"type": "ban", "championId": 9, "completed": true, "isAllyAction": false}
                ]]}"#,
            )
            .unwrap(),
        );
        assert_eq!(state.wanted_icons(), champions(&[7, 9]));
        let select = state.snapshot().champ_select.unwrap();
        let ids = |bans: &[Champion]| bans.iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(
            (ids(&select.my_bans), ids(&select.their_bans)),
            (vec![7], vec![9])
        );

        state.disconnected();
        assert_eq!(state.wanted_icons(), []);
    }

    #[test]
    fn icons_reach_the_snapshots_that_come_after_and_stay_for_the_run() {
        let mut state = State::new(Champions::default());
        let before = state.snapshot();
        assert!(before.icons.is_empty());

        state.icon(Picture::Champion(266), icon(2));
        // A snapshot already handed out keeps what it had.
        assert!(before.icons.is_empty());
        assert_eq!(state.snapshot().icons[&Picture::Champion(266)], icon(2));

        // Icons outlive the client and the champ select.
        state.connected();
        state.disconnected();
        assert_eq!(state.snapshot().icons.len(), 1);
    }

    #[test]
    fn the_full_session_shows_only_what_the_game_shows() {
        let session: Session = serde_json::from_str(SESSION_JSON).unwrap();
        let mut state = State::new(Champions::from_pairs([
            (64, "Lee Sin".to_owned()),
            (86, "Garen".to_owned()),
            (157, "Yasuo".to_owned()),
            (238, "Zed".to_owned()),
            (266, "Aatrox".to_owned()),
        ]));
        state.connected();
        state.champ_select(session);
        let text = text::champ_select(&state.snapshot().champ_select.unwrap());

        assert!(text.contains("27s left"), "{text}");
        assert!(text.contains("bans: Zed"), "{text}");
        assert!(text.contains("bans: Yasuo"), "{text}");
        assert!(
            text.contains("Aatrox") && text.contains("(hidden)"),
            "{text}"
        );
        assert!(
            text.contains("Lee Sin") && text.contains("hovering"),
            "{text}"
        );
        assert!(text.contains("Example Me#0001 (you)"), "{text}");
        assert!(text.contains("Garen"), "{text}");
        // PUUIDs identify players and are never shown.
        assert!(
            !text.contains("ally-puuid") && !text.contains("my-puuid"),
            "{text}"
        );
    }

    #[test]
    fn follows_the_phase_and_forgets_it_on_disconnect() {
        let mut state = State::new(Champions::default());
        assert_eq!(state.snapshot().client, Client::Waiting);
        state.connected();
        assert_eq!(state.snapshot().client, Client::Connected(None));
        state.set_phase("Matchmaking");
        assert_eq!(
            state.snapshot().client,
            Client::Connected(Some(Phase::Matchmaking))
        );
        state.set_phase("Banana");
        assert_eq!(
            state.snapshot().client,
            Client::Connected(Some(Phase::Other("Banana".into())))
        );
        state.champ_select(session(0));
        state.disconnected();
        let snapshot = state.snapshot();
        assert_eq!(snapshot.client, Client::Waiting);
        assert_eq!(snapshot.champ_select, None);
    }

    mod replay {
        //! The committed recordings, replayed through the state.

        use std::path::{Path, PathBuf};

        use super::*;

        fn recordings() -> Vec<PathBuf> {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxward-lcu/tests/fixtures");
            let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
                .collect();
            files.sort();
            assert!(!files.is_empty());
            files
        }

        /// The snapshot after every event of a recording.
        fn snapshots(path: &Path, riot: RiotStatus) -> Vec<(Snapshot, Option<Session>)> {
            let mut state = State::new(Champions::default());
            state.connected();
            state.set_riot(riot);
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    let event = LcuEvent::from_frame(line).unwrap();
                    state.handle(&event);
                    let session = state.session.as_ref().map(|(s, _)| s.clone());
                    (state.snapshot(), session)
                })
                .collect()
        }

        #[test]
        fn every_recorded_champ_select_renders() {
            for path in recordings() {
                for (snapshot, _) in snapshots(&path, RiotStatus::NoKey) {
                    if let Some(select) = snapshot.champ_select {
                        let text = text::champ_select(&select);
                        assert!(text.contains("(you)"), "{}: {text}", path.display());
                    }
                }
            }
        }

        #[test]
        fn names_and_lookups_only_for_players_the_game_shows() {
            for path in recordings() {
                let mut seen_champ_select = false;
                for (snapshot, session) in snapshots(&path, RiotStatus::On("euw1".into())) {
                    let (Some(select), Some(session)) = (snapshot.champ_select, session) else {
                        continue;
                    };
                    seen_champ_select = true;
                    for (ally, player) in select.allies.iter().zip(&session.my_team) {
                        assert_eq!(ally.riot_id.is_some(), player.name_visible());
                        assert_eq!(
                            ally.lookup == Lookup::Loading,
                            player.lookup_allowed(),
                            "{}",
                            path.display()
                        );
                    }
                    assert!(select.allies.iter().filter(|a| a.me).count() == 1);
                }
                assert!(seen_champ_select, "{} has no champ select", path.display());
            }
        }
    }
}
