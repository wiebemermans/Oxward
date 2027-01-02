//! Plain data for the screens. The app shell builds it from the client's
//! and the Riot API's data; the views only draw it.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Everything there is to show at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub client: Client,
    pub riot: RiotStatus,
    /// Only while champ select is on.
    pub champ_select: Option<ChampSelect>,
    /// The game being played, or just played. Only while champ select isn't on.
    pub game: Option<Game>,
    /// The last game that is over. Never together with one of the two above.
    pub review: Option<Review>,
    /// Why [`review`](Self::review) isn't about the game that just ended.
    pub missing: Option<Missing>,
    /// The rune buttons. Only in a live champ select, once you show a champion.
    pub runes: Option<RuneList>,
    /// Where the data comes from.
    pub source: Source,
    /// True only while showing made-up player data, so a view can label it.
    /// Demo data never mixes with live data (see `--demo`).
    pub demo: bool,
    /// The icons fetched so far. One shared map rather than a field on every
    /// [`Champion`]: the icons arrive later than the names, and each snapshot
    /// only clones this pointer.
    pub icons: Arc<HashMap<Picture, Icon>>,
}

/// What an icon shows. Champions and items have ids of their own, and the
/// two overlap (champion 1001 could exist one day; item 1001 does).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    /// A champion, by its id.
    Champion(i64),
    /// An item, by its id.
    Item(i64),
}

/// An icon as ready pixels, so the window makes no calls and no decoding of
/// its own.
#[derive(Clone, PartialEq, Eq)]
pub struct Icon {
    /// Width and height in pixels; icons are square.
    pub size: u32,
    /// `size * size` pixels, four bytes each (red, green, blue, alpha), alpha
    /// not multiplied into the colour. Shared, so cloning an icon is cheap.
    pub rgba: Arc<[u8]>,
}

impl fmt::Debug for Icon {
    /// Without the pixels: a snapshot's `Debug` would fill the screen.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Icon({0}x{0})", self.size)
    }
}

/// What the window asks the app shell to do. The window makes no calls
/// itself; the shell decides what a command means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Read the Riot API key (and server) from `.env` again, after the user
    /// put a new one there.
    ReloadKey,
    /// Save the rune page that is selected in the client for the champion with
    /// this id. The id is that of the button, so a swap at the same moment
    /// can't save it for another one.
    SaveRunes(i64),
    /// Put the rune page saved for this champion into the client.
    ImportRunes(i64),
    /// Put the [`RecommendedPage`] with this id into the client.
    ImportRecommended(u64),
    /// Look back at the game before the one on screen.
    OlderGame,
    /// Look back at the game after the one on screen.
    NewerGame,
}

/// The rune pages for the champion you show in champ select.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuneList {
    pub champion: Champion,
    /// Those League recommends. `None` until the client has answered, empty
    /// when there are none.
    pub recommended: Option<Vec<RecommendedPage>>,
    pub own: OwnPage,
    pub status: RuneStatus,
}

/// The rune page you saved for a champion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnPage {
    /// There is none.
    Missing,
    /// It is the recommended page with [`RecommendedPage::yours`] set, so that
    /// no page is on screen twice.
    Recommended,
    /// It isn't one of the recommended pages.
    Other(RuneNames),
    /// There is one, but the client hasn't said (yet) what is on it or what it
    /// recommends.
    Unnamed,
}

/// A rune page that League recommends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecommendedPage {
    /// Never used for another page, so a click can't import one that took its
    /// place on screen at the same moment.
    pub id: u64,
    /// The role it is for, when that isn't yours.
    pub role: Option<Position>,
    /// Only on the page to suggest to someone who doesn't know which one to
    /// take, if there is one.
    pub suggested: Option<Suggested>,
    /// Whether it is the same as the page you saved.
    pub yours: bool,
    pub names: RuneNames,
}

/// Why a page is the one to suggest: most of the pages for your role have its
/// keystone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suggested {
    /// How many have it, this one included.
    pub pages: usize,
    /// How many pages there are for your role.
    pub of: usize,
}

/// What is on a rune page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuneNames {
    /// The tree with the keystone, which comes first.
    pub main: RuneTree,
    pub second: RuneTree,
    /// The stat shards.
    pub shards: Vec<String>,
}

impl RuneNames {
    pub fn keystone(&self) -> &str {
        self.main.runes.first().map_or("", String::as_str)
    }

    /// The runes of both trees, without the stat shards.
    pub fn runes(&self) -> impl Iterator<Item = &str> {
        let runes = self.main.runes.iter().chain(&self.second.runes);
        runes.map(String::as_str)
    }
}

/// What a rune page has of one tree, such as Domination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuneTree {
    pub name: String,
    pub runes: Vec<String>,
}

/// How far the last click on a rune button is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RuneStatus {
    #[default]
    Idle,
    Busy,
    Saved,
    /// The selected page is the one that was saved before, so nothing changed.
    AlreadySaved,
    Imported,
    Failed(RuneFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuneFailure {
    /// The client didn't say which page is selected.
    NotRead,
    /// The selected page isn't filled in.
    Unfinished,
    /// The file with the saved pages couldn't be read or written.
    NotSaved,
    /// The client has no place for one more page.
    NoRoom,
    /// The client refused the page, or didn't answer.
    NotImported,
}

/// Where a snapshot's data comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// The League client running on this PC.
    #[default]
    Live,
    /// A recording of client traffic, played back for testing.
    Replay {
        /// The recording's file name, without folders.
        name: String,
        /// Every event has been played; nothing changes any more.
        finished: bool,
    },
}

/// The League client, as far as Oxward knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Client {
    /// No client found yet, or it closed.
    #[default]
    Waiting,
    /// Connected. The phase is `None` until the client has reported one.
    Connected(Option<Phase>),
}

/// Where the client is in the game flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// In the client, outside a lobby.
    Idle,
    Lobby,
    Matchmaking,
    ReadyCheck,
    ChampSelect,
    InGame,
    Reconnect,
    PostGame,
    /// A phase this version doesn't know, as the client names it.
    Other(String),
}

/// Whether the rank / mastery lines run, and if not, why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RiotStatus {
    /// No usable key in `.env` or the environment.
    #[default]
    NoKey,
    /// Riot refused the key. Development keys expire after 24 hours.
    Rejected,
    /// A key is set; lookups start once the client says which server it is
    /// on.
    Starting,
    /// The client's server isn't one Oxward knows.
    UnknownServer,
    /// Lookups run for this server, such as `euw1`.
    On(String),
}

/// Champ select, with the players the game hides left anonymous.
#[derive(Clone, Debug, PartialEq)]
pub struct ChampSelect {
    /// Such as 420 (ranked solo/duo) or 450 (ARAM); `None` when the client
    /// doesn't say.
    pub queue: Option<i64>,
    pub timer: Timer,
    pub my_bans: Vec<Champion>,
    pub their_bans: Vec<Champion>,
    pub allies: Vec<Ally>,
    pub enemies: Vec<Enemy>,
}

/// The champ select clock.
#[derive(Clone, Debug, PartialEq)]
pub struct Timer {
    /// The client's name for the step: `PLANNING`, `BAN_PICK`,
    /// `FINALIZATION`, `GAME_STARTING`, ...
    pub phase: String,
    /// Time left in the step when the client reported it...
    pub left: Duration,
    /// ...which it did at this moment.
    pub at: Instant,
}

impl Timer {
    /// Time left in the step at `now`, so a view can count down between
    /// updates.
    pub fn left_at(&self, now: Instant) -> Duration {
        self.left
            .saturating_sub(now.saturating_duration_since(self.at))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Champion {
    pub id: i64,
    /// From the client's champion list, or `#id` when it isn't there.
    pub name: String,
}

impl Champion {
    /// The key of this champion's icon in [`Snapshot::icons`].
    pub fn picture(&self) -> Picture {
        Picture::Champion(self.id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Position {
    /// Not assigned, as in blind pick and ARAM, or not shown.
    #[default]
    None,
    Top,
    Jungle,
    Middle,
    Bottom,
    Support,
    /// A position this version doesn't know, as the client names it.
    Other(String),
}

#[derive(Clone, Default, PartialEq)]
pub struct Ally {
    pub position: Position,
    /// The locked champion, or else the hovered one; `None` before either.
    pub champion: Option<Champion>,
    /// Whether [`champion`](Self::champion) is locked in.
    pub locked: bool,
    /// The signed-in player.
    pub me: bool,
    /// `name#tag` (or `name`), only when the game shows it. `None` means the
    /// player is hidden.
    pub riot_id: Option<String>,
    pub lookup: Lookup,
}

// The name is for the screen, not for logs: `Debug` only says if there is one.
impl fmt::Debug for Ally {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ally")
            .field("position", &self.position)
            .field("champion", &self.champion)
            .field("locked", &self.locked)
            .field("me", &self.me)
            .field("riot_id", &self.riot_id.as_ref().map(|_| "<hidden>"))
            .field("lookup", &self.lookup)
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Enemy {
    pub position: Position,
    /// The locked champion; `None` before that.
    pub champion: Option<Champion>,
}

/// A running game, or the last state of one that just ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    /// Such as 420 (ranked solo/duo) or 450 (ARAM); `None` when the client
    /// doesn't say.
    pub queue: Option<i64>,
    /// The signed-in player's team first. Blue first when Oxward doesn't know
    /// who that is; then nobody is [`me`](GamePlayer::me).
    pub teams: [Team; 2],
}

impl Game {
    /// How much more the first team's items cost than the second's. `None`
    /// while either isn't known, and when one of the teams has nobody in it, as
    /// in the practice tool.
    ///
    /// The one place that compares the teams. Riot leaves gold out of the
    /// game's API on purpose and may object to this, so it must stay easy to
    /// take out (see docs/release.md).
    pub fn item_lead(&self) -> Option<ItemLead> {
        let [first, second] = &self.teams;
        if first.players.is_empty() || second.players.is_empty() {
            return None;
        }
        let value = i64::from(first.item_value()?) - i64::from(second.item_value()?);
        // Only what the team that is behind may have on top can turn it around.
        let behind = if value > 0 { second } else { first };
        Some(ItemLead {
            value,
            certain: value.abs() > i64::from(behind.item_value_missing()),
        })
    }
}

/// How far the first team of a [`Game`] is ahead in item value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemLead {
    /// Negative when it is behind.
    pub value: i64,
    /// Whether the team that seems ahead really is, whatever the items cost
    /// that the game [leaves out](GamePlayer::item_value_missing). Never when
    /// the two are even.
    pub certain: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Team {
    pub side: Side,
    /// By position; by champion where there are none, as in ARAM.
    pub players: Vec<GamePlayer>,
}

impl Team {
    /// Kills, deaths and assists of the whole team.
    pub fn score(&self) -> [u32; 3] {
        self.players.iter().fold([0; 3], |sum, player| {
            let score = player.score();
            std::array::from_fn(|i| sum[i].saturating_add(score[i]))
        })
    }

    /// What all the team's items cost. `None` when it isn't known for one of
    /// the players: a total that leaves somebody out is worse than none.
    pub fn item_value(&self) -> Option<u32> {
        self.players
            .iter()
            .try_fold(0_u32, |sum, p| Some(sum.saturating_add(p.item_value?)))
    }

    /// How much [`item_value`](Self::item_value) may be too low at most.
    pub fn item_value_missing(&self) -> u32 {
        self.players
            .iter()
            .fold(0, |sum, p| sum.saturating_add(p.item_value_missing))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Blue,
    Red,
}

/// One player in a game, with what the game's own scoreboard shows.
#[derive(Clone, Default, PartialEq)]
pub struct GamePlayer {
    pub position: Position,
    /// The id is 0 when Oxward doesn't know the champion; the name is then the
    /// game's.
    pub champion: Option<Champion>,
    /// The signed-in player.
    pub me: bool,
    /// Played by the computer.
    pub bot: bool,
    /// `name#tag`, only when the game shows it. `None` means the player is
    /// hidden, or a bot.
    pub riot_id: Option<String>,
    pub lookup: Lookup,
    pub level: u32,
    pub dead: bool,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    /// Minions and monsters. The game reports it in steps of ten.
    pub creep_score: u32,
    /// The game counts too little for this player, so
    /// [`creep_score`](Self::creep_score) is only the least they have.
    pub creep_score_is_minimum: bool,
    /// As the scoreboard lists them, the most expensive first. By slot while
    /// the prices aren't known.
    pub items: Vec<Item>,
    /// What [`items`](Self::items) cost in the shop. Not the player's gold: the
    /// game doesn't say how much anyone has. `None` while a price is missing.
    pub item_value: Option<u32>,
    /// The most that [`item_value`](Self::item_value) may be too low, when the
    /// game may leave out one of this player's items. 0 when it is right, and
    /// [`u32::MAX`] when there is no telling.
    pub item_value_missing: u32,
}

impl GamePlayer {
    /// Kills, deaths and assists.
    pub fn score(&self) -> [u32; 3] {
        [self.kills, self.deaths, self.assists]
    }
}

// The name is for the screen, not for logs: `Debug` only says if there is one.
impl fmt::Debug for GamePlayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GamePlayer")
            .field("position", &self.position)
            .field("champion", &self.champion)
            .field("me", &self.me)
            .field("bot", &self.bot)
            .field("riot_id", &self.riot_id.as_ref().map(|_| "<hidden>"))
            .field("lookup", &self.lookup)
            .field("level", &self.level)
            .field("dead", &self.dead)
            .field("kills", &self.kills)
            .field("deaths", &self.deaths)
            .field("assists", &self.assists)
            .field("creep_score", &self.creep_score)
            .field("creep_score_is_minimum", &self.creep_score_is_minimum)
            .field("items", &self.items)
            .field("item_value", &self.item_value)
            .field("item_value_missing", &self.item_value_missing)
            .finish()
    }
}

/// A look back at a game that is over. Nobody in it has a name: the client's
/// match history doesn't say who hid theirs.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    /// How many games ago it was: 0 for the last one.
    pub games_ago: usize,
    /// Whether there is one before it and one after it to go to.
    pub has_older: bool,
    pub has_newer: bool,
    /// Yours.
    pub champion: Champion,
    pub won: bool,
    pub length: Duration,
    pub queue: Option<i64>,
    /// Your kills, deaths and assists.
    pub score: [u32; 3],
    /// Your rank after the game, and the LP it gave or cost. Only of a ranked
    /// game that Oxward saw end.
    pub rank: Option<(Rank, i64)>,
    /// `None` where Oxward doesn't look for one: only on Summoner's Rift is it
    /// known to work.
    pub turning_point: Option<TurningPoint>,
    /// Your lane opponent, if Oxward knows who that was.
    pub opponent: Option<Champion>,
    /// What you had at some minutes, and last at the end of the game.
    pub moments: Vec<Moment>,
    /// `None` when the client doesn't know what happened per minute. Then there
    /// are only the numbers at the end.
    pub chart: Option<Chart>,
}

/// When a game turned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurningPoint {
    Found(Turn),
    /// No moment stands out. The biggest lead of your team and of the other.
    NotClear {
        ours: i64,
        theirs: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The minutes between which it was.
    pub from: u32,
    /// `None` for the end of the game.
    pub to: Option<u32>,
    /// How much gold your team was ahead before and after it. Negative when it
    /// was behind.
    pub lead: [i64; 2],
    pub during: Tally,
}

/// What both teams did in some part of a game.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Your team's kills, and those of the other.
    pub kills: [u32; 2],
    /// What both teams took, the most important first, and how many.
    pub ours: Vec<(Objective, u32)>,
    pub theirs: Vec<(Objective, u32)>,
}

/// The gold lead of your team over a game, with what happened in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chart {
    /// One at the start, one after every minute and one at the end.
    pub frames: Vec<Frame>,
    pub marks: Vec<Mark>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// Since the start of the game.
    pub at: Duration,
    /// How much gold your team is ahead. Negative when it is behind.
    pub lead: i64,
    /// What happened since the frame before.
    pub since: Tally,
}

/// Something worth a place on the chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub at: Duration,
    /// Whether it was good for your team.
    pub ours: bool,
    pub what: Marked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marked {
    Took(Objective),
    /// A fight that this team won, and how many kills there were in all.
    Fight(u32),
}

/// Something big that a team took, the most important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Objective {
    Baron,
    Elder,
    Inhibitor,
    Dragon,
    Herald,
    Tower,
    Grub,
    /// A big monster that this version doesn't know.
    Monster,
}

/// You and your lane opponent at some moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    /// `None` for the end of the game.
    pub minute: Option<u32>,
    /// `None` when the game was over by then.
    pub you: Option<Numbers>,
    pub them: Option<Numbers>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Numbers {
    pub gold: u32,
    /// `None` when only the end of the game is known: that comes without XP.
    pub xp: Option<u32>,
    /// Minions and monsters.
    pub creep_score: u32,
}

/// Why there is no look back at the game that just ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The client hasn't got it yet.
    Waiting,
    /// The client didn't give it, after many tries.
    NotGiven,
}

/// One item a player carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub id: i64,
    /// In the game's language.
    pub name: String,
    /// 0 to 5, and 6 for the trinket.
    pub slot: u32,
    /// More than 1 for a stack, such as potions.
    pub count: u32,
}

impl Item {
    /// The key of this item's icon in [`Snapshot::icons`].
    pub fn picture(&self) -> Picture {
        Picture::Item(self.id)
    }
}

/// The Riot API data for one player.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Lookup {
    /// Nothing to show: lookups are off, or the game hides this player.
    #[default]
    Off,
    Loading,
    /// The lookup failed: the player wasn't found, or the API failed.
    Failed,
    Done(PlayerStats),
}

/// What the Riot API says about one player, for the queue being played and
/// the champion they show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerStats {
    /// `None` when the ranks didn't load: then the rank is left out, rather
    /// than shown as unranked.
    pub rank: Option<Rank>,
    /// Mastery on the shown champion.
    pub mastery: Option<Mastery>,
    /// Wins (`true`) and losses in their last games of this queue, newest
    /// first. `None` until loaded, and always in a game.
    pub recent: Option<Vec<bool>>,
    /// Results on the shown champion, if they played it lately. These look
    /// further back than `recent` once the older games have loaded. `None` in
    /// a game.
    pub on_champion: Option<ChampionStats>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rank {
    Unranked,
    Ranked {
        /// Riot's name, such as `GOLD` or `MASTER`.
        tier: String,
        /// `I` to `IV`; apex tiers have one but don't show it.
        division: String,
        lp: i32,
        /// The queue of this rank, when it isn't the one you would expect: that
        /// of the game, or solo/duo in a queue without ranks. The player then
        /// has no rank there.
        instead: Option<RankedQueue>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RankedQueue {
    Solo,
    Flex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mastery {
    pub level: i32,
    pub points: i64,
}

/// A player's results in their recent games on one champion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChampionStats {
    pub games: u32,
    pub wins: u32,
    /// Averages per game, as are deaths and assists.
    pub kills: f32,
    pub deaths: f32,
    pub assists: f32,
    /// How many recent games, on any champion, these were found in.
    pub out_of: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_counts_down_and_stops_at_zero() {
        let at = Instant::now();
        let timer = Timer {
            phase: "BAN_PICK".into(),
            left: Duration::from_secs(30),
            at,
        };
        assert_eq!(timer.left_at(at), Duration::from_secs(30));
        assert_eq!(
            timer.left_at(at + Duration::from_secs(12)),
            Duration::from_secs(18)
        );
        assert_eq!(timer.left_at(at + Duration::from_secs(90)), Duration::ZERO);
        // A clock read before the update doesn't add time.
        assert_eq!(
            timer.left_at(at.checked_sub(Duration::from_secs(5)).unwrap_or(at)),
            Duration::from_secs(30)
        );
    }

    /// A team whose players have these item values.
    fn team(side: Side, values: &[Option<u32>]) -> Team {
        let players = values.iter().map(|&item_value| GamePlayer {
            kills: 1,
            deaths: 2,
            assists: 3,
            item_value,
            ..GamePlayer::default()
        });
        Team {
            side,
            players: players.collect(),
        }
    }

    #[test]
    fn a_team_adds_up_its_players() {
        let blue = team(Side::Blue, &[Some(9_400), Some(0), Some(3_100)]);
        assert_eq!(blue.score(), [3, 6, 9]);
        assert_eq!(blue.item_value(), Some(12_500));
        // One unknown value would make the total too low.
        let unknown = team(Side::Blue, &[Some(9_400), None]);
        assert_eq!(unknown.score(), [2, 4, 6]);
        assert_eq!(unknown.item_value(), None);

        let mut minimum = blue;
        assert_eq!(minimum.item_value_missing(), 0);
        minimum.players[2].item_value_missing = 1_250;
        assert_eq!(minimum.item_value_missing(), 1_250);
        minimum.players[1].item_value_missing = u32::MAX;
        assert_eq!(minimum.item_value_missing(), u32::MAX);
    }

    #[test]
    fn the_item_lead_is_the_first_teams() {
        let lead = |first: &[Option<u32>], second: &[Option<u32>]| {
            Game {
                queue: None,
                teams: [team(Side::Red, first), team(Side::Blue, second)],
            }
            .item_lead()
            .map(|lead| lead.value)
        };
        assert_eq!(lead(&[Some(5_000)], &[Some(1_900)]), Some(3_100));
        assert_eq!(lead(&[Some(1_900)], &[Some(5_000)]), Some(-3_100));
        assert_eq!(lead(&[Some(5_000)], &[Some(5_000)]), Some(0));
        assert_eq!(lead(&[Some(5_000)], &[None]), None);
        assert_eq!(lead(&[None], &[Some(5_000)]), None);
        // Nobody to be ahead of.
        assert_eq!(lead(&[Some(5_000)], &[]), None);
    }

    #[test]
    fn the_item_lead_is_certain_when_what_is_missing_cannot_turn_it_around() {
        // The values of the two teams, and how much each may be too low.
        let certain = |values: [u32; 2], missing: [u32; 2]| {
            let mut teams = values.map(|value| team(Side::Blue, &[Some(value), Some(0)]));
            for (team, missing) in teams.iter_mut().zip(missing) {
                team.players[1].item_value_missing = missing;
            }
            let game = Game { queue: None, teams };
            game.item_lead().unwrap().certain
        };
        assert!(certain([5_100, 5_000], [0, 0]));
        assert!(certain([5_000, 5_100], [0, 0]));
        assert!(!certain([5_000, 5_000], [0, 0]), "even");

        // Ahead: only what the other team misses counts.
        assert!(certain([6_251, 5_000], [0, 1_250]));
        assert!(!certain([6_250, 5_000], [0, 1_250]), "could be even");
        assert!(certain([5_100, 5_000], [1_250, 0]));
        // Behind: only what your own team misses does.
        assert!(certain([5_000, 6_251], [1_250, 0]));
        assert!(!certain([5_000, 6_100], [1_250, 0]));
        assert!(certain([5_000, 5_100], [0, 1_250]));

        assert!(!certain([90_000, 5_000], [0, u32::MAX]), "no telling");
    }

    #[test]
    fn debug_never_shows_a_players_name() {
        let ally = Ally {
            riot_id: Some("Alice#EUW1".into()),
            ..Ally::default()
        };
        let player = GamePlayer {
            riot_id: Some("Alice#EUW1".into()),
            ..GamePlayer::default()
        };
        for text in [format!("{ally:?}"), format!("{player:?}")] {
            assert!(!text.contains("Alice") && !text.contains("EUW1"), "{text}");
            assert!(text.contains(r#"Some("<hidden>")"#), "{text}");
        }
    }
}
