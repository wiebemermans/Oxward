//! The games that Oxward saw being played, until they are saved.
//!
//! What there is to know about a game comes from three sides, in any order: the
//! post-game screens have the lanes and the LP, but only while they are open,
//! and the match history has the rest, some time after the game. So they are put
//! together here, by the id of the game.

use std::time::Instant;

use oxward_lcu::GameId;
use oxward_lcu::end_of_game::StatsBlock;
use oxward_lcu::match_history::{Game, Participant, Timeline};
use oxward_lcu::ranked::LpChange;
use oxward_ui::model::Missing;
use tracing::info;

use crate::history::Screens;
use crate::played::{self, Account, Played};

/// The most games to remember. They only pile up while the client doesn't give
/// them.
const KEEP: usize = 8;

#[derive(Default)]
pub struct Following {
    /// The oldest first.
    games: Vec<Followed>,
    /// The game whose post-game screens are open. More can still come for it.
    on_screen: Option<GameId>,
}

struct Followed {
    id: GameId,
    /// Who played it; `None` until Oxward knows who is signed in.
    account: Option<Account>,
    ranked: bool,
    /// Your team and champion, as the game's scoreboard had them.
    you: Option<(i64, i64)>,
    /// Your number in the game, for when your team and champion don't tell.
    number: Number,
    lanes: Option<StatsBlock>,
    lp: Option<LpChange>,
    /// When Oxward saw that it was over.
    over: Option<Instant>,
    reply: Reply,
}

/// Which of the ten you are, by the client's list of games.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    /// Mostly it isn't needed. It is in One for All, and when neither the
    /// scoreboard nor the post-game screens were there to say who you are.
    NotAsked,
    Asked,
    Is(i64),
    /// The list doesn't have the game.
    Unknown,
}

/// What the match history says about a game.
enum Reply {
    /// Nothing yet.
    Waiting,
    /// Nothing, after many tries. It is asked again at the next occasion.
    GaveUp,
    In {
        game: Box<Game>,
        timeline: Option<Timeline>,
        /// The timeline is there, or won't come any more.
        complete: bool,
    },
    /// Handed over to be saved. It started then, in milliseconds since 1970.
    Saved(i64),
    /// Not worth saving, or Oxward can't tell which of the ten is you.
    Skipped,
}

/// What there is of the game that ended last.
pub enum Latest {
    /// There was none to look back at.
    Nothing,
    Missing(Missing),
    /// It is in. More may still come, such as your rank.
    In(Box<Played>),
    /// It was handed over to be saved, and started then.
    Saved(i64),
}

impl Followed {
    fn new(id: GameId, ranked: bool, account: Option<&Account>) -> Self {
        Self {
            id,
            account: account.cloned(),
            ranked,
            you: None,
            number: Number::NotAsked,
            lanes: None,
            lp: None,
            over: None,
            reply: Reply::Waiting,
        }
    }

    /// Whether there is nothing left to do for it.
    fn is_done(&self) -> bool {
        matches!(self.reply, Reply::Saved(_) | Reply::Skipped)
    }

    /// Whether the match history is still asked for it.
    fn is_asked(&self) -> bool {
        let open = match self.reply {
            Reply::Waiting => true,
            Reply::In { complete, .. } => !complete,
            Reply::GaveUp | Reply::Saved(_) | Reply::Skipped => false,
        };
        self.over.is_some() && open
    }

    /// What its post-game screens haven't said yet.
    fn missing(&self) -> Option<Screens> {
        let (lanes, lp) = (self.lanes.is_none(), self.ranked && self.lp.is_none());
        let game = self.id;
        (lanes || lp).then_some(Screens { game, lanes, lp })
    }

    /// How many seconds ago Oxward saw that it was over.
    fn ended_ago(&self) -> u64 {
        self.over.map_or(0, |over| over.elapsed().as_secs())
    }

    /// Your row in `game`. `None` when Oxward can't tell which one it is.
    fn find_you<'a>(&self, game: &'a Game) -> Option<&'a Participant> {
        if let Number::Is(number) = self.number {
            let mut players = game.participants.iter();
            return players.find(|p| p.participant_id == number);
        }
        let mut on_screen = self.lanes.iter().flat_map(StatsBlock::players);
        let you = on_screen.find(|p| p.is_local_player);
        let (team, champion) = you.map(|p| (p.team_id, p.champion_id)).or(self.you)?;
        played::find_you(game, team, champion)
    }

    /// The game as far as it is known. `None` when it isn't worth saving, or
    /// when Oxward can't tell which of the ten is you.
    fn played(&self, account: Account) -> Option<Played> {
        let Reply::In { game, timeline, .. } = &self.reply else {
            return None;
        };
        let you = self.find_you(game).filter(|_| played::counts(game))?;
        let (lanes, lp) = (self.lanes.as_ref(), self.lp.as_ref());
        Some(Played::new(
            account,
            game,
            timeline.as_ref(),
            you,
            lanes,
            lp,
        ))
    }

    /// Whether the client's list has to say which of the ten is you.
    fn needs_number(&self) -> bool {
        let Reply::In { game, .. } = &self.reply else {
            return false;
        };
        self.number != Number::Unknown && played::counts(game) && self.find_you(game).is_none()
    }
}

impl Following {
    /// This game is being played. Repeating it is free.
    pub fn playing(&mut self, id: GameId, ranked: bool, account: Option<&Account>) {
        self.on_screen = None;
        // Also when the client was gone for a moment and the game went on.
        self.follow(id, ranked, account).over = None;
        self.end_others(Some(id));
    }

    /// The post-game screens are open, of this game if it is one to follow.
    pub fn post_game(&mut self, game: Option<(GameId, bool)>, account: Option<&Account>) {
        self.on_screen = game.map(|(id, _)| id);
        if let Some((id, ranked)) = game {
            // Oxward may have been started just now.
            self.follow(id, ranked, account);
        }
        self.end_others(None);
    }

    /// No game and no post-game screens.
    pub fn elsewhere(&mut self) {
        self.on_screen = None;
        self.end_others(None);
    }

    /// The client is gone. What is still missing is asked from the next one.
    pub fn disconnected(&mut self) {
        // Of a game without an account nobody knows any more who played it, and
        // the next to sign in can be somebody else. Their list has it if not.
        self.games.retain(|game| game.account.is_some());
        self.elsewhere();
        self.ask_again();
    }

    /// Somebody is signed in.
    pub fn set_account(&mut self, account: &Account) {
        for game in &mut self.games {
            game.account.get_or_insert_with(|| account.clone());
        }
    }

    /// Your team and champion in the game being played.
    pub fn set_you(&mut self, team: i64, champion: i64) {
        if let Some(game) = self.games.iter_mut().find(|game| game.over.is_none()) {
            game.you = Some((team, champion));
        }
    }

    /// Who played where. It may still be that of the game before.
    pub fn lanes(&mut self, lanes: StatsBlock) {
        if let Some(game) = self.find(lanes.game_id) {
            game.lanes = Some(lanes);
        }
    }

    /// What the game gave or cost. It may still be that of the game before.
    pub fn lp(&mut self, lp: LpChange) {
        if let Some(game) = self.find(lp.game_id) {
            let after = game.ended_ago();
            info!("The client has your rank after the game, {after} s after it ended.");
            game.lp = Some(lp);
        }
    }

    /// The match history has the game. `complete` when nothing more is coming.
    pub fn arrived(
        &mut self,
        id: GameId,
        game: Box<Game>,
        timeline: Option<Timeline>,
        complete: bool,
    ) {
        let Some(followed) = self.find(id).filter(|followed| followed.is_asked()) else {
            return;
        };
        let after = followed.ended_ago();
        let with = if timeline.is_some() {
            "with"
        } else {
            "without"
        };
        info!("The client has the game, {with} its timeline, {after} s after it ended.");
        followed.reply = Reply::In {
            game,
            timeline,
            complete,
        };
    }

    /// The match history doesn't have the game after many tries.
    pub fn gave_up(&mut self, id: GameId) {
        if let Some(game) = self.find(id)
            && matches!(game.reply, Reply::Waiting)
        {
            game.reply = Reply::GaveUp;
        }
    }

    /// Your number in a game. `None` when the client's list doesn't have it.
    pub fn number(&mut self, id: GameId, number: Option<i64>) {
        if let Some(game) = self.find(id) {
            game.number = number.map_or(Number::Unknown, Number::Is);
        }
    }

    /// The games of this account of which the client's list has to say which
    /// player you are.
    pub fn to_identify(&self, account: &Account) -> Vec<GameId> {
        let asked = self
            .games
            .iter()
            .filter(|game| game.number == Number::Asked);
        let mine = asked.filter(|game| game.account.as_ref() == Some(account));
        mine.map(|game| game.id).collect()
    }

    /// The games of this account to ask the match history for.
    pub fn to_ask(&self, account: &Account) -> Vec<GameId> {
        let mine = self.games.iter();
        let mine = mine.filter(|game| game.account.as_ref() == Some(account));
        mine.filter(|game| game.is_asked()).map(|g| g.id).collect()
    }

    /// What to ask the post-game screens that are open, when they are about a
    /// game of this account.
    pub fn missing_on_screen(&self, account: &Account) -> Option<Screens> {
        let mine = self.games.iter();
        let mut mine = mine.filter(|game| game.account.as_ref() == Some(account));
        let game = mine.find(|game| Some(game.id) == self.on_screen)?;
        game.missing().filter(|_| !game.is_done())
    }

    /// The games that still have to be saved from here. Not those that were
    /// handed over already, or that couldn't be: the client's list may bring
    /// those after all.
    pub fn ids(&self) -> Vec<GameId> {
        let games = self.games.iter();
        games.filter(|g| !g.is_done()).map(|g| g.id).collect()
    }

    /// The game of this account that ended last. While the post-game screens
    /// are open that is the one they are about, if it is one to look back at.
    pub fn latest(&self, account: Option<&Account>, on_post_game_screens: bool) -> Latest {
        let mine = self.games.iter();
        let mine = mine.filter(|game| game.account.as_ref() == account);
        let mut over = mine.filter(|game| game.over.is_some());
        let game = if on_post_game_screens {
            over.find(|game| Some(game.id) == self.on_screen)
        } else {
            over.next_back()
        };
        let Some(game) = game else {
            return Latest::Nothing;
        };
        match &game.reply {
            Reply::Waiting => Latest::Missing(Missing::Waiting),
            Reply::GaveUp => Latest::Missing(Missing::NotGiven),
            Reply::In { .. } if game.needs_number() => Latest::Missing(Missing::Waiting),
            Reply::In { .. } => {
                let played = game.played(game.account.clone().unwrap_or_default());
                played.map_or(Latest::Nothing, |played| Latest::In(Box::new(played)))
            }
            Reply::Saved(start) => Latest::Saved(*start),
            Reply::Skipped => Latest::Nothing,
        }
    }

    /// The games that are ready to be saved, each of them once: nothing more is
    /// coming, or everything is in. What the post-game screens didn't say while
    /// they were open won't come any more.
    pub fn take_finished(&mut self) -> Vec<Played> {
        let on_screen = self.on_screen;
        let mut finished = Vec::new();
        for game in &mut self.games {
            let ready = game.missing().is_none() || on_screen != Some(game.id);
            if !ready || !matches!(game.reply, Reply::In { complete: true, .. }) {
                continue;
            }
            // Without an account there is nobody to save it for, yet.
            let Some(account) = game.account.clone() else {
                continue;
            };
            if game.needs_number() {
                game.number = Number::Asked;
                continue;
            }
            let played = game.played(account);
            let start = played.as_ref().map(|played| played.start);
            game.reply = start.map_or(Reply::Skipped, Reply::Saved);
            finished.extend(played);
        }
        finished
    }

    fn find(&mut self, id: GameId) -> Option<&mut Followed> {
        self.games.iter_mut().find(|game| game.id == id)
    }

    fn follow(&mut self, id: GameId, ranked: bool, account: Option<&Account>) -> &mut Followed {
        let place = match self.games.iter().position(|game| game.id == id) {
            Some(place) => place,
            None => {
                self.games.retain(|game| !game.is_done());
                if self.games.len() >= KEEP {
                    self.games.remove(0);
                }
                self.games.push(Followed::new(id, ranked, account));
                self.games.len() - 1
            }
        };
        &mut self.games[place]
    }

    /// Every game is over, except this one. When one just ended, those that
    /// didn't come before get another go.
    fn end_others(&mut self, playing: Option<GameId>) {
        let mut one_ended = false;
        for game in &mut self.games {
            if Some(game.id) != playing && game.over.is_none() {
                game.over = Some(Instant::now());
                one_ended = true;
            }
        }
        if one_ended {
            self.ask_again();
        }
    }

    fn ask_again(&mut self) {
        for game in &mut self.games {
            if matches!(game.reply, Reply::GaveUp) {
                game.reply = Reply::Waiting;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::played::samples::{self, account, game, lanes, lp, timeline, with};

    /// The game of the samples.
    fn id() -> GameId {
        GameId::new(7_000_000_001)
    }

    fn other() -> GameId {
        GameId::new(7_000_000_002)
    }

    /// A ranked game that just ended, with the post-game screens open.
    fn after_a_game() -> Following {
        let mut following = Following::default();
        following.playing(id(), true, Some(&account()));
        following.set_you(100, 57);
        following.post_game(Some((id(), true)), Some(&account()));
        following
    }

    fn arrive(following: &mut Following) {
        following.arrived(id(), Box::new(game()), Some(timeline()), true);
    }

    #[test]
    fn a_game_is_asked_for_once_it_is_over() {
        let mut following = Following::default();
        following.playing(id(), true, Some(&account()));
        assert!(following.to_ask(&account()).is_empty());
        following.post_game(Some((id(), true)), Some(&account()));
        assert_eq!(following.to_ask(&account()), [id()]);
        following.elsewhere();
        assert_eq!(following.to_ask(&account()), [id()]);
        arrive(&mut following);
        assert!(following.to_ask(&account()).is_empty());
        // Something else going on doesn't bring it back.
        following.post_game(Some((id(), true)), Some(&account()));
        assert!(following.to_ask(&account()).is_empty());
    }

    #[test]
    fn is_ready_once_when_all_is_in_whatever_came_first() {
        let steps: [fn(&mut Following); 3] = [arrive, |f| f.lanes(lanes()), |f| f.lp(lp())];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let mut following = after_a_game();
            for (n, step) in order.into_iter().enumerate() {
                assert!(following.take_finished().is_empty(), "{order:?}, step {n}");
                steps[step](&mut following);
            }
            let finished = following.take_finished();
            assert_eq!(finished.len(), 1, "{order:?}");
            assert_eq!(finished[0].opponent, Some(28));
            assert_eq!(finished[0].rank.as_ref().unwrap().lp, 84);
            assert_eq!(finished[0].minutes.len(), 5);
            following.elsewhere();
            assert!(following.take_finished().is_empty(), "once");
        }
    }

    #[test]
    fn nothing_more_comes_once_the_post_game_screens_are_gone() {
        // Play Again, before there were any lanes or LP.
        let mut following = after_a_game();
        following.elsewhere();
        arrive(&mut following);
        let finished = following.take_finished();
        assert_eq!((finished.len(), finished[0].rank.clone()), (1, None));
        // By what the scoreboard said, and Smite.
        assert_eq!((finished[0].champion, finished[0].opponent), (57, Some(28)));

        // The other way round: the game was there first.
        let mut following = after_a_game();
        arrive(&mut following);
        following.lanes(lanes());
        assert!(
            following.take_finished().is_empty(),
            "the LP may still come"
        );
        following.playing(other(), true, Some(&account()));
        assert_eq!(following.take_finished().len(), 1);
    }

    #[test]
    fn the_screens_are_asked_for_what_they_have_not_said() {
        let missing = |following: &Following, account: &Account| {
            let missing = following.missing_on_screen(account)?;
            assert_eq!(missing.game, id());
            Some((missing.lanes, missing.lp))
        };
        let mut following = after_a_game();
        assert_eq!(missing(&following, &account()), Some((true, true)));
        let somebody = Account::of("puuid-9").unwrap();
        assert_eq!(missing(&following, &somebody), None);
        following.lanes(lanes());
        assert_eq!(missing(&following, &account()), Some((false, true)));
        following.lp(lp());
        assert_eq!(missing(&following, &account()), None);

        // Only as long as they are open.
        let mut following = after_a_game();
        following.elsewhere();
        assert_eq!(missing(&following, &account()), None);
        // A game that isn't ranked gives no LP.
        let mut following = Following::default();
        following.post_game(Some((id(), false)), Some(&account()));
        assert_eq!(missing(&following, &account()), Some((true, false)));
    }

    #[test]
    fn a_game_without_ranks_does_not_wait_for_lp() {
        let mut following = Following::default();
        following.playing(id(), false, Some(&account()));
        following.post_game(Some((id(), false)), Some(&account()));
        arrive(&mut following);
        following.lanes(lanes());
        assert_eq!(following.take_finished().len(), 1);
    }

    #[test]
    fn what_belongs_to_another_game_is_ignored() {
        // The screens can still hold the game before.
        let mut following = Following::default();
        following.playing(other(), true, Some(&account()));
        following.post_game(Some((other(), true)), Some(&account()));
        following.lanes(lanes());
        following.lp(lp());
        arrive(&mut following);
        following.elsewhere();
        assert!(following.take_finished().is_empty());
        assert_eq!(following.to_ask(&account()), [other()]);
    }

    #[test]
    fn a_game_without_its_timeline_is_still_asked_for() {
        let mut following = after_a_game();
        following.lanes(lanes());
        following.lp(lp());
        following.arrived(id(), Box::new(game()), None, false);
        assert_eq!(following.to_ask(&account()), [id()]);
        assert!(
            following.take_finished().is_empty(),
            "the timeline may come"
        );
        // It never came.
        following.arrived(id(), Box::new(game()), None, true);
        assert!(following.to_ask(&account()).is_empty());
        let finished = following.take_finished();
        assert_eq!((finished.len(), finished[0].minutes.len()), (1, 0));
    }

    #[test]
    fn a_game_that_did_not_come_gets_another_go() {
        let given_up = || {
            let mut following = after_a_game();
            following.lp(lp());
            following.elsewhere();
            following.gave_up(id());
            assert!(following.to_ask(&account()).is_empty());
            following
        };
        // When the next game ends, and not during it.
        let mut following = given_up();
        following.playing(other(), true, Some(&account()));
        assert!(following.to_ask(&account()).is_empty());
        following.post_game(Some((other(), true)), Some(&account()));
        assert_eq!(following.to_ask(&account()), [id(), other()]);
        arrive(&mut following);
        // It didn't lose what the screens said at the time.
        let finished = following.take_finished();
        assert_eq!(finished[0].rank.as_ref().unwrap().change, 21);
        assert_eq!(following.to_ask(&account()), [other()]);

        // And with the next client.
        let mut following = given_up();
        following.disconnected();
        assert_eq!(following.to_ask(&account()), [id()]);
    }

    #[test]
    fn closing_the_client_saves_what_is_there() {
        let mut following = after_a_game();
        following.lanes(lanes());
        arrive(&mut following);
        assert!(following.take_finished().is_empty());
        following.disconnected();
        assert_eq!(following.take_finished()[0].opponent, Some(28));
    }

    #[test]
    fn a_client_that_was_gone_for_a_moment_plays_on() {
        let mut following = Following::default();
        following.playing(id(), true, Some(&account()));
        following.disconnected();
        following.playing(id(), true, Some(&account()));
        assert!(following.to_ask(&account()).is_empty());
        assert_eq!(following.ids(), [id()]);
    }

    #[test]
    fn a_game_stays_with_the_account_that_played_it() {
        let mut following = after_a_game();
        following.disconnected();
        let somebody = Account::of("puuid-9").unwrap();
        following.set_account(&somebody);
        assert!(following.to_ask(&somebody).is_empty());
        assert_eq!(following.to_ask(&account()), [id()]);

        // Oxward didn't know yet who was signed in.
        let mut following = Following::default();
        following.post_game(Some((id(), true)), None);
        following.lanes(lanes());
        following.elsewhere();
        assert!(following.to_ask(&account()).is_empty());
        following.set_account(&account());
        assert_eq!(following.to_ask(&account()), [id()]);
        arrive(&mut following);
        assert_eq!(following.take_finished()[0].account, account());

        // And never found out: it isn't of whoever comes next.
        let mut following = Following::default();
        following.post_game(Some((id(), true)), None);
        following.disconnected();
        following.set_account(&somebody);
        assert!(following.to_ask(&somebody).is_empty());
        assert!(following.ids().is_empty());
    }

    #[test]
    fn starting_on_the_post_game_screens_is_in_time() {
        let mut following = Following::default();
        following.post_game(Some((id(), true)), Some(&account()));
        assert_eq!(following.to_ask(&account()), [id()]);
        // Who you are comes from that screen.
        following.lanes(lanes());
        following.lp(lp());
        arrive(&mut following);
        assert_eq!(following.take_finished()[0].champion, 57);
    }

    #[test]
    fn leaves_out_remakes_and_games_without_you() {
        let mut following = after_a_game();
        let remake = with(
            samples::GAME,
            &[("/endOfGameResult", json!("Abort_Unexpected"))],
        );
        let remake = serde_json::from_value(remake).unwrap();
        following.arrived(id(), Box::new(remake), Some(timeline()), true);
        following.elsewhere();
        assert!(following.take_finished().is_empty());
        assert!(following.to_ask(&account()).is_empty(), "and that was it");

        // Nothing said who you are, and the client's list doesn't have it.
        let mut following = Following::default();
        following.post_game(Some((id(), true)), Some(&account()));
        following.elsewhere();
        arrive(&mut following);
        assert!(following.take_finished().is_empty());
        assert_eq!(following.to_identify(&account()), [id()]);
        assert_eq!(following.ids(), [id()]);
        following.number(id(), None);
        assert!(following.take_finished().is_empty());
        assert!(following.to_identify(&account()).is_empty());
        // The list of the next client may bring it, so don't hold that back.
        assert!(following.ids().is_empty());
    }

    #[test]
    fn the_list_says_who_you_are_in_one_for_all() {
        let mut game: serde_json::Value = serde_json::from_str(samples::GAME).unwrap();
        for player in game["participants"].as_array_mut().unwrap() {
            player["championId"] = json!(57);
        }
        let game = serde_json::from_value(game).unwrap();
        let mut following = after_a_game();
        following.lanes(lanes());
        following.lp(lp());
        following.arrived(id(), Box::new(game), Some(timeline()), true);
        assert!(following.to_identify(&account()).is_empty());
        for _ in 0..2 {
            assert!(following.take_finished().is_empty());
            assert_eq!(following.to_identify(&account()), [id()]);
        }
        following.number(id(), Some(2));
        let finished = following.take_finished();
        assert_eq!((finished.len(), finished[0].kills), (1, 1));
        assert_eq!(finished[0].rank.as_ref().unwrap().change, 21);
        assert!(following.to_identify(&account()).is_empty());
    }

    /// What [`Following::latest`] says, in short.
    fn latest(following: &Following, on_post_game_screens: bool) -> String {
        match following.latest(Some(&account()), on_post_game_screens) {
            Latest::Nothing => "nothing".to_owned(),
            Latest::Missing(missing) => format!("{missing:?}"),
            Latest::In(played) => format!("in, {} LP", played.rank.map_or(0, |r| r.lp)),
            Latest::Saved(start) => format!("saved {start}"),
        }
    }

    #[test]
    fn says_what_there_is_of_the_last_game() {
        let mut following = Following::default();
        assert_eq!(latest(&following, false), "nothing");
        following.playing(id(), true, Some(&account()));
        following.set_you(100, 57);
        assert_eq!(latest(&following, false), "nothing", "it isn't over");
        following.post_game(Some((id(), true)), Some(&account()));
        assert_eq!(latest(&following, true), "Waiting");
        following.gave_up(id());
        assert_eq!(latest(&following, true), "NotGiven");
        following.ask_again();
        // As soon as it is in, and again when there is more.
        arrive(&mut following);
        assert_eq!(latest(&following, true), "in, 0 LP");
        following.lp(lp());
        assert_eq!(latest(&following, true), "in, 84 LP");
        following.lanes(lanes());
        assert_eq!(following.take_finished().len(), 1);
        assert_eq!(latest(&following, true), "saved 1700000000000");

        // A game that doesn't count, such as a custom one.
        following.post_game(None, Some(&account()));
        assert_eq!(latest(&following, true), "nothing");
        following.elsewhere();
        assert_eq!(latest(&following, false), "saved 1700000000000");
        following.playing(other(), true, Some(&account()));
        following.elsewhere();
        assert_eq!(latest(&following, false), "Waiting");
    }

    #[test]
    fn remembers_only_so_many_games() {
        let mut following = Following::default();
        for n in 1..=20 {
            following.playing(GameId::new(n), true, Some(&account()));
        }
        assert_eq!(following.ids().len(), KEEP);
        assert_eq!(following.ids().last(), Some(&GameId::new(20)));
    }
}
