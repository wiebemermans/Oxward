//! What Oxward knows right now, from the client and the Riot API. Views
//! never see this directly: they get a [`Snapshot`], built here, which is
//! the one place that decides what may be shown about a player.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxward_lcu::champ_select::{self, Champions, Player, Session};
use oxward_lcu::end_of_game::{self, StatsBlock};
use oxward_lcu::ranked::{self, LpChange};
use oxward_lcu::{LcuEvent, gameflow, live, perks};
use oxward_riot::league::{FLEX_QUEUE_ID, LeagueEntry, RANKED_FLEX};
use oxward_riot::players::{FORM_GAMES, PlayerInfo, RiotId};
use oxward_ui::model::{
    Ally, ChampSelect, Champion, ChampionStats, Client, Enemy, Game, GamePlayer, Icon, Item,
    Lookup, Mastery, Missing, Phase, Picture, PlayerStats, Position, Rank, RankedQueue, Review,
    RiotStatus, RuneList, Side, Snapshot, Source, Team, Timer,
};
use serde_json::Value;
use tracing::debug;

use crate::following::{Following, Latest};
use crate::icons::Shop;
use crate::played::{Account, Played};
use crate::recommended::Ask;
use crate::review::review;
use crate::riot::Wanted;

pub const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";

/// The modes whose games Oxward shows: known ones with two teams. TFT stays
/// out because Riot forbids scouting during a game, Arena and Swarm because
/// they have no two teams, and a mode this version doesn't know to be safe.
const GAME_MODES: [&str; 11] = [
    "CLASSIC",
    "SWIFTPLAY",
    "ARAM",
    // ARAM: Mayhem.
    "KIWI",
    "URF",
    "ARURF",
    "ONEFORALL",
    "ULTBOOK",
    "NEXUSBLITZ",
    "BRAWL",
    PRACTICE_TOOL,
];
const PRACTICE_TOOL: &str = "PRACTICETOOL";

/// Solo/duo and flex.
const RANKED_QUEUES: [i64; 2] = [420, FLEX_QUEUE_ID];

/// Whether to look back at games in this mode.
pub(crate) fn looks_back_at(mode: &str) -> bool {
    mode != PRACTICE_TOOL && GAME_MODES.contains(&mode)
}

/// The game going on, or the last that was seen of one that just ended.
struct RunningGame {
    /// Kept from the start: the client forgets it after the game.
    queue: Option<i64>,
    /// In a fixed order, whatever the game's reply does.
    players: Vec<live::Player>,
}

impl RunningGame {
    fn team(&self, wanted: Side) -> impl Iterator<Item = &live::Player> {
        self.players
            .iter()
            .filter(move |p| side(&p.team) == Some(wanted))
    }
}

/// An older game that the player went back to.
struct Older {
    game: Played,
    /// When the last game at that moment started. With another last game, the
    /// look back is about that one again.
    last: i64,
}

pub struct State {
    champions: Champions,
    connected: bool,
    /// Who is signed in, once known.
    me: Option<RiotId>,
    /// The same, from the client only: a recording has no account code.
    account: Option<Account>,
    phase: Option<Phase>,
    stage: Stage,
    /// The queue and mode being played.
    flow: gameflow::Session,
    /// The champ select going on, and when the client last reported it.
    session: Option<(Session, Instant)>,
    game: Option<RunningGame>,
    /// The games to save once they are over.
    following: Following,
    /// The last game that was saved, of the account beside it.
    last_game: Option<Played>,
    last_game_of: Option<Account>,
    /// When the saved games of who is signed in started.
    saved: Vec<i64>,
    /// The game to look back at instead of the last one, if the player went to
    /// an older one.
    older: Option<Older>,
    /// Riot API data for the players on screen; `None` when the lookup
    /// failed.
    players: HashMap<RiotId, Option<PlayerInfo>>,
    riot: RiotStatus,
    /// Icons fetched so far, kept for the whole run. Behind an
    /// `Arc` so a snapshot is one pointer clone; adding an icon copies the
    /// map (of pointers to pixels) only while a snapshot still holds it.
    icons: Arc<HashMap<Picture, Icon>>,
    /// What each item costs, and which ones are boots. Empty until the
    /// client's item list is in, then kept like the icons.
    shop: Shop,
    /// The rune pages. Never in a replay, which has no client to ask for them.
    runes: Option<RuneList>,
    source: Source,
    demo: bool,
}

impl State {
    pub fn new(champions: Champions) -> Self {
        Self {
            champions,
            connected: false,
            me: None,
            account: None,
            phase: None,
            stage: Stage::default(),
            flow: gameflow::Session::default(),
            session: None,
            game: None,
            following: Following::default(),
            last_game: None,
            last_game_of: None,
            saved: Vec::new(),
            older: None,
            players: HashMap::new(),
            riot: RiotStatus::default(),
            icons: Arc::default(),
            shop: Shop::default(),
            runes: None,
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

    /// What the client's item list says arrived.
    pub fn set_shop(&mut self, shop: Shop) {
        self.shop = shop;
    }

    /// The rune pages for [`my_champion`](Self::my_champion).
    pub fn set_runes(&mut self, runes: Option<RuneList>) {
        self.runes = runes;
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

    /// The client closed: forget everything about it, except the games that
    /// aren't saved yet.
    pub fn disconnected(&mut self) {
        self.connected = false;
        self.me = None;
        self.account = None;
        self.phase = None;
        self.stage = Stage::default();
        self.following.disconnected();
        self.last_game = None;
        self.last_game_of = None;
        self.saved.clear();
        self.older = None;
        self.flow = gameflow::Session::default();
        self.game = None;
        self.end_champ_select();
    }

    /// The client said who is signed in.
    pub fn signed_in(&mut self, me: RiotId, account: Option<Account>) {
        self.me = Some(me);
        if let Some(account) = &account {
            self.following.set_account(account);
        }
        self.account = account;
    }

    /// Whether to ask the client who is signed in. Champ select also says who
    /// you are, but not with your account code.
    pub fn needs_account(&self) -> bool {
        self.connected && self.account.is_none()
    }

    pub fn account(&self) -> Option<&Account> {
        self.account.as_ref()
    }

    /// The games that Oxward saw being played and that aren't saved yet.
    pub fn following(&mut self) -> &mut Following {
        &mut self.following
    }

    /// The account to find the last saved game of, once somebody signed in.
    pub fn needs_last_game(&self) -> Option<&Account> {
        let account = self.account.as_ref();
        account.filter(|account| self.last_game_of.as_ref() != Some(account))
    }

    /// The last saved game of this account, if there is one.
    pub fn set_last_game(&mut self, account: Account, game: Option<Played>) {
        self.last_game = game;
        self.last_game_of = Some(account);
    }

    /// A game was saved. It can be older than the last one.
    pub fn game_saved(&mut self, game: Played) {
        let newer = self
            .last_game
            .as_ref()
            .is_none_or(|last| last.start <= game.start);
        if newer && self.last_game_of.as_ref() == Some(&game.account) {
            self.last_game = Some(game);
        }
    }

    /// When the saved games of who is signed in started.
    pub fn set_saved(&mut self, starts: Vec<i64>) {
        self.saved = starts;
    }

    /// Looks back at the game before the one on screen, or with `older` false at
    /// the one after it. `read` gets a saved game by its account and start.
    pub fn go_to_game(&mut self, older: bool, read: impl Fn(&Account, i64) -> Option<Played>) {
        let (Some(last), Some(account)) = (self.last_to_show().0, &self.account) else {
            return;
        };
        let last = last.start;
        let shown = self.older_than(last).map_or(last, |game| game.start);
        let there = |start: &i64| {
            if older {
                *start < shown
            } else {
                *start > shown && *start < last
            }
        };
        let mut starts: Vec<i64> = self.saved.iter().copied().filter(there).collect();
        // The nearest first. One that can't be read or shown is passed over.
        starts.sort_unstable_by_key(|start| start.abs_diff(shown));
        let mut games = starts.iter().filter_map(|start| read(account, *start));
        match games.find(|game| game.champion > 0) {
            Some(game) => self.older = Some(Older { game, last }),
            None if older => {}
            None => self.older = None,
        }
    }

    /// The game that the player went back to from the last one, which started
    /// then.
    fn older_than(&self, last: i64) -> Option<&Played> {
        let older = self.older.as_ref().filter(|older| older.last == last);
        older.map(|older| &older.game)
    }

    /// What the look back shows: the last game, or the older one that the player
    /// went to.
    fn look_back(&self) -> (Option<Review>, Option<Missing>) {
        let (last, missing) = self.last_to_show();
        let Some(last) = last else {
            return (None, missing);
        };
        let shown = self.older_than(last.start).unwrap_or(&last);
        let newer = self.saved.iter().filter(|start| **start > shown.start);
        // The last game counts as well when it isn't saved yet, and so does the
        // one that is still missing.
        let unsaved = last.start > shown.start && !self.saved.contains(&last.start);
        let games_ago = newer.count() + usize::from(unsaved) + usize::from(missing.is_some());
        let review = review(shown, |id| self.champion(id)).map(|review| Review {
            games_ago,
            has_older: self.saved.iter().any(|start| *start < shown.start),
            has_newer: last.start > shown.start,
            ..review
        });
        (review, missing)
    }

    /// Whether the client is somewhere with room for a look back: on the screens
    /// after a game, or before the next champ select.
    fn has_look_back(&self) -> bool {
        let waiting = matches!(
            self.phase,
            Some(Phase::Idle | Phase::Lobby | Phase::Matchmaking | Phase::ReadyCheck)
        );
        waiting || self.stage == Stage::PostGame
    }

    /// The last game to look back at, and why it isn't the one that just ended.
    ///
    /// After a game only that one: its screens are on. Later, until the next
    /// champ select, the last one there is.
    fn last_to_show(&self) -> (Option<Cow<'_, Played>>, Option<Missing>) {
        if !self.connected || self.session.is_some() || !self.has_look_back() {
            return (None, None);
        }
        let after_a_game = self.stage == Stage::PostGame;
        let last = self.last_game.as_ref().map(Cow::Borrowed);
        let account = self.account.as_ref();
        match self.following.latest(account, after_a_game) {
            Latest::In(played) => (Some(Cow::Owned(*played)), None),
            // A recording has no client to wait for.
            Latest::Missing(_) if self.source != Source::Live => (None, None),
            Latest::Missing(missing) if after_a_game => (None, Some(missing)),
            Latest::Missing(missing) => {
                let missing = last.is_some().then_some(missing);
                (last, missing)
            }
            Latest::Saved(start) if after_a_game => (last.filter(|g| g.start == start), None),
            Latest::Nothing if after_a_game => (None, None),
            Latest::Saved(_) | Latest::Nothing => (last, None),
        }
    }

    pub fn handle(&mut self, event: &LcuEvent) {
        match event.uri.as_str() {
            GAMEFLOW_PHASE_PATH => {
                if let Some(phase) = event.data.as_str() {
                    self.set_phase(phase);
                }
            }
            champ_select::SESSION_PATH if event.is_delete() => self.end_champ_select(),
            champ_select::SESSION_PATH => {
                if let Some(session) = read(event, serde_json::from_value) {
                    self.champ_select(session);
                }
            }
            gameflow::SESSION_PATH => {
                if let Some(flow) = read(event, serde_json::from_value) {
                    self.gameflow(flow);
                }
            }
            end_of_game::STATS_PATH => {
                // `null` when the screen closes.
                let parse = serde_json::from_value::<Option<StatsBlock>>;
                if let Some(Some(lanes)) = read(event, parse) {
                    self.following.lanes(lanes);
                }
            }
            ranked::LP_CHANGE_PATH => {
                let parse = serde_json::from_value::<Option<LpChange>>;
                if let Some(Some(lp)) = read(event, parse) {
                    self.following.lp(lp);
                }
            }
            // Only in a recording: live, the lists come from the game itself.
            live::PLAYER_LIST_PATH => {
                if let Some(players) = read(event, serde_json::from_value) {
                    self.game_players(players);
                }
            }
            _ => {}
        }
    }

    pub fn set_phase(&mut self, phase: &str) {
        self.stage = Stage::of(phase);
        self.follow();
        let phase = phase_from_client(phase);
        let shows = shows_game(&phase);
        self.phase = Some(phase);
        // The next time it is about the last game again.
        if !self.has_look_back() {
            self.older = None;
        }
        if !shows {
            self.game = None;
            self.forget_unwanted();
        }
    }

    /// The queue or mode changed.
    pub fn gameflow(&mut self, flow: gameflow::Session) {
        self.flow = flow;
        self.follow();
    }

    /// Where the client is now, after Oxward wasn't there to see it get there.
    /// Both at once: the game doesn't go with the phase from before, nor the
    /// phase with the game from before.
    pub fn catch_up(&mut self, flow: Option<gameflow::Session>, phase: &str) {
        if let Some(flow) = flow {
            self.flow = flow;
        }
        self.set_phase(phase);
    }

    /// Keeps track of which games are played and which are over. Called for
    /// both the phase and the game, because either can come first.
    fn follow(&mut self) {
        let wanted = !self.flow.is_custom() && looks_back_at(self.flow.mode());
        let game = self.flow.game_id().filter(|_| wanted);
        let queue = self.flow.queue();
        let ranked = queue.is_some_and(|queue| RANKED_QUEUES.contains(&queue));
        let account = self.account.as_ref();
        match (self.stage, game) {
            (Stage::Playing, Some(id)) => self.following.playing(id, ranked, account),
            (Stage::PostGame, _) => {
                let game = game.map(|id| (id, ranked));
                self.following.post_game(game, account);
            }
            (Stage::Playing, None) | (Stage::Elsewhere, _) => self.following.elsewhere(),
        }
    }

    /// Whether the client is on the screens after a game.
    pub fn on_post_game_screens(&self) -> bool {
        self.stage == Stage::PostGame
    }

    pub fn champ_select(&mut self, session: Session) {
        // The client is asked who is signed in, but a recording can't be.
        if self.me.is_none() {
            self.me = session
                .my_team
                .iter()
                .find(|p| p.cell_id == session.local_player_cell_id)
                .filter(|p| p.lookup_allowed())
                .map(|p| RiotId::new(&p.game_name, &p.tag_line));
        }
        self.session = Some((session, Instant::now()));
    }

    /// Whether to ask the game for its players.
    pub fn wants_game(&self) -> bool {
        self.phase == Some(Phase::InGame) && self.follows_mode()
    }

    fn follows_mode(&self) -> bool {
        GAME_MODES.contains(&self.flow.mode())
    }

    /// The game's list of players arrived. An empty one means that the game is
    /// still loading; a late one, for a game already left, is ignored.
    pub fn game_players(&mut self, mut players: Vec<live::Player>) {
        let known_teams = players.iter().all(|p| side(&p.team).is_some());
        if players.is_empty()
            || !known_teams
            || !self.follows_mode()
            || !self.phase.as_ref().is_some_and(shows_game)
        {
            return;
        }
        // The reply changes its order during the game. Without a fixed one,
        // that would start the lookups over. Of the rows that look alike, the
        // own one comes first and the others go by the name on the scoreboard.
        // Hidden players keep the order of the reply: nothing about them may
        // depend on their name.
        players.sort_by_cached_key(|p| {
            let shown = p.riot_id();
            let champion = p.champion_name.clone();
            (
                position_order(&p.position),
                champion,
                !self.is_me(p),
                shown.is_none(),
                shown,
            )
        });
        let queue = match &self.game {
            Some(game) => game.queue,
            None => self.flow.queue(),
        };
        if let Some(me) = players.iter().find(|p| self.is_me(p))
            && let Some(side) = side(&me.team)
        {
            let team = match side {
                Side::Blue => 100,
                Side::Red => 200,
            };
            self.following.set_you(team, self.champion_id(me));
        }
        self.game = Some(RunningGame { queue, players });
        self.forget_unwanted();
    }

    /// Riot API data for one player arrived.
    pub fn player_info(&mut self, id: RiotId, mut info: PlayerInfo) {
        if !self.is_wanted(&id) {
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

    /// One player couldn't be looked up.
    pub fn player_unavailable(&mut self, id: RiotId) {
        if self.is_wanted(&id) && !matches!(self.players.get(&id), Some(Some(_))) {
            self.players.insert(id, None);
        }
    }

    pub fn in_champ_select(&self) -> bool {
        self.session.is_some()
    }

    /// The champion the signed-in player has locked in champ select, or else
    /// hovers.
    pub fn my_champion(&self) -> Option<Champion> {
        self.champion(self.my_row()?.shown_champion().0)
    }

    /// The signed-in player in champ select.
    fn my_row(&self) -> Option<&Player> {
        let (session, _) = self.session.as_ref()?;
        let mut team = session.my_team.iter();
        team.find(|p| p.cell_id == session.local_player_cell_id)
    }

    /// What to ask League's recommended rune pages for. `None` without a
    /// champion.
    pub fn recommended_ask(&self) -> Option<Ask> {
        let has_pages = |map: &i64| perks::RECOMMENDED_MAPS.contains(map);
        Some(Ask {
            champion: self.my_champion()?,
            role: self.my_row()?.assigned_position.clone(),
            map: self.flow.map().filter(has_pages),
        })
    }

    fn is_wanted(&self, id: &RiotId) -> bool {
        self.wanted().players.contains(id)
    }

    /// Drops the lookups of players who are no longer on screen. The others
    /// stay: when champ select turns into a game with the same players, nobody
    /// asks for them again.
    fn forget_unwanted(&mut self) {
        // Champ select ends before the game has a list of players.
        if self.session.is_none() && self.game.is_none() && self.wants_game() {
            return;
        }
        let wanted = self.wanted().players;
        self.players.retain(|id, _| wanted.contains(id));
    }

    /// The players to look up, those of champ select or else of the game: only
    /// the ones the game shows by name.
    pub fn wanted(&self) -> Wanted {
        if let Some((session, _)) = &self.session {
            return Wanted::from_session(session);
        }
        let Some(game) = &self.game else {
            return Wanted::default();
        };
        Wanted {
            queue: game.queue,
            players: self
                .in_screen_order(game)
                .filter_map(|player| self.shown_in_game(player))
                .collect(),
            games: false,
        }
    }

    /// The players to look up, each with the champion they show (0 for
    /// none). Same gate and order as [`wanted`](Self::wanted): hidden players
    /// are not in it.
    pub fn wanted_champions(&self) -> Vec<(RiotId, i64)> {
        if let Some((session, _)) = &self.session {
            return session
                .my_team
                .iter()
                .filter(|p| p.lookup_allowed())
                .map(|p| (RiotId::new(&p.game_name, &p.tag_line), p.shown_champion().0))
                .collect();
        }
        let players = self.game.iter().flat_map(|game| self.in_screen_order(game));
        players
            .filter_map(|p| Some((self.shown_in_game(p)?, self.champion_id(p))))
            .collect()
    }

    /// The icons the screen shows, in the order to fetch them, each once. In
    /// champ select the allies' (hovered or locked) first, then the locked
    /// enemies, then the bans. In a game the champions, then the items. Of a game
    /// that is over, your champion.
    pub fn wanted_icons(&self) -> Vec<Picture> {
        let mut pictures = Vec::new();
        // 0 and -1 mean "nothing", the same test as `champion` below.
        let mut add = |id: i64, picture: fn(i64) -> Picture| {
            if id > 0 && !pictures.contains(&picture(id)) {
                pictures.push(picture(id));
            }
        };
        if let Some((session, _)) = &self.session {
            let allies = session.my_team.iter().map(|p| p.shown_champion().0);
            let enemies = session.their_team.iter().map(|p| p.champion_id);
            let bans = session.shown_bans();
            let bans = bans.my_team_bans.iter().chain(&bans.their_team_bans);
            for id in allies.chain(enemies).chain(bans.copied()) {
                add(id, Picture::Champion);
            }
        } else if let Some(review) = self.look_back().0 {
            add(review.champion.id, Picture::Champion);
        } else if let Some(game) = &self.game {
            for player in self.in_screen_order(game) {
                add(self.champion_id(player), Picture::Champion);
            }
            for item in self.in_screen_order(game).flat_map(|p| &p.items) {
                add(item.item_id, Picture::Item);
            }
        }
        pictures
    }

    pub fn end_champ_select(&mut self) {
        self.session = None;
        self.forget_unwanted();
    }

    fn is_me(&self, player: &live::Player) -> bool {
        self.me
            .as_ref()
            .is_some_and(|me| player.is_account(&me.game_name, &me.tag_line))
    }

    /// Who a player in the game is, for their name and their lookup. The one
    /// gate for both: `None` unless the game shows it. It always shows you your
    /// own name, also while the others' are hidden.
    fn shown_in_game(&self, player: &live::Player) -> Option<RiotId> {
        if self.is_me(player) {
            return self.me.clone();
        }
        player.shown_id().map(|(name, tag)| RiotId::new(name, tag))
    }

    /// The signed-in player's side; `None` while Oxward doesn't know who that
    /// is.
    fn my_side(&self, game: &RunningGame) -> Option<Side> {
        let me = game.players.iter().find(|p| self.is_me(p));
        me.and_then(|p| side(&p.team))
    }

    /// The two sides, the signed-in player's first.
    fn sides(&self, game: &RunningGame) -> [Side; 2] {
        match self.my_side(game) {
            Some(Side::Red) => [Side::Red, Side::Blue],
            _ => [Side::Blue, Side::Red],
        }
    }

    /// Everyone in the game, team by team.
    fn in_screen_order<'a>(
        &self,
        game: &'a RunningGame,
    ) -> impl Iterator<Item = &'a live::Player> + use<'a> {
        self.sides(game)
            .into_iter()
            .flat_map(|side| game.team(side))
    }

    /// 0 when Oxward doesn't know the champion.
    fn champion_id(&self, player: &live::Player) -> i64 {
        player
            .champion_key()
            .and_then(|alias| self.champions.id_by_alias(alias))
            .unwrap_or(0)
    }

    pub fn snapshot(&self) -> Snapshot {
        let (review, missing) = self.look_back();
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
            game: self
                .game
                .as_ref()
                .filter(|_| self.session.is_none() && review.is_none())
                .map(|game| self.game_snapshot(game)),
            review,
            missing,
            runes: self.runes.clone(),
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
            lookup: self.lookup(
                player
                    .lookup_allowed()
                    .then(|| RiotId::new(&player.game_name, &player.tag_line)),
                champion_id,
                queue,
            ),
        }
    }

    fn game_snapshot(&self, game: &RunningGame) -> Game {
        let my_side = self.my_side(game);
        Game {
            queue: game.queue,
            teams: self.sides(game).map(|side| Team {
                side,
                players: game
                    .team(side)
                    .map(|p| self.game_player(p, my_side == Some(side), game.queue))
                    .collect(),
            }),
        }
    }

    /// `ally` is only true when Oxward knows that they are on your team.
    fn game_player(&self, player: &live::Player, ally: bool, queue: Option<i64>) -> GamePlayer {
        let champion_id = self.champion_id(player);
        let id = self.shown_in_game(player);
        GamePlayer {
            position: position_from_client(&player.position),
            champion: self.champion(champion_id).or_else(|| {
                (!player.champion_name.is_empty()).then(|| Champion {
                    id: 0,
                    name: player.champion_name.clone(),
                })
            }),
            me: self.is_me(player),
            bot: player.is_bot,
            riot_id: id.as_ref().map(RiotId::to_string),
            lookup: without_games(self.lookup(id, champion_id, queue)),
            level: count(player.level),
            dead: player.is_dead,
            kills: count(player.scores.kills),
            deaths: count(player.scores.deaths),
            assists: count(player.scores.assists),
            creep_score: count(player.scores.creep_score),
            // Far too low for the enemy jungler: 20 where the scoreboard said
            // 105. Your own team's is right (docs/recording.md).
            creep_score_is_minimum: !ally
                && position_from_client(&player.position) == Position::Jungle,
            items: self.items(player),
            item_value: self.item_value(player),
            item_value_missing: self.item_value_missing(player),
        }
    }

    /// The most expensive first, as on the scoreboard, so the two are easy to
    /// compare. Items that cost the same, or whose price isn't known, stay in
    /// the order of their slots.
    fn items(&self, player: &live::Player) -> Vec<Item> {
        let mut items: Vec<Item> = player
            .items
            .iter()
            .map(|item| Item {
                id: item.item_id,
                name: item.display_name.clone(),
                slot: count(item.slot),
                count: count(item.count),
            })
            .collect();
        let price = |item: &Item| self.shop.prices.get(&item.id).copied().unwrap_or(0);
        items.sort_by_key(|item| (Reverse(price(item)), item.slot));
        items
    }

    /// What everything the player holds costs in the shop. `None` until the
    /// prices are in, or when one of the items has no known price: the sum
    /// would be too low, and nobody could tell.
    fn item_value(&self, player: &live::Player) -> Option<u32> {
        if self.shop.prices.is_empty() {
            return None;
        }
        player.items.iter().try_fold(0_u32, |sum, item| {
            let price = self.shop.prices.get(&item.item_id)?;
            // An item that is there counts, even if the game stops saying how
            // many there are.
            let number = count(item.count).max(1);
            Some(sum.saturating_add(price.saturating_mul(number)))
        })
    }

    /// How much [`item_value`](Self::item_value) may be too low at most. The
    /// role quest moves a bot laner's boots to a slot that the game's API leaves
    /// out (docs/recording.md). Boots that aren't in the list may be there, or
    /// not bought yet: the API doesn't tell the two apart. So it is the price of
    /// the most expensive pair.
    fn item_value_missing(&self, player: &live::Player) -> u32 {
        let Shop { prices, boots } = &self.shop;
        let has_boots = player.items.iter().any(|i| boots.contains(&i.item_id));
        if position_from_client(&player.position) != Position::Bottom || has_boots {
            return 0;
        }
        let known = boots.iter().filter_map(|id| prices.get(id));
        known.copied().max().unwrap_or(u32::MAX)
    }

    /// `id` is `None` for a player who may not be looked up.
    fn lookup(&self, id: Option<RiotId>, champion_id: i64, queue: Option<i64>) -> Lookup {
        let lookups_on = matches!(self.riot, RiotStatus::Starting | RiotStatus::On(_));
        let Some(id) = id.filter(|_| lookups_on) else {
            return Lookup::Off;
        };
        match self.players.get(&id) {
            None => Lookup::Loading,
            Some(None) => Lookup::Failed,
            Some(Some(info)) => Lookup::Done(player_stats(info, champion_id, queue)),
        }
    }

    /// `None` for "no champion" (0, or -1 for an empty ban); `#id` when the
    /// name isn't known.
    pub fn champion(&self, id: i64) -> Option<Champion> {
        (id > 0).then(|| Champion {
            id,
            name: self
                .champions
                .name(id)
                .map_or_else(|| format!("#{id}"), str::to_owned),
        })
    }
}

/// The data of an event, or `None` with a line in the log. `Error` leaves out
/// what serde's own message could quote from it.
fn read<T>(event: &LcuEvent, parse: fn(Value) -> serde_json::Result<T>) -> Option<T> {
    parse(event.data.clone())
        .map_err(|e| debug!("{}: {}", event.uri, oxward_lcu::Error::from(e)))
        .ok()
}

/// Where the client is, as far as looking back at a game goes. Finer than
/// [`Phase`]: a game that is only starting may never begin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    Playing,
    PostGame,
    #[default]
    Elsewhere,
}

impl Stage {
    fn of(phase: &str) -> Self {
        match phase {
            "InProgress" | "Reconnect" => Self::Playing,
            "WaitingForStats" | "PreEndOfGame" | "EndOfGame" => Self::PostGame,
            _ => Self::Elsewhere,
        }
    }
}

/// The phases in which the scoreboard is on screen: during a game, and after it
/// until the player leaves the post-game screens.
fn shows_game(phase: &Phase) -> bool {
    matches!(phase, Phase::InGame | Phase::Reconnect | Phase::PostGame)
}

fn side(team: &str) -> Option<Side> {
    match team {
        "ORDER" => Some(Side::Blue),
        "CHAOS" => Some(Side::Red),
        _ => None,
    }
}

/// The game's numbers are never negative; if one is, it is no number to show.
fn count(number: i64) -> u32 {
    u32::try_from(number).unwrap_or(0)
}

/// What to show about one player while they show `champion_id` in `queue`.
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

/// Recent games help to choose a champion, but not any more once the game is
/// on. The allies' are still known from champ select; the enemies' would have
/// to be looked up.
fn without_games(lookup: Lookup) -> Lookup {
    match lookup {
        Lookup::Done(stats) => Lookup::Done(PlayerStats {
            recent: None,
            on_champion: None,
            ..stats
        }),
        other => other,
    }
}

/// Says which queue the rank is from when it isn't the obvious one.
fn rank(entry: Option<&LeagueEntry>, queue: Option<i64>) -> Rank {
    let expected = match queue {
        Some(FLEX_QUEUE_ID) => RankedQueue::Flex,
        _ => RankedQueue::Solo,
    };
    let from = |entry: &LeagueEntry| match entry.queue_type.as_str() {
        RANKED_FLEX => RankedQueue::Flex,
        _ => RankedQueue::Solo,
    };
    match entry {
        None => Rank::Unranked,
        Some(entry) => Rank::Ranked {
            tier: entry.tier.clone(),
            division: entry.rank.clone(),
            lp: entry.league_points,
            instead: Some(from(entry)).filter(|&queue| queue != expected),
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

/// Champ select says `top` and `` for none, the game and the recommended rune
/// pages `TOP` and `NONE`.
pub(crate) fn position_from_client(position: &str) -> Position {
    match position.to_ascii_lowercase().as_str() {
        "" | "none" => Position::None,
        "top" => Position::Top,
        "jungle" => Position::Jungle,
        "middle" => Position::Middle,
        "bottom" => Position::Bottom,
        "utility" => Position::Support,
        _ => Position::Other(position.to_owned()),
    }
}

/// From top to support, the way the scoreboard lists a team.
fn position_order(position: &str) -> u8 {
    match position_from_client(position) {
        Position::Top => 0,
        Position::Jungle => 1,
        Position::Middle => 2,
        Position::Bottom => 3,
        Position::Support => 4,
        Position::Other(_) | Position::None => 5,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use oxward_lcu::champ_select::ChampionSummary;
    use oxward_riot::league::RANKED_SOLO;
    use oxward_riot::mastery::ChampionMastery;
    use oxward_riot::players::GameResult;
    use oxward_ui::{format, text};
    use serde_json::json;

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
    fn my_champion_is_that_of_the_own_row_locked_or_hovered() {
        let id = |me: i64, locked: i64, hovered: i64| {
            let session = serde_json::from_value(json!({
                "localPlayerCellId": me,
                "myTeam": [
                    {"cellId": 3, "championId": 222},
                    {"cellId": 4, "championId": locked, "championPickIntent": hovered},
                ],
            }));
            state_with(session.unwrap()).my_champion().map(|c| c.id)
        };
        assert_eq!(id(4, 0, 0), None);
        assert_eq!(id(4, 0, 103), Some(103));
        assert_eq!(id(4, 103, 22), Some(103));
        assert_eq!(id(3, 103, 0), Some(222));
        // Nobody on the team is you.
        assert_eq!(id(-1, 103, 0), None);

        let mut state = state_with(session(103));
        assert_eq!(state.my_champion().unwrap().name, "Ahri");
        state.end_champ_select();
        assert_eq!(state.my_champion(), None);
    }

    #[test]
    fn recommended_runes_are_for_your_champion_role_and_map() {
        let mut state = State::new(Champions::from_pairs([(103, "Ahri".to_owned())]));
        let on = |state: &mut State, map: i64| {
            state.gameflow(serde_json::from_value(json!({"map": {"id": map}})).unwrap());
        };
        let pick = |champion: i64, role: &str| {
            let session = json!({
                "localPlayerCellId": 4,
                "myTeam": [
                    {"cellId": 3, "championId": 222, "assignedPosition": "bottom"},
                    {"cellId": 4, "championPickIntent": champion, "assignedPosition": role},
                ],
            });
            serde_json::from_value::<Session>(session).unwrap()
        };
        on(&mut state, 11);
        assert_eq!(state.recommended_ask(), None, "no champ select");
        state.champ_select(pick(0, "utility"));
        assert_eq!(state.recommended_ask(), None, "no champion");

        let ask = |role: &str, map| {
            Some(Ask {
                champion: Champion {
                    id: 103,
                    name: "Ahri".to_owned(),
                },
                role: role.to_owned(),
                map,
            })
        };
        state.champ_select(pick(103, "utility"));
        assert_eq!(state.recommended_ask(), ask("utility", Some(11)));
        state.champ_select(pick(103, ""));
        on(&mut state, 12);
        assert_eq!(state.recommended_ask(), ask("", Some(12)));
        // Arena, and a client that doesn't say: League would answer with the
        // pages for the Rift.
        for map in [30, 0] {
            on(&mut state, map);
            assert_eq!(state.recommended_ask(), ask("", None), "{map}");
        }
        on(&mut state, 11);
        state.end_champ_select();
        assert_eq!(state.recommended_ask(), None, "champ select is over");
    }

    #[test]
    fn shows_the_rank_of_the_queue_being_played() {
        let solo = entry(RANKED_SOLO, "GOLD", "II", 45);
        let flex = entry(RANKED_FLEX, "SILVER", "I", 10);
        let info = PlayerInfo {
            ranks: Some(vec![solo.clone(), flex.clone()]),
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

        // Another queue's rank says more than "Unranked".
        let only = |entry: &LeagueEntry| PlayerInfo {
            ranks: Some(vec![entry.clone()]),
            ..PlayerInfo::default()
        };
        for queue in [Some(420), Some(450), None] {
            let shown = shown(&only(&flex), queue);
            assert_eq!(shown.as_deref(), Some("Silver I 10 LP (flex)"));
        }
        assert_eq!(
            shown(&only(&solo), Some(440)).as_deref(),
            Some("Gold II 45 LP (solo)")
        );
        let unranked = PlayerInfo {
            ranks: Some(vec![]),
            ..PlayerInfo::default()
        };
        assert_eq!(shown(&unranked, Some(440)).as_deref(), Some("Unranked"));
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

    mod game {
        //! The running game: who is shown, looked up and marked as "you".

        use oxward_ui::model::GamePlayer;

        use super::*;

        /// A row of the game's player list. `shown` is what the game puts on the
        /// screen: the Riot ID, or the champion's name for a hidden player.
        fn row(id: &str, shown: &str, team: &str, position: &str, champion: &str) -> Value {
            let (name, tag) = id.split_once('#').unwrap();
            json!({
                "riotId": id, "riotIdGameName": name, "riotIdTagLine": tag, "summonerName": shown,
                "team": team, "position": position, "championName": champion,
                "rawChampionName": format!("game_character_displayname_{champion}"),
                "level": 3, "scores": {"kills": 1, "deaths": 2, "assists": 3, "creepScore": 40},
                "items": [{"itemID": 1001, "displayName": "Boots", "slot": 1, "count": 1}],
            })
        }

        fn event(uri: &str, data: Value) -> LcuEvent {
            LcuEvent {
                uri: uri.into(),
                event_type: "Update".into(),
                data,
            }
        }

        fn flow(mode: &str) -> LcuEvent {
            let session = json!({"gameData": {"queue": {"id": 420, "gameMode": mode}}});
            event(gameflow::SESSION_PATH, session)
        }

        fn list(rows: &[Value]) -> LcuEvent {
            event(live::PLAYER_LIST_PATH, json!(rows))
        }

        /// In a ranked game with Riot lookups on, without a player list yet.
        fn in_game(me: Option<&str>) -> State {
            let mut state = State::new(Champions::from_summaries([
                ChampionSummary {
                    id: 103,
                    name: "Ahri".into(),
                    alias: "Ahri".into(),
                },
                ChampionSummary {
                    id: 62,
                    name: "Wukong".into(),
                    alias: "MonkeyKing".into(),
                },
            ]));
            state.connected();
            state.set_riot(RiotStatus::On("euw1".into()));
            if let Some((name, tag)) = me.and_then(|id| id.split_once('#')) {
                state.signed_in(RiotId::new(name, tag), Account::of(name));
            }
            state.handle(&flow("CLASSIC"));
            state.set_phase("InProgress");
            state
        }

        /// Red against blue, with "me" on red, in no particular order.
        fn four_shown() -> Vec<Value> {
            vec![
                row("Alice#A", "Alice#A", "ORDER", "JUNGLE", "Ahri"),
                row("Bob#B", "Bob#B", "CHAOS", "UTILITY", "MonkeyKing"),
                row("Carol#C", "Carol#C", "ORDER", "TOP", "Garen"),
                row("Me#M", "Me#M", "CHAOS", "TOP", "Ahri"),
            ]
        }

        fn players(state: &State) -> Vec<GamePlayer> {
            let [first, second] = state.snapshot().game.expect("a game").teams;
            first.players.into_iter().chain(second.players).collect()
        }

        fn names(ids: &[RiotId]) -> Vec<String> {
            ids.iter().map(RiotId::to_string).collect()
        }

        #[test]
        fn a_hidden_players_real_name_goes_nowhere() {
            let mut state = in_game(Some("Me#M"));
            state.handle(&list(&[
                row("Sneaky#SNK", "Ahri", "ORDER", "TOP", "Ahri"),
                row("Lurker#LRK", "Wukong", "CHAOS", "TOP", "MonkeyKing"),
                row("Me#M", "Garen", "CHAOS", "JUNGLE", "Garen"),
            ]));

            // The game shows you your own name, so only that one is there.
            assert_eq!(names(&state.wanted().players), ["Me#M"]);
            let wanted: Vec<RiotId> = state.wanted_champions().into_iter().map(|w| w.0).collect();
            assert_eq!(names(&wanted), ["Me#M"]);
            for player in players(&state) {
                assert_eq!(player.riot_id.is_some(), player.me);
                assert_eq!(player.lookup == Lookup::Loading, player.me);
            }
            // Data that comes in for them anyway is dropped.
            state.player_info(RiotId::new("Sneaky", "SNK"), PlayerInfo::default());
            assert!(state.players.is_empty());

            // What a view prints. The snapshot's own `Debug` leaves every name
            // out, so it would prove nothing here.
            let printed = text::game(&state.snapshot().game.expect("a game"));
            assert!(printed.contains("Me#M"), "{printed}");
            let shown: Vec<_> = players(&state).into_iter().map(|p| p.riot_id).collect();
            let everything = format!("{shown:?} {printed}");
            for secret in ["Sneaky", "SNK", "Lurker", "LRK"] {
                assert!(!everything.contains(secret), "{secret}");
            }
        }

        #[test]
        fn without_a_known_account_nobody_is_you_and_your_hidden_row_stays_hidden() {
            let mut state = in_game(None);
            state.handle(&list(&[
                row("Me#M", "Ahri", "CHAOS", "TOP", "Ahri"),
                row("Alice#A", "Garen", "ORDER", "TOP", "Garen"),
            ]));
            assert!(state.wanted().players.is_empty());
            for player in players(&state) {
                assert_eq!((player.me, player.riot_id), (false, None));
            }
            assert_eq!(state.snapshot().game.unwrap().teams[0].side, Side::Blue);

            // The client says who is signed in a moment later.
            assert!(state.needs_account());
            state.signed_in(RiotId::new("Me", "M"), Account::of("p-me"));
            assert!(!state.needs_account());
            assert_eq!(names(&state.wanted().players), ["Me#M"]);
            assert_eq!(state.snapshot().game.unwrap().teams[0].side, Side::Red);
        }

        #[test]
        fn your_team_comes_first_by_position_whatever_the_order_of_the_list() {
            let mut state = in_game(Some("Me#M"));
            let mut rows = four_shown();
            state.handle(&list(&rows));
            let order = ["Me#M", "Bob#B", "Carol#C", "Alice#A"];
            let wanted = state.wanted();
            assert_eq!(wanted.queue, Some(420));
            assert_eq!(names(&wanted.players), order);
            assert!(!wanted.games);
            let shown: Vec<_> = players(&state).into_iter().map(|p| p.riot_id).collect();
            assert_eq!(shown, order.map(|id| Some(id.to_owned())));

            // The same request, so the lookups don't start over.
            for _ in 0..rows.len() {
                rows.rotate_left(1);
                state.handle(&list(&rows));
                assert_eq!(state.wanted(), wanted);
            }
        }

        #[test]
        fn a_game_shows_no_recent_games() {
            let mut state = in_game(Some("Me#M"));
            state.handle(&list(&four_shown()));
            let info = PlayerInfo {
                ranks: Some(vec![]),
                recent: Some(vec![GameResult {
                    champion_id: 103,
                    win: true,
                    kills: 1,
                    deaths: 1,
                    assists: 1,
                }]),
                ..PlayerInfo::default()
            };
            state.player_info(RiotId::new("Me", "M"), info);
            let shown = PlayerStats {
                rank: Some(Rank::Unranked),
                ..PlayerStats::default()
            };
            assert_eq!(players(&state)[0].lookup, Lookup::Done(shown));
        }

        #[test]
        fn a_player_shows_what_the_scoreboard_does() {
            let mut state = in_game(Some("Me#M"));
            state.handle(&list(&four_shown()));
            let all = players(&state);
            let me = GamePlayer {
                position: Position::Top,
                champion: Some(Champion {
                    id: 103,
                    name: "Ahri".into(),
                }),
                me: true,
                riot_id: Some("Me#M".into()),
                lookup: Lookup::Loading,
                level: 3,
                kills: 1,
                deaths: 2,
                assists: 3,
                creep_score: 40,
                items: vec![Item {
                    id: 1001,
                    name: "Boots".into(),
                    slot: 1,
                    count: 1,
                }],
                ..GamePlayer::default()
            };
            assert_eq!(all[0], me);
            // The alias differs from the name; an unknown one keeps the game's.
            let champion = |n: usize| all[n].champion.clone().unwrap();
            assert_eq!((champion(1).id, &*champion(1).name), (62, "Wukong"));
            assert_eq!((champion(2).id, &*champion(2).name), (0, "Garen"));
            // Champions first, each picture once, none for the unknown one.
            assert_eq!(
                state.wanted_icons(),
                [
                    Picture::Champion(103),
                    Picture::Champion(62),
                    Picture::Item(1001)
                ]
            );
        }

        #[test]
        fn only_the_enemy_junglers_cs_is_a_minimum() {
            // The players whose CS is only a minimum, by champion.
            let minimum = |me: Option<&str>, rows: &[Value]| -> Vec<String> {
                let mut state = in_game(me);
                state.handle(&list(rows));
                players(&state)
                    .into_iter()
                    .filter(|p| p.creep_score_is_minimum)
                    .map(|p| p.champion.unwrap().name)
                    .collect()
            };
            let rows = [
                row("Top#A", "Top#A", "ORDER", "TOP", "Garen"),
                row("Jungle#A", "Jungle#A", "ORDER", "JUNGLE", "Vi"),
                row("Jungle#B", "Jungle#B", "CHAOS", "JUNGLE", "Elise"),
                row("Support#B", "Support#B", "CHAOS", "UTILITY", "Lulu"),
            ];
            assert_eq!(minimum(Some("Jungle#A"), &rows), ["Elise"]);
            assert_eq!(minimum(Some("Top#A"), &rows), ["Elise"]);
            assert_eq!(minimum(Some("Support#B"), &rows), ["Vi"]);
            // Either could be the enemy.
            assert_eq!(minimum(None, &rows), ["Vi", "Elise"]);

            // Your row still tells your team while names are hidden.
            let hidden = [
                row("Jungle#A", "Vi", "ORDER", "JUNGLE", "Vi"),
                row("Jungle#B", "Elise", "CHAOS", "JUNGLE", "Elise"),
            ];
            assert_eq!(minimum(Some("Jungle#A"), &hidden), ["Elise"]);

            // No positions, no junglers.
            let aram = [
                row("One#A", "One#A", "ORDER", "NONE", "Vi"),
                row("Two#B", "Two#B", "CHAOS", "", "Elise"),
            ];
            assert!(minimum(Some("One#A"), &aram).is_empty());
        }

        #[test]
        fn item_value_is_what_everything_they_hold_costs() {
            let with_items = |id: &str, team: &str, items: Value| {
                let mut row = row(id, id, team, "TOP", "Ahri");
                row["items"] = items;
                row
            };
            let mut state = in_game(Some("Me#M"));
            state.handle(&list(&[
                with_items(
                    "Me#M",
                    "ORDER",
                    json!([
                        {"itemID": 1001, "slot": 0, "count": 1},
                        {"itemID": 2003, "slot": 1, "count": 3},
                        {"itemID": 3340, "slot": 6, "count": 1},
                    ]),
                ),
                with_items("Rival#R", "CHAOS", json!([])),
            ]));
            let values = |state: &State| -> Vec<Option<u32>> {
                players(state).iter().map(|p| p.item_value).collect()
            };
            let lead = |state: &State| {
                let lead = state.snapshot().game.unwrap().item_lead();
                lead.map(|lead| lead.value)
            };

            // Until the prices are in, also for somebody without items: a 0
            // would look like a price.
            assert_eq!(values(&state), [None, None]);
            assert_eq!(lead(&state), None);

            // Boots, three potions, and a ward that is free.
            let shop = Shop {
                prices: HashMap::from([(1001, 300), (2003, 50), (3340, 0)]),
                ..Shop::default()
            };
            state.set_shop(shop.clone());
            assert_eq!(values(&state), [Some(450), Some(0)]);
            assert_eq!(lead(&state), Some(450));

            // Without a count it is one item, not none.
            let odd = json!([{"itemID": 1001, "slot": 0}]);
            state.handle(&list(&[with_items("Me#M", "ORDER", odd)]));
            assert_eq!(values(&state), [Some(300)]);

            // An item without a known price: no value, rather than too low.
            let unknown = json!([{"itemID": 1001, "count": 1}, {"itemID": 9999, "count": 1}]);
            state.handle(&list(&[
                with_items("Me#M", "ORDER", unknown),
                with_items("Rival#R", "CHAOS", json!([])),
            ]));
            assert_eq!(values(&state), [None, Some(0)]);
            assert_eq!(lead(&state), None);

            // The next game needs no new prices.
            state.disconnected();
            assert_eq!(state.shop, shop);
        }

        #[test]
        fn a_bot_laner_without_boots_may_have_the_most_expensive_pair() {
            let mut state = in_game(Some("Me#M"));
            state.set_shop(Shop {
                prices: HashMap::from([(1001, 300), (3111, 1_250), (3006, 1_100), (3031, 3_500)]),
                boots: HashSet::from([1001, 3006, 3111]),
            });
            // What may be missing, for each item list of `position`.
            let missing = |state: &mut State, position: &str| {
                [vec![3031], vec![3031, 1001], vec![]].map(|ids: Vec<i64>| {
                    let mut row = row("Me#M", "Me#M", "ORDER", position, "Ahri");
                    row["items"] = ids.iter().map(|id| json!({"itemID": id})).collect();
                    state.handle(&list(&[row]));
                    players(state)[0].item_value_missing
                })
            };
            assert_eq!(missing(&mut state, "BOTTOM"), [1_250, 0, 1_250]);
            for position in ["TOP", "JUNGLE", "MIDDLE", "UTILITY", "NONE", ""] {
                assert_eq!(missing(&mut state, position), [0; 3], "{position}");
            }

            // A list that doesn't say which items are boots: anything is
            // possible, so no lead is certain.
            state.set_shop(Shop {
                prices: HashMap::from([(1001, 300), (3031, 3_500)]),
                ..Shop::default()
            });
            assert_eq!(missing(&mut state, "BOTTOM"), [u32::MAX; 3]);
        }

        #[test]
        fn items_are_listed_like_on_the_scoreboard() {
            let mut state = in_game(Some("Me#M"));
            // What Tab showed as Bami's Cinder, Chain Vest, Doran's Shield, Ruby
            // Crystal, Refillable Potion and Control Ward came in this order.
            let mut row = row("Me#M", "Me#M", "ORDER", "TOP", "Ahri");
            let ids = [1054, 1031, 2031, 2055, 6660, 1028, 3340];
            let slots = (0..).zip(ids);
            row["items"] = slots
                .map(|(slot, id)| json!({"itemID": id, "slot": slot, "count": 1}))
                .collect();
            state.handle(&list(&[row]));
            let shown = |state: &State| -> Vec<i64> {
                players(state)[0].items.iter().map(|i| i.id).collect()
            };
            assert_eq!(shown(&state), ids, "by slot, without prices");

            let prices = [450, 800, 150, 75, 900, 400, 0];
            state.set_shop(Shop {
                prices: ids.into_iter().zip(prices).collect(),
                ..Shop::default()
            });
            assert_eq!(shown(&state), [6660, 1031, 1054, 1028, 2031, 2055, 3340]);
        }

        #[test]
        fn a_bot_is_a_bot_and_never_looked_up() {
            let mut state = in_game(Some("Me#M"));
            let mut bot = row("Annie Bot#BOT", "Annie Bot#BOT", "ORDER", "", "Annie");
            bot["isBot"] = json!(true);
            state.handle(&list(&[bot, row("Me#M", "Me#M", "ORDER", "", "Ahri")]));
            let bots: Vec<_> = players(&state).into_iter().filter(|p| p.bot).collect();
            assert_eq!(bots.len(), 1);
            assert_eq!(bots[0].riot_id, None);
            assert_eq!(bots[0].lookup, Lookup::Off);
            assert_eq!(names(&state.wanted().players), ["Me#M"]);
        }

        #[test]
        fn only_known_modes_with_two_teams_are_followed() {
            for mode in ["TFT", "CHERRY", "STRAWBERRY", "BANANA", ""] {
                let mut state = in_game(Some("Me#M"));
                state.handle(&flow(mode));
                assert!(!state.wants_game(), "{mode}");
                state.handle(&list(&four_shown()));
                assert_eq!(state.snapshot().game, None, "{mode}");
                assert!(state.wanted().players.is_empty(), "{mode}");
            }
            for mode in GAME_MODES {
                let mut state = in_game(Some("Me#M"));
                state.handle(&flow(mode));
                assert!(state.wants_game(), "{mode}");
            }
            // A third team in a mode that should have two.
            let mut state = in_game(Some("Me#M"));
            let mut rows = four_shown();
            rows.push(row("Dave#D", "Dave#D", "NEUTRAL", "", "Garen"));
            state.handle(&list(&rows));
            assert_eq!(state.snapshot().game, None);
        }

        #[test]
        fn the_game_stays_until_the_post_game_screens_are_left() {
            let mut state = in_game(Some("Me#M"));
            assert_eq!(state.snapshot().game, None, "still loading");
            state.handle(&list(&[]));
            assert_eq!(state.snapshot().game, None, "still loading");

            state.handle(&list(&four_shown()));
            for phase in ["Reconnect", "InProgress", "WaitingForStats", "EndOfGame"] {
                state.set_phase(phase);
                assert!(state.snapshot().game.is_some(), "{phase}");
                // Only a running game is asked for more.
                assert_eq!(state.wants_game(), phase == "InProgress", "{phase}");
            }
            state.player_info(RiotId::new("Bob", "B"), PlayerInfo::default());
            state.set_phase("Lobby");
            assert_eq!(state.snapshot().game, None);
            assert!(state.wanted().players.is_empty() && state.players.is_empty());
            // A last list that comes in late doesn't bring it back.
            state.handle(&list(&four_shown()));
            assert_eq!(state.snapshot().game, None);

            let mut state = in_game(Some("Me#M"));
            state.handle(&list(&four_shown()));
            state.disconnected();
            assert_eq!(state.snapshot().game, None);
            assert!(!state.wants_game());
            assert_eq!(state.me, None, "another account may sign in");
        }

        #[test]
        fn lookups_survive_from_champ_select_into_the_game() {
            let mut state = in_game(None);
            // Your own row in champ select says who you are, as in a replay.
            state.champ_select(session(103));
            assert!(state.me.is_some());
            // But not with your account code, so the client is still asked.
            assert!(state.needs_account());
            let id = RiotId::new("Player1", "TAG1");
            state.player_info(id.clone(), PlayerInfo::default());

            // The first list can come in before champ select is over.
            state.handle(&list(&[row(
                "Player1#TAG1",
                "Player1#TAG1",
                "ORDER",
                "",
                "Ahri",
            )]));
            assert_eq!(state.snapshot().game, None, "champ select goes first");
            state.end_champ_select();
            // Nobody new to ask for, so losing the answer would be for good.
            assert!(state.players.contains_key(&id));
            assert!(matches!(players(&state)[0].lookup, Lookup::Done(_)));
        }

        /// In One for All a team plays one champion, without positions in the
        /// reply to tell the rows apart.
        #[test]
        fn rows_of_the_same_champion_keep_their_places() {
            let lux = |id: &str, shown: &str, level: i64| {
                let mut row = row(id, shown, "ORDER", "", "Lux");
                row["level"] = json!(level);
                row
            };
            let mut rows = vec![
                lux("Alice#A", "Alice#A", 3),
                lux("Bob#B", "Bob#B", 4),
                lux("Sneaky#SNK", "Lux", 5),
                lux("Lurker#LRK", "Lux", 6),
                lux("Carol#C", "Carol#C", 7),
            ];
            let mut state = in_game(None);
            state.handle(&flow("ONEFORALL"));
            state.handle(&list(&rows));
            let levels = |state: &State| -> Vec<u64> {
                players(state).iter().map(|p| u64::from(p.level)).collect()
            };
            let wanted = state.wanted();
            assert_eq!(wanted.players.len(), 3);
            for _ in 0..rows.len() {
                rows.rotate_left(1);
                rows.swap(0, 1);
                state.handle(&list(&rows));
                let levels = levels(&state);
                assert_eq!(levels[..3], [3, 4, 7]);
                // Hidden players come last, in the order of the reply.
                let reply = rows.iter().map(|r| r["level"].as_u64().unwrap());
                let hidden: Vec<u64> = reply.filter(|l| [5, 6].contains(l)).collect();
                assert_eq!(levels[3..], hidden);
                assert_eq!(state.wanted(), wanted);
            }

            // With all names hidden, the own row still has a fixed place.
            let mut state = in_game(Some("Lurker#LRK"));
            state.handle(&flow("ONEFORALL"));
            for _ in 0..rows.len() {
                rows.rotate_left(1);
                state.handle(&list(&rows));
                assert_eq!(levels(&state)[0], 6);
            }
        }

        /// The order of the recordings: the game has started, champ select
        /// ends, and only then is there a list of players.
        #[test]
        fn lookups_wait_for_the_first_list_after_champ_select() {
            let id = RiotId::new("Player1", "TAG1");
            let started = || {
                let mut state = in_game(None);
                state.set_phase("ChampSelect");
                state.champ_select(session(103));
                state.player_info(RiotId::new("Player1", "TAG1"), PlayerInfo::default());
                state.set_phase("GameStart");
                state.set_phase("InProgress");
                state.end_champ_select();
                state
            };
            let mut state = started();
            state.handle(&list(&[row(
                "Player1#TAG1",
                "Player1#TAG1",
                "ORDER",
                "",
                "Ahri",
            )]));
            assert!(matches!(players(&state)[0].lookup, Lookup::Done(_)));

            // The game never got going: nothing is kept for it.
            let mut state = started();
            assert!(state.players.contains_key(&id));
            state.set_phase("Lobby");
            assert!(state.players.is_empty());
            let mut state = started();
            state.disconnected();
            assert!(state.players.is_empty());

            // A dodge ends champ select without a game.
            let mut state = in_game(None);
            state.set_phase("ChampSelect");
            state.champ_select(session(103));
            state.player_info(id, PlayerInfo::default());
            state.end_champ_select();
            assert!(state.players.is_empty());
        }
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

        /// In a draft the client says your role from the start, and your
        /// champion as soon as you hover it.
        #[test]
        fn a_recorded_draft_asks_for_runes_for_the_assigned_role() {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../oxward-lcu/tests/fixtures/normal.jsonl");
            let mut state = State::new(Champions::default());
            state.connected();
            let mut asks = Vec::new();
            for line in std::fs::read_to_string(path).unwrap().lines() {
                state.handle(&LcuEvent::from_frame(line).unwrap());
                let ask = state.recommended_ask();
                let ask = ask.map(|ask| (ask.champion.id, ask.role, ask.map));
                if asks.last() != Some(&ask) {
                    asks.push(ask);
                }
            }
            // The same from the first hover until champ select is over.
            let asked = Some((56, "jungle".to_owned(), Some(11)));
            assert_eq!(asks, [None, asked, None]);
        }

        /// Every state of a recorded game from its first player list on, with
        /// what is wanted then.
        fn recorded_game(file: &str) -> Vec<(Game, Wanted)> {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../oxward-lcu/tests/fixtures")
                .join(file);
            let mut state = State::new(Champions::default());
            state.connected();
            state.set_riot(RiotStatus::On("euw1".into()));
            // Boots and Berserker's Greaves, the only ones the bot laners buy.
            state.set_shop(Shop {
                boots: HashSet::from([1001, 3006]),
                ..Shop::default()
            });
            let mut games = Vec::new();
            for line in std::fs::read_to_string(path).unwrap().lines() {
                state.handle(&LcuEvent::from_frame(line).unwrap());
                if let Some(game) = state.snapshot().game {
                    games.push((game, state.wanted()));
                }
            }
            // The recordings end on the post-game screens.
            assert!(state.snapshot().game.is_some(), "{file}");
            state.set_phase("Lobby");
            assert_eq!(state.snapshot().game, None, "{file}");
            games
        }

        #[test]
        fn a_recorded_normal_game_shows_and_looks_up_all_ten() {
            let games = recorded_game("normal.jsonl");
            let first = &games[0].1;
            assert_eq!((first.queue, first.players.len()), (Some(400), 10));
            assert!(!first.games);
            for (game, wanted) in &games {
                assert_eq!(wanted, first, "the same from start to end");
                let [mine, theirs] = &game.teams;
                assert_eq!(mine.players.iter().filter(|p| p.me).count(), 1);
                assert_eq!(theirs.players.iter().filter(|p| p.me).count(), 0);
                // In the order of the screen: your team first.
                let players = mine.players.iter().chain(&theirs.players);
                for (player, id) in players.zip(&wanted.players) {
                    assert_eq!(player.riot_id, Some(id.to_string()));
                    assert_eq!(player.lookup, Lookup::Loading);
                }
                // Only the enemy jungler's CS is that far off.
                let minimum = |team: &Team| -> Vec<Position> {
                    let players = team.players.iter();
                    let wrong = players.filter(|p| p.creep_score_is_minimum);
                    wrong.map(|p| p.position.clone()).collect()
                };
                assert_eq!(minimum(mine), []);
                assert_eq!(minimum(theirs), [Position::Jungle]);
                for team in [mine, theirs] {
                    let positions = team.players.iter().map(|p| p.position.clone());
                    assert!(positions.eq([
                        Position::Top,
                        Position::Jungle,
                        Position::Middle,
                        Position::Bottom,
                        Position::Support,
                    ]));
                }
            }
        }

        /// Both bot laners buy boots, and both lose them from the list at level
        /// 8, after their role quest.
        #[test]
        fn a_recorded_bot_laners_item_value_is_a_minimum_again_after_the_quest() {
            let games = recorded_game("normal.jsonl");
            for team in 0..2 {
                let mut minimum: Vec<bool> = games
                    .iter()
                    .map(|(game, _)| &game.teams[team].players)
                    .inspect(|players| {
                        let others = players.iter().filter(|p| p.position != Position::Bottom);
                        assert!(others.into_iter().all(|p| p.item_value_missing == 0));
                    })
                    .map(|players| players[3].item_value_missing > 0)
                    .collect();
                minimum.dedup();
                assert_eq!(minimum, [true, false, true], "team {team}");
            }
        }

        #[test]
        fn a_recorded_game_with_hidden_names_shows_and_looks_up_only_you() {
            for (game, wanted) in recorded_game("hidden_names.jsonl") {
                assert_eq!(wanted.queue, Some(2400));
                assert_eq!(wanted.players, [RiotId::new("Player1", "TAG1")]);
                let [mine, theirs] = &game.teams;
                assert_eq!((mine.players.len(), theirs.players.len()), (5, 5));
                assert_eq!(mine.players.iter().filter(|p| p.me).count(), 1);
                for player in mine.players.iter().chain(&theirs.players) {
                    assert_eq!(player.riot_id.is_some(), player.me);
                    assert_eq!(player.lookup != Lookup::Off, player.me);
                    assert_eq!(player.position, Position::None);
                    assert!(!player.creep_score_is_minimum);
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

    /// Which games are looked back at, and when they are over.
    mod looking_back {
        use std::path::Path;

        use oxward_lcu::GameId;

        use super::*;
        use crate::played::samples::{self, account};

        const GAME: i64 = 7_000_000_001;

        fn state() -> State {
            let maokai = ChampionSummary {
                id: 57,
                name: "Maokai".into(),
                alias: "Maokai".into(),
            };
            let mut state = State::new(Champions::from_summaries([maokai]));
            state.connected();
            state.signed_in(RiotId::new("Player2", "TAG2"), Some(account()));
            state
        }

        /// What the client's gameflow session says about a game.
        fn flow(queue: i64, mode: &str, custom: bool) -> gameflow::Session {
            serde_json::from_value(json!({"gameData": {
                "gameId": GAME, "isCustomGame": custom,
                "queue": {"id": queue, "gameMode": mode},
            }}))
            .unwrap()
        }

        fn event(uri: &str, data: &str) -> LcuEvent {
            LcuEvent {
                uri: uri.to_owned(),
                event_type: "Update".to_owned(),
                data: serde_json::from_str(data).unwrap(),
            }
        }

        fn to_ask(state: &mut State) -> Vec<GameId> {
            state.following().to_ask(&account())
        }

        fn arrive(state: &mut State) {
            let game = Box::new(samples::game());
            let timeline = Some(samples::timeline());
            state
                .following()
                .arrived(GameId::new(GAME), game, timeline, true);
        }

        #[test]
        fn a_game_is_followed_from_its_start_until_its_end() {
            let mut state = state();
            // The id is there near the end of champ select.
            state.set_phase("ChampSelect");
            state.gameflow(flow(440, "CLASSIC", false));
            state.set_phase("GameStart");
            assert!(state.following().ids().is_empty(), "it may never begin");
            for phase in ["InProgress", "Reconnect", "InProgress"] {
                state.set_phase(phase);
                assert_eq!(state.following().ids(), [GameId::new(GAME)]);
                assert!(to_ask(&mut state).is_empty(), "{phase}");
            }
            for phase in ["WaitingForStats", "PreEndOfGame", "EndOfGame", "Lobby"] {
                state.set_phase(phase);
                assert_eq!(to_ask(&mut state), [GameId::new(GAME)], "{phase}");
            }
        }

        #[test]
        fn the_end_of_a_game_may_be_missed() {
            let in_game = || {
                let mut state = state();
                state.gameflow(flow(440, "CLASSIC", false));
                state.set_phase("InProgress");
                state
            };
            // The connection dropped, or the PC slept.
            for phase in ["Lobby", "None", "ChampSelect"] {
                let mut state = in_game();
                state.set_phase(phase);
                assert_eq!(to_ask(&mut state), [GameId::new(GAME)], "{phase}");
            }
            // The client closed.
            let mut state = in_game();
            state.disconnected();
            assert_eq!(to_ask(&mut state), [GameId::new(GAME)]);
            assert_eq!(state.account(), None);
        }

        #[test]
        fn a_game_that_has_yet_to_start_is_not_followed_after_a_reconnect() {
            for phase in ["InProgress", "EndOfGame"] {
                let mut state = state();
                state.gameflow(flow(440, "CLASSIC", false));
                state.set_phase(phase);
                // The connection was gone until the next champ select.
                let next = json!({"gameData": {
                    "gameId": GAME + 1, "queue": {"id": 440, "gameMode": "CLASSIC"},
                }});
                state.catch_up(serde_json::from_value(next).ok(), "ChampSelect");
                assert_eq!(to_ask(&mut state), [GameId::new(GAME)], "{phase}");
                assert_eq!(state.following().ids().len(), 1, "{phase}");
            }
        }

        #[test]
        fn starting_late_follows_a_game_too() {
            // During the game, where the session comes after the phase.
            let mut state = state();
            state.set_phase("InProgress");
            state.gameflow(flow(440, "CLASSIC", false));
            assert_eq!(state.following().ids(), [GameId::new(GAME)]);

            // On the post-game screens.
            let mut state = super::looking_back::state();
            state.catch_up(Some(flow(440, "CLASSIC", false)), "EndOfGame");
            assert!(state.on_post_game_screens());
            assert_eq!(to_ask(&mut state), [GameId::new(GAME)]);

            // Back in the lobby the id may still be there, but it may also be
            // that of a game long ago. The client's list has it, if it was one.
            let mut state = super::looking_back::state();
            state.gameflow(flow(440, "CLASSIC", false));
            state.set_phase("Lobby");
            assert!(state.following().ids().is_empty());
        }

        #[test]
        fn other_games_are_not_followed() {
            for (queue, mode, custom) in [
                (3140, "PRACTICETOOL", true),
                (3140, "PRACTICETOOL", false),
                // In the same mode as a drafted one.
                (0, "CLASSIC", true),
                (1100, "TFT", false),
                (1700, "CHERRY", false),
            ] {
                let mut state = state();
                state.gameflow(flow(queue, mode, custom));
                for phase in ["InProgress", "WaitingForStats", "EndOfGame", "Lobby"] {
                    state.set_phase(phase);
                    assert!(state.following().ids().is_empty(), "{mode}, {phase}");
                }
            }
        }

        #[test]
        fn only_a_ranked_game_waits_for_its_lp() {
            for (queue, ranked) in [(420, true), (440, true), (400, false), (450, false)] {
                let mut state = state();
                state.gameflow(flow(queue, "CLASSIC", false));
                state.set_phase("InProgress");
                state.set_phase("EndOfGame");
                arrive(&mut state);
                state.handle(&event(end_of_game::STATS_PATH, samples::LANES));
                let ready = state.following().take_finished().len() == 1;
                assert_eq!(ready, !ranked, "{queue}");
                state.handle(&event(ranked::LP_CHANGE_PATH, samples::LP));
                let ready = state.following().take_finished().len() == 1;
                assert_eq!(ready, ranked, "{queue}");
            }
        }

        #[test]
        fn closing_the_screens_takes_nothing_back() {
            let mut state = state();
            state.gameflow(flow(440, "CLASSIC", false));
            state.set_phase("InProgress");
            state.set_phase("PreEndOfGame");
            for (path, reply) in [
                (end_of_game::STATS_PATH, samples::LANES),
                (ranked::LP_CHANGE_PATH, samples::LP),
            ] {
                state.handle(&event(path, reply));
                state.handle(&event(path, "null"));
                state.handle(&event(path, "{}"));
            }
            arrive(&mut state);
            let finished = state.following().take_finished();
            assert_eq!(finished[0].opponent, Some(28));
            assert_eq!(finished[0].rank.as_ref().unwrap().change, 21);
        }

        #[test]
        fn the_scoreboard_says_who_you_are_when_the_screens_did_not() {
            let mut state = state();
            state.gameflow(flow(440, "CLASSIC", false));
            state.set_phase("InProgress");
            let row = |id: &str, team: &str, champion: &str| {
                json!({
                    "riotId": id, "riotIdGameName": id.split('#').next(),
                    "riotIdTagLine": id.split('#').nth(1), "summonerName": id,
                    "team": team, "rawChampionName": format!("game_character_displayname_{champion}"),
                    "championName": champion,
                })
            };
            let list = json!([
                row("Player7#TAG7", "CHAOS", "Evelynn"),
                row("Player2#TAG2", "ORDER", "Maokai"),
            ]);
            state.handle(&event(live::PLAYER_LIST_PATH, &list.to_string()));
            state.set_phase("WaitingForStats");
            state.set_phase("Lobby");
            arrive(&mut state);
            assert_eq!(state.following().take_finished()[0].champion, 57);
        }

        /// The game of the samples as it was saved.
        fn saved(start: i64) -> Played {
            let game = samples::game();
            let you = crate::played::find_you(&game, 100, 57).unwrap();
            Played {
                start,
                ..Played::new(
                    account(),
                    &game,
                    Some(&samples::timeline()),
                    you,
                    None,
                    None,
                )
            }
        }

        /// What is on screen, in short.
        fn on_screen(state: &State) -> String {
            let snapshot = state.snapshot();
            let parts = [
                snapshot.champ_select.is_some(),
                snapshot.game.is_some(),
                snapshot.review.is_some(),
            ];
            assert!(
                parts.iter().filter(|shown| **shown).count() <= 1,
                "{parts:?}"
            );
            let what = ["champ select", "game", "review"];
            let shown = parts.iter().position(|shown| *shown);
            let shown = shown.map_or("nothing", |place| what[place]);
            match snapshot.missing {
                Some(missing) => format!("{shown}, {missing:?}"),
                None => shown.to_owned(),
            }
        }

        #[test]
        fn the_last_game_stays_until_the_next_champ_select() {
            let mut state = state();
            assert_eq!(state.needs_last_game(), Some(&account()));
            state.set_last_game(account(), Some(saved(5)));
            assert_eq!(state.needs_last_game(), None);
            for phase in ["None", "Lobby", "Matchmaking", "ReadyCheck"] {
                state.set_phase(phase);
                assert_eq!(on_screen(&state), "review", "{phase}");
                assert_eq!(state.wanted_icons(), [Picture::Champion(57)], "{phase}");
            }
            state.set_phase("ChampSelect");
            assert_eq!(on_screen(&state), "nothing", "its data isn't in yet");
            state.champ_select(session(57));
            assert_eq!(on_screen(&state), "champ select");
            state.end_champ_select();
            // Nor while the next game loads, or in a mode without a scoreboard.
            for phase in ["GameStart", "InProgress", "Reconnect", "TerminatedInError"] {
                state.set_phase(phase);
                assert_eq!(on_screen(&state), "nothing", "{phase}");
            }
            state.disconnected();
            assert_eq!(on_screen(&state), "nothing");
        }

        #[test]
        fn nobody_sees_the_games_of_another_account() {
            let mut state = state();
            state.set_last_game(account(), Some(saved(5)));
            state.set_phase("Lobby");
            state.disconnected();
            state.connected();
            let other = Account::of("puuid-9").unwrap();
            state.signed_in(RiotId::new("Player9", "TAG9"), Some(other.clone()));
            state.set_phase("Lobby");
            assert_eq!(on_screen(&state), "nothing");
            assert_eq!(state.needs_last_game(), Some(&other));
            state.set_last_game(other, None);
            // A game of the first one that comes in late.
            state.game_saved(saved(9));
            assert_eq!(on_screen(&state), "nothing");
        }

        #[test]
        fn nobody_sees_what_is_still_coming_for_another_account() {
            // The first one closed the client before the game was there, or
            // before its timeline was.
            for without_timeline in [false, true] {
                let mut state = just_ended();
                if without_timeline {
                    let (id, game) = (GameId::new(GAME), Box::new(samples::game()));
                    state.following().arrived(id, game, None, false);
                    assert_eq!(on_screen(&state), "review");
                }
                state.disconnected();
                state.connected();
                state.set_phase("Lobby");
                assert_eq!(on_screen(&state), "nothing", "nobody is signed in yet");
                let other = Account::of("puuid-9").unwrap();
                state.signed_in(RiotId::new("Player9", "TAG9"), Some(other.clone()));
                assert_eq!(on_screen(&state), "nothing");
                // With a last game of their own there is no line about it either.
                let mine = Played {
                    account: other.clone(),
                    ..saved(3)
                };
                state.set_last_game(other, Some(mine));
                assert_eq!(on_screen(&state), "review");

                // It is still there for the one who played it.
                state.disconnected();
                state.connected();
                state.set_phase("Lobby");
                state.signed_in(RiotId::new("Player2", "TAG2"), Some(account()));
                state.set_last_game(account(), Some(saved(5)));
                let expected = if without_timeline {
                    "review"
                } else {
                    "review, Waiting"
                };
                assert_eq!(on_screen(&state), expected);
            }
        }

        /// A ranked game that just ended, with an older one saved.
        fn just_ended() -> State {
            let mut state = state();
            state.set_last_game(account(), Some(saved(5)));
            state.gameflow(flow(440, "CLASSIC", false));
            state.set_phase("InProgress");
            let row = json!({
                "riotId": "Player2#TAG2", "riotIdGameName": "Player2", "riotIdTagLine": "TAG2",
                "summonerName": "Player2#TAG2", "team": "ORDER", "championName": "Maokai",
                "rawChampionName": "game_character_displayname_Maokai",
            });
            let list = json!([row]).to_string();
            state.handle(&event(live::PLAYER_LIST_PATH, &list));
            assert_eq!(on_screen(&state), "game");
            state.set_phase("WaitingForStats");
            state
        }

        #[test]
        fn after_a_game_the_look_back_takes_the_place_of_the_scoreboard() {
            let mut state = just_ended();
            assert_eq!(on_screen(&state), "game, Waiting");
            arrive(&mut state);
            assert_eq!(on_screen(&state), "review");
            assert_eq!(state.snapshot().review.unwrap().rank, None);
            state.handle(&event(ranked::LP_CHANGE_PATH, samples::LP));
            assert!(state.snapshot().review.unwrap().rank.is_some());
            state.handle(&event(end_of_game::STATS_PATH, samples::LANES));
            for played in state.following().take_finished() {
                state.game_saved(played);
            }
            for phase in ["PreEndOfGame", "EndOfGame", "Lobby", "None"] {
                state.set_phase(phase);
                assert_eq!(on_screen(&state), "review", "{phase}");
                assert!(state.snapshot().review.unwrap().rank.is_some());
            }
        }

        #[test]
        fn says_so_when_an_older_game_is_shown() {
            let mut state = just_ended();
            state.set_phase("Lobby");
            assert_eq!(on_screen(&state), "review, Waiting");
            state.following().gave_up(GameId::new(GAME));
            assert_eq!(on_screen(&state), "review, NotGiven");
            let mut state = just_ended();
            state.following().gave_up(GameId::new(GAME));
            assert_eq!(on_screen(&state), "game, NotGiven");
            // Without an older one there is only the phase.
            let mut state = just_ended();
            state.set_last_game(account(), None);
            state.set_phase("Lobby");
            assert_eq!(on_screen(&state), "nothing");
            // It comes in the end.
            arrive(&mut state);
            assert_eq!(on_screen(&state), "review");
        }

        #[test]
        fn a_game_that_does_not_count_shows_what_it_did_before() {
            // A remake: the scoreboard, and then the game before.
            let mut state = just_ended();
            let remake = samples::with(
                samples::GAME,
                &[("/endOfGameResult", json!("Abort_Unexpected"))],
            );
            let remake = Box::new(serde_json::from_value(remake).unwrap());
            let id = GameId::new(GAME);
            state
                .following()
                .arrived(id, remake, Some(samples::timeline()), true);
            assert_eq!(on_screen(&state), "game");
            state.set_phase("Lobby");
            assert!(state.following().take_finished().is_empty());
            assert_eq!(on_screen(&state), "review");

            // A custom game, and one of a mode that Oxward doesn't follow.
            for (mode, custom) in [("CLASSIC", true), ("TFT", false), ("CHERRY", false)] {
                let mut state = super::looking_back::state();
                state.set_last_game(account(), Some(saved(5)));
                state.gameflow(flow(1, mode, custom));
                for phase in ["InProgress", "WaitingForStats", "EndOfGame"] {
                    state.set_phase(phase);
                    assert_eq!(on_screen(&state), "nothing", "{mode}, {phase}");
                }
                state.set_phase("Lobby");
                assert_eq!(on_screen(&state), "review", "{mode}");
            }
        }

        #[test]
        fn a_recording_waits_for_nothing() {
            let mut state = just_ended();
            state.set_source(Source::Replay {
                name: "a.jsonl".into(),
                finished: false,
            });
            assert_eq!(on_screen(&state), "game");
        }

        #[test]
        fn an_older_game_that_is_saved_later_does_not_take_over() {
            let mut state = state();
            state.set_last_game(account(), None);
            state.set_phase("Lobby");
            for (start, shown) in [(5, 5), (3, 5), (9, 9)] {
                state.game_saved(saved(start));
                assert_eq!(state.last_game.as_ref().unwrap().start, shown);
            }
        }

        /// How many games ago the one on screen was, when it started, and which
        /// arrows there are.
        fn place(state: &State) -> (usize, i64, &'static str) {
            let last = state.last_to_show().0.expect("nothing to look back at");
            let shown = state.older_than(last.start).unwrap_or(&last).start;
            let review = state.snapshot().review.unwrap();
            let arrows = match (review.has_older, review.has_newer) {
                (true, true) => "both",
                (true, false) => "older",
                (false, true) => "newer",
                (false, false) => "none",
            };
            (review.games_ago, shown, arrows)
        }

        /// Reads games that are all there.
        fn read(_: &Account, start: i64) -> Option<Played> {
            Some(saved(start))
        }

        /// In the lobby, with three saved games.
        fn with_games() -> State {
            let mut state = state();
            state.set_phase("Lobby");
            state.set_last_game(account(), Some(saved(9)));
            // In the order of the file, which isn't always that of the games.
            state.set_saved(vec![5, 9, 3]);
            state
        }

        #[test]
        fn goes_back_through_the_saved_games_and_returns() {
            let mut state = with_games();
            assert_eq!(place(&state), (0, 9, "older"));
            // Nothing after the last one.
            state.go_to_game(false, read);
            assert_eq!(place(&state), (0, 9, "older"));
            for expected in [(1, 5, "both"), (2, 3, "newer"), (2, 3, "newer")] {
                state.go_to_game(true, read);
                assert_eq!(place(&state), expected);
            }
            for expected in [(1, 5, "both"), (0, 9, "older")] {
                state.go_to_game(false, read);
                assert_eq!(place(&state), expected);
            }

            // Only this game, and none at all.
            state.set_saved(vec![9]);
            assert_eq!(place(&state), (0, 9, "none"));
            let mut state = super::looking_back::state();
            state.set_phase("Lobby");
            state.go_to_game(true, read);
            assert_eq!(on_screen(&state), "nothing");
        }

        #[test]
        fn an_older_game_has_its_own_icon() {
            let mut state = with_games();
            state.go_to_game(true, |_, start| {
                Some(Played {
                    champion: 64,
                    ..saved(start)
                })
            });
            assert_eq!(state.wanted_icons(), [Picture::Champion(64)]);
            assert_eq!(state.snapshot().review.unwrap().champion.id, 64);
        }

        #[test]
        fn a_game_that_cannot_be_read_is_passed_over() {
            // One that is gone, and one without a champion.
            for broken in [None, Some(Played::default())] {
                let read = |account: &Account, start: i64| match start {
                    5 => broken.clone(),
                    _ => read(account, start),
                };
                let mut state = with_games();
                state.go_to_game(true, read);
                assert_eq!(place(&state).1, 3);
                state.go_to_game(false, read);
                assert_eq!(place(&state).1, 9);
            }
            let mut state = with_games();
            state.go_to_game(true, |_, _| None);
            assert_eq!(place(&state).1, 9, "it stays where it is");
        }

        #[test]
        fn a_new_game_brings_the_look_back_to_the_last_one() {
            let mut state = with_games();
            state.go_to_game(true, read);
            state.game_saved(saved(4));
            assert_eq!(place(&state).1, 5, "that one is older than the last");
            state.game_saved(saved(12));
            state.set_saved(vec![5, 9, 3, 4, 12]);
            assert_eq!(place(&state), (0, 12, "older"));
        }

        #[test]
        fn after_something_else_it_is_about_the_last_game_again() {
            for phase in ["ChampSelect", "InProgress"] {
                let mut state = with_games();
                state.go_to_game(true, read);
                state.set_phase("Matchmaking");
                assert_eq!(place(&state).1, 5, "still looking at it");
                state.set_phase(phase);
                state.set_phase("Lobby");
                assert_eq!(place(&state).1, 9, "{phase}");
            }
        }

        #[test]
        fn counts_a_game_that_is_not_there_yet() {
            let mut state = just_ended();
            state.set_saved(vec![3, 5]);
            state.set_phase("Lobby");
            assert_eq!(on_screen(&state), "review, Waiting");
            assert_eq!(place(&state), (1, 5, "older"));
            state.go_to_game(true, read);
            assert_eq!(place(&state), (2, 3, "newer"));

            // It is in, but not in the file yet.
            arrive(&mut state);
            let last = samples::game().game_creation;
            assert_eq!(place(&state), (0, last, "older"));
            state.go_to_game(true, read);
            assert_eq!(place(&state), (1, 5, "both"));
            state.set_saved(vec![3, 5, last]);
            assert_eq!(place(&state), (1, 5, "both"));
        }

        #[test]
        fn another_account_starts_at_its_own_last_game() {
            let mut state = with_games();
            state.go_to_game(true, read);
            state.disconnected();
            state.connected();
            let other = Account::of("puuid-9").unwrap();
            state.signed_in(RiotId::new("Player9", "TAG9"), Some(other.clone()));
            state.set_phase("Lobby");
            // Even one that started at the same moment.
            state.set_last_game(other, Some(saved(9)));
            assert_eq!(place(&state), (0, 9, "none"));
        }

        /// The ids that a recording makes Oxward follow, and whether they are
        /// over at the end.
        fn followed(recording: &str) -> (usize, usize) {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../oxward-lcu/tests/fixtures")
                .join(recording);
            let text = std::fs::read_to_string(path).unwrap();
            let mut state = state();
            for event in text.lines().filter_map(LcuEvent::from_frame) {
                state.handle(&event);
            }
            let over = to_ask(&mut state).len();
            (state.following().ids().len(), over)
        }

        #[test]
        fn recorded_sessions_follow_the_games_that_count() {
            assert_eq!(followed("normal.jsonl"), (1, 1));
            assert_eq!(followed("hidden_names.jsonl"), (1, 1));
            assert_eq!(followed("aram_mayhem.jsonl"), (1, 1));
            assert_eq!(followed("dodge.jsonl"), (0, 0));
            assert_eq!(followed("practice_tool.jsonl"), (0, 0));
        }
    }
}
