//! Records the League client's game phase and champ select events, and what
//! the game's own API says during a game, into a `.jsonl` file with every
//! player identity removed, so a recording can be committed to a public
//! repository and replayed by `tests/replay.rs`.
//!
//! ```text
//! cargo run -p oxward-lcu --example record -- crates/oxward-lcu/tests/fixtures/my-game.jsonl
//! ```
//!
//! Start it, play (or just queue up and back out of champ select), then stop
//! it with Ctrl+C. It only reads: it never sends anything to the client or the
//! game except `GET` requests and event subscriptions.
//!
//! While the game phase is `InProgress` it polls the game's player list every
//! 5 seconds. It writes the first one complete, then a trimmed one every
//! 4 minutes and at the end of the game, and asks once who the active player
//! is. With the game's "Hide other players' names" setting on, `summonerName`
//! and the active player's name are champion names, and the Riot IDs are still
//! the real ones. Both kinds of game are worth recording.
//!
//! Each line is one frame in the shape the client sends:
//! `[8, "<event name>", {"uri": ..., "eventType": ..., "data": ...}]`. Besides
//! the live events, a snapshot of the current state is written whenever the
//! recorder connects, because the client only reports changes.
//!
//! Privacy is the point of this tool. Before a frame is written, the
//! [`redact`] module replaces names, Riot IDs, PUUIDs, account ids, game ids,
//! any other UUID, chat credentials and timestamps. As a last line of defence, the signed-in
//! player's own identity is looked up first, and a frame that still contains
//! any of it is refused: the recorder stops with an error instead of writing
//! it. Players the game hides stay empty, as the client sends them. A champion
//! name standing in for a player's name in that player's own row is kept.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE, GAMEFLOW_SESSION};
use oxward_lcu::live::{ACTIVE_PLAYER_NAME_PATH, PLAYER_LIST_PATH};
use oxward_lcu::{Credentials, Error, LcuClient, LiveClient, champ_select};
use serde_json::{Value, json};

const USAGE: &str = "\
Records the League client's game phase and champ select events, and the
game's own API during a game, with all player identities removed, into a
.jsonl file.

Usage: cargo run -p oxward-lcu --example record -- <output.jsonl> [--force]

  <output.jsonl>  where to write the recording (it must not exist yet)
  --force         overwrite the output file if it exists

Stop the recording with Ctrl+C. A second recording with the game's
\"Hide other players' names\" setting on is useful too.";

const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";
const GAMEFLOW_SESSION_PATH: &str = "/lol-gameflow/v1/session";
const CURRENT_SUMMONER_PATH: &str = "/lol-summoner/v1/current-summoner";
/// The current state, written as frames whenever the recorder connects.
const SNAPSHOT_PATHS: [&str; 3] = [
    GAMEFLOW_PHASE_PATH,
    GAMEFLOW_SESSION_PATH,
    champ_select::SESSION_PATH,
];

/// Every path this tool asks for. They hold no identity.
const FIXED_PATHS: [&str; 5] = [
    GAMEFLOW_PHASE_PATH,
    GAMEFLOW_SESSION_PATH,
    champ_select::SESSION_PATH,
    PLAYER_LIST_PATH,
    ACTIVE_PLAYER_NAME_PATH,
];

/// The game phase during which the game's own API has something to say.
const IN_PROGRESS: &str = "InProgress";
/// How long to wait between two looks at the player list.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// How often a player list is written after the first one.
const LIST_EVERY: Duration = Duration::from_secs(4 * 60);
/// The size a committed recording must stay under; see `tests/replay.rs`.
const MAX_COMMITTED_BYTES: usize = 300 * 1024;

/// The WAMP message type of an event frame.
const WAMP_EVENT: u8 = 8;
/// How long to wait before asking the client again who is signed in.
const IDENTIFY_RETRY: Duration = Duration::from_secs(2);

struct Args {
    path: PathBuf,
    force: bool,
}

impl Args {
    /// `Ok(None)` means help was asked for.
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut path = None;
        let mut force = false;
        for arg in args {
            match arg.as_str() {
                "--force" => force = true,
                "-h" | "--help" => return Ok(None),
                option if option.starts_with('-') => {
                    return Err(format!("unknown option {option}"));
                }
                _ if path.is_some() => return Err("only one output file can be given".into()),
                _ => path = Some(PathBuf::from(arg)),
            }
        }
        let path = path.ok_or("no output file given")?;
        Ok(Some(Self { path, force }))
    }
}

/// Creates the output file. Without `force` an existing file is an error.
fn open_output(path: &Path, force: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true);
    if force {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    options.open(path).map_err(|e| {
        if e.kind() == ErrorKind::AlreadyExists {
            std::io::Error::new(
                ErrorKind::AlreadyExists,
                "the file already exists (use --force to overwrite it)",
            )
        } else {
            e
        }
    })
}

/// The event name the client uses for a REST path: `OnJsonApiEvent` plus the
/// path with `/` replaced by `_`.
fn event_name(uri: &str) -> String {
    match uri {
        GAMEFLOW_PHASE_PATH => GAMEFLOW_PHASE.to_owned(),
        champ_select::SESSION_PATH => CHAMP_SELECT_SESSION.to_owned(),
        GAMEFLOW_SESSION_PATH => GAMEFLOW_SESSION.to_owned(),
        other => format!("OnJsonApiEvent{}", other.replace('/', "_")),
    }
}

/// Why the recording had to stop.
#[derive(Debug)]
enum Failure {
    /// A frame still held the signed-in player's identity. Holds the kind of
    /// field, never the value.
    Leak(&'static str),
    Write(std::io::Error),
}

/// What the game's API answered, as far as it is safe to print.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    NoConnection,
    CertificateProblem,
    Status(u16),
    Unreadable,
    Empty,
    Players(usize),
}

impl Answer {
    fn of(reply: &Result<Value, Error>) -> Self {
        match reply {
            Ok(Value::Array(rows)) if !rows.is_empty() => Self::Players(rows.len()),
            Ok(Value::Array(_) | Value::Null) => Self::Empty,
            Ok(_) | Err(Error::Json { .. }) => Self::Unreadable,
            Err(e) if e.is_certificate_problem() => Self::CertificateProblem,
            Err(Error::Status { status, .. }) => Self::Status(status.as_u16()),
            Err(_) => Self::NoConnection,
        }
    }
}

impl std::fmt::Display for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConnection => f.write_str("no connection"),
            Self::CertificateProblem => f.write_str("certificate problem"),
            Self::Status(status) => write!(f, "HTTP status {status}"),
            Self::Unreadable => f.write_str("unreadable reply"),
            Self::Empty => f.write_str("empty player list"),
            Self::Players(count) => write!(f, "{count} players"),
        }
    }
}

/// Decides when to poll the game and what to write. No I/O, and the time is
/// passed in, so it can be tested without waiting.
#[derive(Default)]
struct GameClock {
    /// The game under way, if the phase is `InProgress`.
    game: Option<Game>,
}

struct Game {
    started: Instant,
    next_poll: Instant,
    /// When a player list was last written.
    last_written: Option<Instant>,
    /// The latest list, if it was read but not written.
    held: Option<Vec<Value>>,
    name_known: bool,
    name_problem_told: bool,
    answer: Option<Answer>,
    certificate_explained: bool,
}

/// A player list that is due to be written.
#[derive(PartialEq)]
enum PlayerList {
    Complete(Vec<Value>),
    Trimmed(Vec<Value>),
}

/// The rows hold real Riot IDs, so only their number is shown.
impl std::fmt::Debug for PlayerList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, rows) = match self {
            Self::Complete(rows) => ("Complete", rows),
            Self::Trimmed(rows) => ("Trimmed", rows),
        };
        write!(f, "{kind}({} players)", rows.len())
    }
}

impl GameClock {
    /// Follows the game phase. When a game ends, returns the list that was
    /// read but never written.
    fn phase(&mut self, phase: &str, now: Instant) -> Option<Vec<Value>> {
        if phase != IN_PROGRESS {
            return self.game.take().and_then(|game| game.held);
        }
        self.game.get_or_insert(Game {
            started: now,
            next_poll: now,
            last_written: None,
            held: None,
            name_known: false,
            name_problem_told: false,
            answer: None,
            certificate_explained: false,
        });
        None
    }

    fn next_poll(&self) -> Option<Instant> {
        self.game.as_ref().map(|game| game.next_poll)
    }

    fn polled(&mut self, now: Instant) {
        if let Some(game) = &mut self.game {
            game.next_poll = now + POLL_EVERY;
        }
    }

    /// Notes an answer. If it is of another kind than the one before, returns
    /// how long the game has been in progress.
    fn answered(&mut self, answer: Answer, now: Instant) -> Option<Duration> {
        let game = self.game.as_mut()?;
        if game.answer == Some(answer) {
            return None;
        }
        game.answer = Some(answer);
        Some(now.duration_since(game.started))
    }

    /// True the first time in a game.
    fn explain_certificate(&mut self) -> bool {
        self.game
            .as_mut()
            .is_some_and(|game| !std::mem::replace(&mut game.certificate_explained, true))
    }

    /// Takes a non-empty player list: it is due now, or held back.
    fn list(&mut self, rows: Vec<Value>, now: Instant) -> Option<PlayerList> {
        let game = self.game.as_mut()?;
        let due = match game.last_written {
            None => PlayerList::Complete(rows),
            Some(at) if now.duration_since(at) >= LIST_EVERY => PlayerList::Trimmed(rows),
            Some(_) => {
                game.held = Some(rows);
                return None;
            }
        };
        game.last_written = Some(now);
        game.held = None;
        Some(due)
    }

    /// Whether to ask for the active player's name: after the first player
    /// list of a game, until there was an answer.
    fn wants_name(&self) -> bool {
        self.game
            .as_ref()
            .is_some_and(|game| game.last_written.is_some() && !game.name_known)
    }

    fn name_known(&mut self) {
        if let Some(game) = &mut self.game {
            game.name_known = true;
        }
    }

    /// True the first time in a game.
    fn tell_name_problem(&mut self) -> bool {
        self.game
            .as_mut()
            .is_some_and(|game| !std::mem::replace(&mut game.name_problem_told, true))
    }
}

/// A later player list, without what doesn't change or isn't needed.
///
/// Items keep `rawDisplayName`: without it an item's `displayName` would pass
/// for a player's, here and in `tests/replay.rs`.
fn trimmed(mut rows: Vec<Value>) -> Value {
    for row in &mut rows {
        let Some(row) = row.as_object_mut() else {
            continue;
        };
        for key in [
            "runes",
            "summonerSpells",
            "skinID",
            "skinName",
            "rawSkinName",
        ] {
            row.remove(key);
        }
        let Some(items) = row.get_mut("items").and_then(Value::as_array_mut) else {
            continue;
        };
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            item.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "count" | "displayName" | "rawDisplayName" | "itemID" | "slot"
                )
            });
        }
    }
    Value::Array(rows)
}

/// Whether a `current-summoner` reply says who is signed in. Ids alone would
/// leave the safety check without a name or tag to look for.
fn has_riot_id(summoner: &Value) -> bool {
    ["gameName", "tagLine"]
        .iter()
        .all(|key| summoner[key].as_str().is_some_and(|text| !text.is_empty()))
}

/// An error with everything that caused it, joined by `: `.
fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut next = error.source();
    while let Some(source) = next {
        text.push_str(": ");
        text.push_str(&source.to_string());
        next = source.source();
    }
    text
}

struct Recorder {
    file: File,
    redactor: redact::Redactor,
    /// The last line written for each (redacted) uri, to skip repeats.
    last: HashMap<String, String>,
    frames: usize,
    /// The client whose signed-in player the redactor knows about.
    identified_for: Option<Credentials>,
    clock: GameClock,
    bytes: usize,
}

impl Recorder {
    fn new(file: File) -> Self {
        Self {
            file,
            redactor: redact::Redactor::default(),
            last: HashMap::new(),
            frames: 0,
            identified_for: None,
            clock: GameClock::default(),
            bytes: 0,
        }
    }

    async fn handle(&mut self, event: ConnectionEvent) -> Result<(), Failure> {
        match event {
            ConnectionEvent::Connected(client) => {
                eprintln!("Connected to the League client.");
                self.identify(&client).await;
                self.snapshot(&client).await
            }
            ConnectionEvent::Event(event) => self.record(&event.uri, &event.event_type, event.data),
            ConnectionEvent::Disconnected => {
                eprintln!("The League client went away. Waiting for it to come back...");
                Ok(())
            }
        }
    }

    /// Learns who is signed in, so that player's identity can be redacted and
    /// checked for. Nothing is recorded until this works, so a frame is never
    /// written without that safety net. Once per client.
    async fn identify(&mut self, client: &LcuClient) {
        if self.identified_for.as_ref() == Some(client.credentials()) {
            return;
        }
        let mut told = false;
        loop {
            // Never print the reply: it holds the player's identity.
            let problem = match client.get::<Value>(CURRENT_SUMMONER_PATH).await {
                Ok(summoner)
                    if has_riot_id(&summoner) && self.redactor.learn_identity(&summoner) > 0 =>
                {
                    self.identified_for = Some(client.credentials().clone());
                    return;
                }
                Ok(_) => "the reply held no name and tag yet".to_owned(),
                Err(e) => e.to_string(),
            };
            if !told {
                eprintln!("Waiting for the client to say who is signed in ({problem})...");
                told = true;
            }
            tokio::time::sleep(IDENTIFY_RETRY).await;
        }
    }

    /// Writes the current state, which the event stream only reports when it
    /// changes. Endpoints that answer 404 (no champ select running) are
    /// skipped.
    async fn snapshot(&mut self, client: &LcuClient) -> Result<(), Failure> {
        for path in SNAPSHOT_PATHS {
            match client.get::<Value>(path).await {
                Ok(body) => self.record(path, "Update", body)?,
                Err(Error::Status { status, .. }) if status.as_u16() == 404 => {
                    eprintln!("snapshot {path}: not available (404), skipped");
                }
                Err(e) => eprintln!("snapshot {path}: {e}, skipped"),
            }
        }
        Ok(())
    }

    /// When to look at the game next. `None` outside a game, and as long as
    /// the signed-in player is unknown.
    fn next_poll(&self) -> Option<Instant> {
        self.identified_for.as_ref()?;
        self.clock.next_poll()
    }

    /// Looks at the game once: reads the player list and, after the first
    /// one of a game, asks who the active player is. Replies are never
    /// printed, and neither are errors that could quote one.
    async fn poll_game(&mut self, live: &LiveClient) -> Result<(), Failure> {
        let reply = live.get::<Value>(PLAYER_LIST_PATH).await;
        let answer = Answer::of(&reply);
        if let Some(after) = self.clock.answered(answer, Instant::now()) {
            eprintln!("game API, {} s into the game: {answer}", after.as_secs());
        }
        match reply {
            Ok(Value::Array(rows)) if !rows.is_empty() => {
                self.player_list(rows, Instant::now())?;
                if self.clock.wants_name() {
                    match live.active_player_name().await {
                        Ok(name) => {
                            self.clock.name_known();
                            self.record(ACTIVE_PLAYER_NAME_PATH, "Update", Value::String(name))?;
                        }
                        Err(_) if self.clock.tell_name_problem() => {
                            eprintln!("could not read the active player's name yet, trying again");
                        }
                        Err(_) => {}
                    }
                }
            }
            Err(e) if e.is_certificate_problem() && self.clock.explain_certificate() => {
                eprintln!("{}", error_chain(&e));
                eprintln!(
                    "To read the names in the certificate, run this in a second terminal: \
                     openssl s_client -connect 127.0.0.1:2999 -showcerts"
                );
            }
            _ => {}
        }
        self.clock.polled(Instant::now());
        Ok(())
    }

    /// Writes a player list if it is due.
    fn player_list(&mut self, rows: Vec<Value>, now: Instant) -> Result<(), Failure> {
        let data = match self.clock.list(rows, now) {
            Some(PlayerList::Complete(rows)) => Value::Array(rows),
            Some(PlayerList::Trimmed(rows)) => trimmed(rows),
            None => return Ok(()),
        };
        self.write(PLAYER_LIST_PATH, "Update", data)
    }

    /// Takes one frame. A phase that ends the game is preceded by the last
    /// player list, so that a recording ends with the final score.
    fn record(&mut self, uri: &str, event_type: &str, data: Value) -> Result<(), Failure> {
        if uri == GAMEFLOW_PHASE_PATH
            && let Some(phase) = data.as_str()
            && let Some(rows) = self.clock.phase(phase, Instant::now())
        {
            self.write(PLAYER_LIST_PATH, "Update", trimmed(rows))?;
        }
        self.write(uri, event_type, data)
    }

    /// Redacts one frame and appends it to the file, unless it repeats the
    /// previous frame for the same uri.
    fn write(&mut self, uri: &str, event_type: &str, data: Value) -> Result<(), Failure> {
        let (uri, data) = self.redactor.redact(uri, data);
        let frame = json!([
            WAMP_EVENT,
            event_name(&uri),
            { "uri": uri, "eventType": event_type, "data": data },
        ]);

        if let Some(kind) = self.redactor.leak(&frame) {
            return Err(Failure::Leak(kind));
        }
        let mut line = frame.to_string();
        if self.last.get(&uri) == Some(&line) {
            return Ok(());
        }

        // One write per line, straight to the OS (`File` is unbuffered), so
        // stopping the recorder at any moment loses nothing.
        line.push('\n');
        self.file
            .write_all(line.as_bytes())
            .map_err(Failure::Write)?;
        let before = self.bytes;
        self.bytes += line.len();
        if before <= MAX_COMMITTED_BYTES && self.bytes > MAX_COMMITTED_BYTES {
            eprintln!(
                "The file is now over {} KB, the limit for a committed recording. \
                 Recording goes on.",
                MAX_COMMITTED_BYTES / 1024
            );
        }
        line.pop();
        self.last.insert(uri.clone(), line);
        self.frames += 1;
        eprintln!("{event_type} {uri}");
        Ok(())
    }
}

/// Sleeps until `at`, or for ever without one.
async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let file = match open_output(&args.path, args.force) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("error: cannot create {}: {e}", args.path.display());
            return ExitCode::from(2);
        }
    };

    let live = match LiveClient::new() {
        Ok(live) => live,
        Err(e) => {
            eprintln!("error: cannot set up the game API client: {e}");
            return ExitCode::FAILURE;
        }
    };

    eprintln!(
        "Recording to {}. Waiting for the League client; press Ctrl+C to stop.",
        args.path.display()
    );
    let mut recorder = Recorder::new(file);
    let mut events = connection::watch(Options::new([
        GAMEFLOW_PHASE,
        CHAMP_SELECT_SESSION,
        GAMEFLOW_SESSION,
    ]));
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    let outcome = loop {
        let poll_at = recorder.next_poll();
        // `None` means it is time to look at the game.
        let event = tokio::select! {
            _ = &mut ctrl_c => break Ok(()),
            event = events.recv() => match event {
                Some(event) => Some(event),
                // The watcher only stops when we drop the receiver.
                None => break Ok(()),
            },
            () = sleep_until(poll_at) => None,
        };
        // Handling can wait on the client or the game, so keep Ctrl+C
        // responsive.
        let handled = tokio::select! {
            _ = &mut ctrl_c => break Ok(()),
            handled = async {
                match event {
                    Some(event) => recorder.handle(event).await,
                    None => recorder.poll_game(&live).await,
                }
            } => handled,
        };
        if let Err(failure) = handled {
            break Err(failure);
        }
    };

    eprintln!(
        "Wrote {} frames to {}",
        recorder.frames,
        args.path.display()
    );
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Leak(kind)) => {
            eprintln!(
                "error: a `{kind}` value of the signed-in player survived redaction, so that \
                 frame was NOT written. Nothing was deleted. Do not publish this recording; \
                 report the bug (the field's name, never its value)."
            );
            ExitCode::from(3)
        }
        Err(Failure::Write(e)) => {
            eprintln!("error: could not write to {}: {e}", args.path.display());
            ExitCode::FAILURE
        }
    }
}

/// Removes player identities from client JSON, keeping the same stand-in for
/// the same original across a whole recording.
mod redact {
    use std::collections::{HashMap, HashSet};

    use oxward_lcu::live::{ACTIVE_PLAYER_NAME_PATH, PLAYER_LIST_PATH};
    use serde_json::{Map, Number, Value};

    /// Wraps text the redactor wrote itself, so the final substring pass
    /// never rewrites a placeholder (a player called "Pla" must not turn
    /// `Player1` into `Player21`). Removed again before a frame is returned.
    const MARK_OPEN: char = '\u{E000}';
    const MARK_CLOSE: char = '\u{E001}';

    /// The first stand-in for a numeric id such as a summoner id.
    const FIRST_FAKE_ID: u64 = 1001;
    const FIRST_FAKE_GAME_ID: u64 = 7_000_000_001;
    /// The first timestamp of a recording becomes this one (Nov 2023).
    const FIRST_FAKE_TIME: i64 = 1_700_000_000_000;
    /// Numbers above this look like epoch milliseconds, not durations.
    const MIN_EPOCH_MS: i64 = 1_000_000_000_000;
    /// Shorter strings are neither replaced inside other strings nor looked
    /// for by the safety check: they would hit unrelated text.
    const MIN_TEXT_LEN: usize = 3;
    /// Same for numbers: a 4-digit number could be a duration or a count.
    const MIN_DIGITS: usize = 5;
    /// A key containing one of these (in any case) holds a secret. The
    /// spectator and encryption keys belong to the gameflow session; the game
    /// server addresses (`serverIp`, `observerServerIp`) would, with the time
    /// of play, narrow down which game it was.
    const SECRET_WORDS: [&str; 9] = [
        "password",
        "token",
        "jwt",
        "chatid",
        "secret",
        "auth",
        "spectatorkey",
        "encryptionkey",
        "serverip",
    ];
    const TIME_SUFFIXES: [&str; 6] = [
        "EpochMs",
        "Timestamp",
        "timestamp",
        "TimeMs",
        "gameCreation",
        "gameStartTime",
    ];
    const GAME_ID_KEYS: [&str; 3] = ["gameId", "reconnectGameId", "platformGameId"];
    /// The game's own words for teams and positions. The game spells the
    /// positions in capitals, the client's champ select in lowercase.
    const GAME_CONSTANTS: [&str; 13] = [
        "ORDER", "CHAOS", "TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY", "NONE", "top", "jungle",
        "middle", "bottom", "utility",
    ];
    /// The words of the recordings (and `ARAM`) in those fields. A player
    /// whose name or tag is one of these doesn't stop the recording there.
    const KNOWN_GAME_WORDS: [&str; 26] = [
        "ARAM",
        "BAN_PICK",
        "CLASSIC",
        "ChampSelect",
        "EndOfGame",
        "FINALIZATION",
        "GAME_STARTING",
        "GameStart",
        "HIDDEN",
        "InProgress",
        "KIWI",
        "Lobby",
        "Matchmaking",
        "NORMAL",
        "None",
        "PLANNING",
        "PRACTICETOOL",
        "PreEndOfGame",
        "ReadyCheck",
        "Reconnect",
        "TerminatedInError",
        "VISIBLE",
        "WaitingForStats",
        "ban",
        "pick",
        "ten_bans_reveal",
    ];
    /// The field names of the game's player list, which the safety check skips
    /// there: a player tagged "BOT" is not in `isBot`, and must not stop the
    /// recording in the middle of a game.
    const PLAYER_LIST_KEYS: [&str; 41] = [
        "assists",
        "canUse",
        "championName",
        "consumable",
        "count",
        "creepScore",
        "deaths",
        "displayName",
        "id",
        "isBot",
        "isDead",
        "itemID",
        "items",
        "keystone",
        "kills",
        "level",
        "position",
        "price",
        "primaryRuneTree",
        "rawChampionName",
        "rawDescription",
        "rawDisplayName",
        "rawSkinName",
        "respawnTimer",
        "riotId",
        "riotIdGameName",
        "riotIdTagLine",
        "runes",
        "scores",
        "screenPositionBottom",
        "screenPositionCenter",
        "secondaryRuneTree",
        "skinID",
        "skinName",
        "slot",
        "summonerName",
        "summonerSpellOne",
        "summonerSpellTwo",
        "summonerSpells",
        "team",
        "wardScore",
    ];
    /// What `rawChampionName` puts in front of the champion key.
    const RAW_CHAMPION_PREFIX: &str = "game_character_displayname_";

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        /// Game names, summoner names, display names.
        Name,
        /// The part after the `#` in a Riot ID.
        Tag,
        Puuid,
        /// Numeric ids (summoner id, account id), sometimes sent as strings.
        Id,
    }

    /// Keys that hold a player's identity, wherever they are in the tree. A
    /// profile icon is not a lookup key, but people recognise each other's.
    /// `dodgeIds` (in the gameflow session's `gameDodge`) lists the account
    /// ids of whoever left champ select.
    /// The game's own API spells the tag `riotIdTagLine`, and repeats the
    /// whole Riot ID in `riotId` and `summonerName`.
    const IDENTITY_KEYS: [(&str, Kind); 18] = [
        ("gameName", Kind::Name),
        ("summonerName", Kind::Name),
        ("displayName", Kind::Name),
        ("internalName", Kind::Name),
        ("playerAlias", Kind::Name),
        ("summonerInternalName", Kind::Name),
        ("riotIdGameName", Kind::Name),
        ("tagLine", Kind::Tag),
        ("riotIdTagline", Kind::Tag),
        ("riotIdTagLine", Kind::Tag),
        ("riotId", Kind::Name),
        ("puuid", Kind::Puuid),
        ("obfuscatedPuuid", Kind::Puuid),
        ("summonerId", Kind::Id),
        ("obfuscatedSummonerId", Kind::Id),
        ("accountId", Kind::Id),
        ("profileIconId", Kind::Id),
        ("dodgeIds", Kind::Id),
    ];

    /// The kind of identity a key holds. `name` counts only in an object that
    /// also has a `puuid` or `summonerId` (champions have a `name` too).
    fn identity_key(key: &str, has_identity_sibling: bool) -> Option<(&'static str, Kind)> {
        if key == "playerId" {
            return Some(("playerId", Kind::Id));
        }
        if key == "name" && has_identity_sibling {
            return Some(("name", Kind::Name));
        }
        IDENTITY_KEYS.iter().find(|(name, _)| *name == key).copied()
    }

    /// Whether this value is the game's own data and never a player's
    /// identity, whatever it happens to spell. A player can be called "Boots"
    /// or have the tag `TOP`; these values must survive that.
    ///
    /// Items, runes and summoner spells have a `displayName` too. A
    /// `rawDisplayName` next to it is what tells them from a player's.
    fn is_game_data(key: &str, value: &Value, has_raw_display_name: bool) -> bool {
        let Some(text) = value.as_str() else {
            return false;
        };
        // Asset paths: a name can't hold the `/` of one.
        if text.trim_start_matches('/').starts_with("lol-game-data/") {
            return true;
        }
        match key {
            // The client's own states: `InProgress`, `VISIBLE`, `ARAM`, `pick`.
            "phase" | "nameVisibilityType" | "gameMode" | "type" | "selectedRole" => true,
            "championName" | "rawChampionName" | "skinName" | "rawSkinName" => true,
            "displayName" | "rawDisplayName" | "rawDescription" => has_raw_display_name,
            "team" | "position" | "assignedPosition" | "selectedPosition" => {
                GAME_CONSTANTS.contains(&text)
            }
            _ => false,
        }
    }

    /// The gameflow phase, such as `InProgress`.
    fn is_phase(uri: &str, data: &Value) -> bool {
        uri == super::GAMEFLOW_PHASE_PATH && data.is_string()
    }

    /// The champion's name and key of a player row, lowercase. Empty for any
    /// other object.
    fn row_champions(map: &Map<String, Value>) -> Vec<String> {
        let name = map.get("championName").and_then(Value::as_str);
        let key = map
            .get("rawChampionName")
            .and_then(Value::as_str)
            .and_then(|raw| raw.strip_prefix(RAW_CHAMPION_PREFIX));
        [name, key]
            .into_iter()
            .flatten()
            .map(|champion| champion.trim().to_lowercase())
            .filter(|champion| !champion.is_empty())
            .collect()
    }

    /// A Riot ID's name and, if there is a `#`, its tag. A game name can't
    /// hold a `#`, so the last one is the separator.
    fn split_riot_id(text: &str) -> (&str, Option<&str>) {
        match text.rsplit_once('#') {
            Some((name, tag)) => (name, Some(tag)),
            None => (text, None),
        }
    }

    /// Hands out numbered stand-ins, the same one for the same original.
    struct Pool {
        prefix: &'static str,
        first: u64,
        assigned: HashMap<String, String>,
    }

    impl Pool {
        fn new(prefix: &'static str, first: u64) -> Self {
            Self {
                prefix,
                first,
                assigned: HashMap::new(),
            }
        }

        /// The stand-in for `original` (names compare without case) and
        /// whether this is the first time it was asked for.
        fn placeholder(&mut self, original: &str) -> (String, bool) {
            let key = original.to_lowercase();
            if let Some(existing) = self.assigned.get(&key) {
                return (existing.clone(), false);
            }
            let number = self.first + self.assigned.len() as u64;
            let placeholder = format!("{}{number}", self.prefix);
            self.assigned.insert(key, placeholder.clone());
            (placeholder, true)
        }
    }

    /// An original value that must not appear inside any string of a frame.
    struct Replacement {
        from: String,
        to: String,
        /// Digits only: matches must not touch other digits.
        whole_number: bool,
        /// A name or tag: someone else's is only replaced where it stands
        /// alone, so that it can't rewrite the game's words.
        name_or_tag: bool,
    }

    /// An original value of the signed-in player, for the safety check.
    struct Forbidden {
        kind: &'static str,
        /// Lowercase.
        value: String,
        whole_number: bool,
    }

    pub struct Redactor {
        names: Pool,
        tags: Pool,
        puuids: Pool,
        ids: Pool,
        /// Non-numeric text where an id was expected.
        id_words: Pool,
        games: Pool,
        /// UUIDs under keys no other rule knows.
        uuids: Pool,
        first_time: Option<i64>,
        /// Champion names and keys of every player row so far, lowercase.
        champions: HashSet<String>,
        /// Longest first, so a name that contains another is replaced whole.
        replacements: Vec<Replacement>,
        forbidden: Vec<Forbidden>,
    }

    impl Default for Redactor {
        fn default() -> Self {
            Self {
                names: Pool::new("Player", 1),
                tags: Pool::new("TAG", 1),
                puuids: Pool::new("puuid-", 1),
                ids: Pool::new("", FIRST_FAKE_ID),
                id_words: Pool::new("id-", 1),
                games: Pool::new("", FIRST_FAKE_GAME_ID),
                uuids: Pool::new("uuid-", 1),
                first_time: None,
                champions: HashSet::new(),
                replacements: Vec::new(),
                forbidden: Vec::new(),
            }
        }
    }

    impl Redactor {
        /// Learns the signed-in player from a `current-summoner` reply: their
        /// values get stand-ins first (so they are `Player1` and so on), and
        /// the safety check ([`Self::leak`]) will look for them. Returns how
        /// many values the reply held.
        pub fn learn_identity(&mut self, summoner: &Value) -> usize {
            let found = self.forbid_all(summoner);
            // The reply's timestamps must not decide the recording's origin.
            let first_time = self.first_time;
            let _ = self.redact("", summoner.clone());
            self.first_time = first_time;
            found
        }

        fn forbid_all(&mut self, value: &Value) -> usize {
            match value {
                Value::Array(items) => items
                    .iter()
                    .map(|item| self.forbid_all(item))
                    .sum::<usize>(),
                Value::Object(map) => {
                    let has_raw = map.contains_key("rawDisplayName");
                    map.iter()
                        .map(|(key, child)| match identity_key(key, false) {
                            _ if is_game_data(key, child, has_raw) => 0,
                            Some((kind, what)) => match child {
                                Value::String(text) if what == Kind::Name => {
                                    let (name, tag) = split_riot_id(text);
                                    self.forbid(kind, name)
                                        + tag.map_or(0, |tag| self.forbid(kind, tag))
                                }
                                Value::String(text) => self.forbid(kind, text),
                                Value::Number(n) if !is_zero(n) => {
                                    self.forbid(kind, &n.to_string())
                                }
                                Value::Array(_) | Value::Object(_) => self.forbid_all(child),
                                _ => 0,
                            },
                            None => self.forbid_all(child),
                        })
                        .sum::<usize>()
                }
                _ => 0,
            }
        }

        /// Returns 1 if the value can be searched for, else 0.
        fn forbid(&mut self, kind: &'static str, value: &str) -> usize {
            let whole_number = is_digits(value);
            let long_enough = if whole_number {
                value.len() >= MIN_DIGITS
            } else {
                value.chars().count() >= MIN_TEXT_LEN
            };
            if !long_enough {
                return 0;
            }
            let value = value.to_lowercase();
            if !self.forbidden.iter().any(|f| f.value == value) {
                self.forbidden.push(Forbidden {
                    kind,
                    value,
                    whole_number,
                });
            }
            1
        }

        /// Redacts one frame's `uri` and `data`.
        pub fn redact(&mut self, uri: &str, mut data: Value) -> (String, Value) {
            // The phase is a bare string, so no key says that it is game data.
            if is_phase(uri, &data) {
                return (uri.to_owned(), data);
            }
            if uri == ACTIVE_PLAYER_NAME_PATH {
                self.active_player_name(&mut data);
            } else {
                self.walk(&mut data);
            }
            // The paths the recorder asks for hold no identity, and a player
            // tagged "list" must not rewrite them.
            let uri = if super::FIXED_PATHS.contains(&uri) {
                uri.to_owned()
            } else {
                self.finish_text(uri)
            };
            self.finish(&mut data);
            (uri, data)
        }

        /// This reply is a bare string, which the key rules never see. It is
        /// a champion's name in streamer mode, so it is compared with every
        /// champion of the player rows. Any other shape is unknown, and
        /// dropped.
        fn active_player_name(&mut self, value: &mut Value) {
            match value {
                Value::String(text) if text.is_empty() => {}
                Value::String(text) => {
                    let champions: Vec<String> = self.champions.iter().cloned().collect();
                    *text = self.text_placeholder(Kind::Name, text, &champions);
                }
                _ => *value = Value::Null,
            }
        }

        /// The safety check: the kind of field whose original value from the
        /// signed-in player is still in the redacted `frame`, if any.
        ///
        /// Game data is left out of the search, because the player's tag may
        /// be `TOP` or their name part of an item's. So are the uri and event
        /// name of the recorder's own paths, and the player list's own field
        /// names. A champion name kept as a player's name is searched like
        /// anything else.
        pub fn leak(&self, frame: &Value) -> Option<&'static str> {
            let uri = frame[2]["uri"].as_str().unwrap_or_default();
            let known_keys: &[&str] = if uri == PLAYER_LIST_PATH {
                &PLAYER_LIST_KEYS
            } else {
                &[]
            };
            if let Some(kind) = self.own_game_word(uri, &frame[2]["data"]) {
                return Some(kind);
            }
            let mut checked = frame.clone();
            if super::FIXED_PATHS.contains(&uri) {
                checked[1] = Value::Null;
                checked[2]["uri"] = Value::Null;
            }
            if is_phase(uri, &checked[2]["data"]) {
                checked[2]["data"] = Value::Null;
            }
            blank_game_data(&mut checked);
            let mut text = String::new();
            keys_and_values(&checked, known_keys, &mut text);
            self.leak_in_text(&text)
        }

        /// The fields with the game's words are left out of the search, so
        /// here one that is nothing but the own name or tag is looked for.
        fn own_game_word(&self, key: &str, value: &Value) -> Option<&'static str> {
            match value {
                Value::Array(items) => items.iter().find_map(|item| self.own_game_word(key, item)),
                Value::Object(map) => map
                    .iter()
                    .find_map(|(key, child)| self.own_game_word(key, child)),
                Value::String(text) => {
                    let game_word = matches!(
                        key,
                        "phase"
                            | "nameVisibilityType"
                            | "gameMode"
                            | "type"
                            | "selectedRole"
                            | super::GAMEFLOW_PHASE_PATH
                    );
                    if !game_word || KNOWN_GAME_WORDS.contains(&text.as_str()) {
                        return None;
                    }
                    let text = text.to_lowercase();
                    self.forbidden
                        .iter()
                        .find(|f| f.value == text)
                        .map(|f| f.kind)
                }
                _ => None,
            }
        }

        /// Searches `text` as it is. Names match without regard to case,
        /// numbers only as whole numbers.
        fn leak_in_text(&self, text: &str) -> Option<&'static str> {
            let text = erase_placeholders(text).to_lowercase();
            self.forbidden
                .iter()
                .find(|f| {
                    if f.whole_number {
                        text.match_indices(&f.value).any(|(at, found)| {
                            let before = text[..at].bytes().next_back();
                            let after = text.as_bytes().get(at + found.len());
                            !before.is_some_and(|b| b.is_ascii_digit())
                                && !after.is_some_and(u8::is_ascii_digit)
                        })
                    } else {
                        text.contains(&f.value)
                    }
                })
                .map(|f| f.kind)
        }

        /// Pass one: applies the key rules to the tree, and records every
        /// original it replaces.
        fn walk(&mut self, value: &mut Value) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(|item| self.walk(item)),
                Value::Object(map) => {
                    let has_identity = map.contains_key("puuid") || map.contains_key("summonerId");
                    let has_raw = map.contains_key("rawDisplayName");
                    let champions = row_champions(map);
                    self.champions.extend(champions.iter().cloned());
                    for (key, child) in map.iter_mut() {
                        if is_secret_key(key) {
                            scrub_secret(child);
                        } else if is_game_data(key, child, has_raw) {
                            // Marked, so that pass two leaves it alone.
                            if let Value::String(text) = child {
                                *text = mark(text);
                            }
                        } else if let Some((_, kind)) = identity_key(key, has_identity) {
                            self.identity(kind, child, &champions);
                        } else if GAME_ID_KEYS.contains(&key.as_str()) {
                            self.game_id(child);
                        } else if TIME_SUFFIXES.iter().any(|suffix| key.ends_with(suffix)) {
                            self.time(child);
                        } else {
                            self.walk(child);
                        }
                    }
                }
                Value::String(text) if is_uuid(text) => self.uuid(text),
                _ => {}
            }
        }

        /// A UUID under a key no other rule knows, such as the champ select
        /// session's `id`. It may name a session or a player, so it never
        /// stays. One that already has a stand-in is left to pass two.
        fn uuid(&mut self, text: &mut String) {
            let known = self
                .replacements
                .iter()
                .any(|r| r.from.eq_ignore_ascii_case(text));
            if !known {
                *text = mark(&assign(&mut self.uuids, &mut self.replacements, text));
            }
        }

        /// Empty strings, zero and null stay as they are: that is how hidden
        /// players arrive.
        fn identity(&mut self, kind: Kind, value: &mut Value, champions: &[String]) {
            match value {
                Value::String(text) if text.is_empty() => {}
                Value::String(text) => *text = self.text_placeholder(kind, text, champions),
                Value::Number(n) if !is_zero(n) => *value = self.number_placeholder(n),
                // A list of ids, such as `dodgeIds`: each one is an identity.
                Value::Array(items) => items
                    .iter_mut()
                    .for_each(|item| self.identity(kind, item, champions)),
                Value::Object(_) => self.walk(value),
                _ => {}
            }
        }

        /// The marked stand-in for a text. A name may be a whole Riot ID,
        /// whose parts get the same stand-ins as when they come on their own.
        ///
        /// A name that is one of `champions` stays: in streamer mode the game
        /// puts champion names where names belong, and the recording has to
        /// show where. It joins no list, so the same word elsewhere is
        /// treated by its own key.
        fn text_placeholder(&mut self, kind: Kind, original: &str, champions: &[String]) -> String {
            if kind != Kind::Name {
                return self.stand_in(kind, original);
            }
            let (name, tag) = split_riot_id(original);
            let lower = name.trim().to_lowercase();
            let mut out = if name.is_empty() {
                String::new()
            } else if champions.contains(&lower) {
                mark(name)
            } else {
                self.stand_in(Kind::Name, name)
            };
            if let Some(tag) = tag {
                out.push('#');
                if !tag.is_empty() {
                    out.push_str(&self.stand_in(Kind::Tag, tag));
                }
            }
            out
        }

        fn stand_in(&mut self, kind: Kind, original: &str) -> String {
            let pool = match kind {
                Kind::Name => &mut self.names,
                Kind::Tag => &mut self.tags,
                Kind::Puuid => &mut self.puuids,
                // A numeric id sent as a string stays a number-like string.
                Kind::Id if is_digits(original) => &mut self.ids,
                Kind::Id => &mut self.id_words,
            };
            mark(&assign(pool, &mut self.replacements, original))
        }

        fn number_placeholder(&mut self, n: &Number) -> Value {
            let placeholder = assign(&mut self.ids, &mut self.replacements, &n.to_string());
            Value::from(parse_fake(&placeholder))
        }

        /// A game id keeps its type: a number stays a number.
        fn game_id(&mut self, value: &mut Value) {
            match value {
                Value::String(text) if !text.is_empty() => {
                    *text = mark(&assign(&mut self.games, &mut self.replacements, text));
                }
                Value::Number(n) if !is_zero(n) => {
                    let fake = assign(&mut self.games, &mut self.replacements, &n.to_string());
                    *value = Value::from(parse_fake(&fake));
                }
                Value::Array(_) | Value::Object(_) => self.walk(value),
                _ => {}
            }
        }

        /// Shifts epoch milliseconds, as a number or as text, so the
        /// recording starts at a fixed time, keeping the differences between
        /// timestamps.
        fn time(&mut self, value: &mut Value) {
            match value {
                Value::Number(n) => {
                    if let Some(shifted) = n.as_i64().and_then(|m| self.shifted(m)) {
                        *value = Value::from(shifted);
                    }
                }
                Value::String(text) if is_digits(text) => {
                    if let Some(shifted) = text.parse().ok().and_then(|m| self.shifted(m)) {
                        *text = mark(&shifted.to_string());
                    }
                }
                Value::Array(_) | Value::Object(_) => self.walk(value),
                _ => {}
            }
        }

        /// The new time for `millis`, if it looks like epoch milliseconds.
        fn shifted(&mut self, millis: i64) -> Option<i64> {
            (millis > MIN_EPOCH_MS).then(|| {
                let first = *self.first_time.get_or_insert(millis);
                millis - first + FIRST_FAKE_TIME
            })
        }

        /// Pass two: replaces every original the redactor has seen inside
        /// every string of the tree, and every number that equals one (an id
        /// under a key the rules above don't know), and removes the markers.
        fn finish(&self, value: &mut Value) {
            match value {
                Value::String(text) => *text = self.finish_text(text),
                Value::Number(n) => {
                    let n = n.to_string();
                    if let Some(r) = self
                        .replacements
                        .iter()
                        .find(|r| r.whole_number && r.from == n)
                    {
                        *value =
                            r.to.parse::<u64>()
                                .map_or_else(|_| Value::from(r.to.clone()), Value::from);
                    }
                }
                Value::Array(items) => items.iter_mut().for_each(|item| self.finish(item)),
                Value::Object(map) => map.values_mut().for_each(|child| self.finish(child)),
                _ => {}
            }
        }

        /// Whether this is a value of the signed-in player.
        fn is_own(&self, original: &str) -> bool {
            let original = original.to_lowercase();
            self.forbidden.iter().any(|f| f.value == original)
        }

        fn finish_text(&self, text: &str) -> String {
            let mut out = String::with_capacity(text.len());
            let mut at = 0;
            'scan: while at < text.len() {
                let rest = &text[at..];
                if let Some(inner) = rest.strip_prefix(MARK_OPEN)
                    && let Some(end) = inner.find(MARK_CLOSE)
                {
                    out.push_str(&inner[..end]);
                    at += MARK_OPEN.len_utf8() + end + MARK_CLOSE.len_utf8();
                    continue;
                }
                for r in &self.replacements {
                    if matches_at(text, at, r)
                        && (!r.name_or_tag
                            || stands_alone(text, at, r.from.len())
                            || self.is_own(&r.from))
                    {
                        out.push_str(&r.to);
                        at += r.from.len();
                        continue 'scan;
                    }
                }
                let ch = rest.chars().next().expect("rest is not empty");
                out.push(ch);
                at += ch.len_utf8();
            }
            out
        }
    }

    /// The usual spelling: 8-4-4-4-12 hexadecimal digits.
    fn is_uuid(text: &str) -> bool {
        text.len() == 36
            && text.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    }

    /// The stand-in for `original` from `pool`. A new original also joins
    /// the list for the final pass, if it is long enough to search for.
    fn assign(pool: &mut Pool, replacements: &mut Vec<Replacement>, original: &str) -> String {
        let (placeholder, is_new) = pool.placeholder(original);
        if is_new {
            let whole_number = is_digits(original);
            let long_enough = if whole_number {
                original.len() >= MIN_DIGITS
            } else {
                original.chars().count() >= MIN_TEXT_LEN
            };
            let known = replacements
                .iter()
                .any(|r| r.from.eq_ignore_ascii_case(original));
            if long_enough && !known {
                replacements.push(Replacement {
                    from: original.to_owned(),
                    to: placeholder.clone(),
                    whole_number,
                    name_or_tag: matches!(pool.prefix, "Player" | "TAG"),
                });
                replacements.sort_by_key(|r| std::cmp::Reverse(r.from.len()));
            }
        }
        placeholder
    }

    /// Does `r.from` occur at byte `at` of `text`? Ignores ASCII case.
    fn matches_at(text: &str, at: usize, r: &Replacement) -> bool {
        let bytes = text.as_bytes();
        let end = at + r.from.len();
        let Some(candidate) = bytes.get(at..end) else {
            return false;
        };
        if !candidate.eq_ignore_ascii_case(r.from.as_bytes()) {
            return false;
        }
        if r.whole_number {
            let before = at.checked_sub(1).map(|i| bytes[i]);
            let after = bytes.get(end).copied();
            return !before.is_some_and(|b| b.is_ascii_digit())
                && !after.is_some_and(|b| b.is_ascii_digit());
        }
        true
    }

    /// Whether no letter or digit, in any script, touches the `length` bytes
    /// at byte `at` of `text`.
    fn stands_alone(text: &str, at: usize, length: usize) -> bool {
        let before = text[..at].chars().next_back();
        let after = text[at + length..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    }

    /// Removes the stand-ins the redactor itself writes (`Player3`, `TAG1`,
    /// `puuid-2`, `uuid-1`, `id-1`, `redacted`), so a player called "Player"
    /// doesn't trip the safety check.
    fn erase_placeholders(line: &str) -> String {
        const PREFIXES: [&str; 6] = ["Player", "TAG", "puuid-", "uuid-", "id-", "redacted"];
        let mut out = String::with_capacity(line.len());
        let mut at = 0;
        while at < line.len() {
            let rest = &line[at..];
            if let Some(prefix) = PREFIXES.iter().find(|p| rest.starts_with(**p)) {
                let digits = rest[prefix.len()..]
                    .bytes()
                    .take_while(u8::is_ascii_digit)
                    .count();
                if digits > 0 || *prefix == "redacted" {
                    // A separator no name contains, so neighbours don't join.
                    out.push('\0');
                    at += prefix.len() + digits;
                    continue;
                }
            }
            let ch = rest.chars().next().expect("rest is not empty");
            out.push(ch);
            at += ch.len_utf8();
        }
        out
    }

    /// Empties every value that is game data, before the safety check.
    fn blank_game_data(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(blank_game_data),
            Value::Object(map) => {
                let has_raw = map.contains_key("rawDisplayName");
                for (key, child) in map.iter_mut() {
                    if is_game_data(key, child, has_raw) {
                        *child = Value::String(String::new());
                    } else {
                        blank_game_data(child);
                    }
                }
            }
            _ => {}
        }
    }

    /// Every key (except the `known` ones) and every value of a tree, each on
    /// a line of its own.
    fn keys_and_values(value: &Value, known: &[&str], out: &mut String) {
        match value {
            Value::Array(items) => items
                .iter()
                .for_each(|item| keys_and_values(item, known, out)),
            Value::Object(map) => {
                for (key, child) in map {
                    if !known.contains(&key.as_str()) {
                        out.push_str(key);
                        out.push('\n');
                    }
                    keys_and_values(child, known, out);
                }
            }
            Value::String(text) => {
                out.push_str(text);
                out.push('\n');
            }
            other => {
                out.push_str(&other.to_string());
                out.push('\n');
            }
        }
    }

    /// Replaces a secret's value, whatever is inside it.
    fn scrub_secret(value: &mut Value) {
        match value {
            Value::String(text) if !text.is_empty() => *text = mark("redacted"),
            Value::Number(n) if !is_zero(n) => *value = Value::from(0),
            Value::Array(items) => items.iter_mut().for_each(scrub_secret),
            Value::Object(map) => map.values_mut().for_each(scrub_secret),
            _ => {}
        }
    }

    fn is_secret_key(key: &str) -> bool {
        let key = key.to_lowercase();
        SECRET_WORDS.iter().any(|word| key.contains(word))
    }

    fn is_zero(n: &Number) -> bool {
        n.as_f64() == Some(0.0)
    }

    fn is_digits(text: &str) -> bool {
        !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
    }

    fn mark(text: &str) -> String {
        format!("{MARK_OPEN}{text}{MARK_CLOSE}")
    }

    fn parse_fake(placeholder: &str) -> u64 {
        placeholder.parse().expect("numeric pools hand out numbers")
    }

    #[cfg(test)]
    mod tests {
        use serde_json::json;

        use super::*;

        fn redact(redactor: &mut Redactor, data: Value) -> Value {
            redactor.redact("/test", data).1
        }

        #[test]
        fn replaces_identities_in_nested_arrays() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "myTeam": [{
                        "gameName": "Alice", "tagLine": "EUW", "puuid": "abc-123",
                        "summonerId": 4_000_001, "obfuscatedPuuid": "obf-1",
                        "summonerName": "Alice", "championId": 64,
                    }],
                    "other": {"list": [[{"displayName": "Bob", "accountId": 5_000_002}]]},
                }),
            );
            // Objects are walked in key order: `myTeam` before `other`.
            let me = &out["myTeam"][0];
            assert_eq!(me["gameName"], "Player1");
            assert_eq!(me["summonerName"], "Player1");
            assert_eq!(me["tagLine"], "TAG1");
            assert_eq!(me["obfuscatedPuuid"], "puuid-1");
            assert_eq!(me["puuid"], "puuid-2");
            assert_eq!(me["summonerId"], 1001);
            assert_eq!(me["championId"], 64);
            assert_eq!(out["other"]["list"][0][0]["displayName"], "Player2");
            assert_eq!(out["other"]["list"][0][0]["accountId"], 1002);
            assert!(!out.to_string().contains("Alice"));
        }

        /// Always empty in the recordings so far, but it is a player's name.
        #[test]
        fn the_player_alias_is_a_name() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({"myTeam": [{"playerAlias": "Alice Smith"}, {"playerAlias": ""}]}),
            );
            assert_eq!(out["myTeam"][0]["playerAlias"], "Player1");
            assert_eq!(out["myTeam"][1]["playerAlias"], "");
        }

        /// The strings of `before` that differ in `after`, outside the fields
        /// that hold an identity (those get new stand-ins).
        fn changed(before: &Value, after: &Value, out: &mut Vec<(String, String)>) {
            match (before, after) {
                (Value::Array(a), Value::Array(b)) => {
                    a.iter().zip(b).for_each(|(a, b)| changed(a, b, out));
                }
                (Value::Object(a), Value::Object(b)) => {
                    for (key, child) in a {
                        if identity_key(key, true).is_none() {
                            changed(child, &b[key], out);
                        }
                    }
                }
                (Value::String(a), Value::String(b)) if a != b => {
                    out.push((a.clone(), b.clone()));
                }
                _ => {}
            }
        }

        #[test]
        fn a_tag_that_is_part_of_a_game_word_leaves_the_recordings_alone() {
            let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
            let frames: Vec<Value> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
                .flat_map(|path| {
                    let text = std::fs::read_to_string(path).unwrap();
                    text.lines()
                        .map(|line| serde_json::from_str(line).unwrap())
                        .collect::<Vec<Value>>()
                })
                .collect();
            assert!(!frames.is_empty());

            for tag in ["Sim", "Ram", "Dodge", "Pro", "VIS", "TOP"] {
                let mut r = Redactor::default();
                redact(&mut r, json!({"gameName": "Stranger", "tagLine": tag}));
                let mut differences = Vec::new();
                for frame in &frames {
                    let uri = frame[2]["uri"].as_str().unwrap();
                    let data = &frame[2]["data"];
                    let out = r.redact(uri, data.clone()).1;
                    // A bare name, so it gets a new stand-in like any other.
                    if uri != ACTIVE_PLAYER_NAME_PATH {
                        changed(data, &out, &mut differences);
                    }
                }
                differences.sort();
                differences.dedup();
                assert!(differences.is_empty(), "{tag}: {differences:?}");
            }
        }

        #[test]
        fn names_of_others_go_where_they_stand_alone() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "players": [
                        {"gameName": "Jane Doe"},
                        {"gameName": "Bob", "tagLine": "EUW"},
                        {"gameName": "\u{d64d}\u{ae38}\u{b3d9}"},
                    ],
                    "text": "Jane Doe, Bob#EUW and Bob: (\u{d64d}\u{ae38}\u{b3d9}) Bobby",
                }),
            );
            assert_eq!(
                out["text"],
                "Player1, Player2#TAG1 and Player2: (Player3) Bobby"
            );
        }

        #[test]
        fn the_own_name_goes_even_inside_a_word() {
            let mut r = Redactor::default();
            r.learn_identity(&json!({"gameName": "Bob"}));
            let out = redact(&mut r, json!({"text": "xBoby"}));
            assert_eq!(out["text"], "xPlayer1y");
        }

        #[test]
        fn hidden_players_stay_empty() {
            let mut r = Redactor::default();
            let hidden = json!({
                "gameName": "", "tagLine": "", "puuid": "", "summonerId": 0,
                "obfuscatedSummonerId": 0, "summonerName": null, "name": "",
            });
            assert_eq!(redact(&mut r, hidden.clone()), hidden);
            // And they didn't use up a stand-in.
            let out = redact(&mut r, json!({"gameName": "Carol"}));
            assert_eq!(out["gameName"], "Player1");
        }

        #[test]
        fn mappings_are_consistent_across_frames() {
            let mut r = Redactor::default();
            let first = redact(
                &mut r,
                json!({"a": {"gameName": "Alice", "summonerId": 111_111}, "b": {"gameName": "Bob"}}),
            );
            let second = redact(
                &mut r,
                json!({"x": [{"gameName": "Bob", "summonerId": 222_222}, {"gameName": "Alice", "summonerId": 111_111}]}),
            );
            assert_eq!(first["a"]["gameName"], "Player1");
            assert_eq!(first["b"]["gameName"], "Player2");
            assert_eq!(second["x"][0]["gameName"], "Player2");
            assert_eq!(second["x"][1]["gameName"], "Player1");
            assert_eq!(first["a"]["summonerId"], second["x"][1]["summonerId"]);
            assert_ne!(first["a"]["summonerId"], second["x"][0]["summonerId"]);
        }

        #[test]
        fn uuids_are_replaced_under_any_key() {
            const SESSION: &str = "0a1b2c3d-1111-4222-8333-444455556666";
            const PLAYER: &str = "0A1B2C3D-aaaa-4bbb-8ccc-ddddeeeeffff";
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "a": {"puuid": PLAYER},
                    "id": SESSION,
                    "list": [SESSION, PLAYER, "not-a-uuid", ""],
                    "text": format!("room {SESSION}"),
                }),
            );
            assert_eq!(out["a"]["puuid"], "puuid-1");
            assert_eq!(out["id"], "uuid-1");
            assert_eq!(out["list"], json!(["uuid-1", "puuid-1", "not-a-uuid", ""]));
            assert_eq!(out["text"], "room uuid-1");
            // The same stand-in in the next frame.
            assert_eq!(redact(&mut r, json!({"id": SESSION}))["id"], "uuid-1");
        }

        #[test]
        fn names_ignore_case() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({"gameName": "Alice Smith", "internalName": "alice smith"}),
            );
            assert_eq!(out["gameName"], out["internalName"]);
        }

        #[test]
        fn numeric_ids_keep_their_type() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({"a": {"summonerId": "123456"}, "b": {"summonerId": 123_456}, "c": {"playerId": "odd-id"}}),
            );
            assert_eq!(out["a"]["summonerId"], "1001");
            assert_eq!(out["b"]["summonerId"], 1001);
            assert_eq!(out["c"]["playerId"], "id-1");
        }

        #[test]
        fn dodge_ids_are_replaced_like_account_ids() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "player": {"accountId": 2_345_678_901_u64},
                    "gameDodge": {"dodgeIds": [2_345_678_901_u64, 3_456_789_012_u64], "state": "PartyDodged"},
                }),
            );
            let mine = out["player"]["accountId"].clone();
            assert_eq!(out["gameDodge"]["dodgeIds"][0], mine);
            assert_ne!(out["gameDodge"]["dodgeIds"][1], 3_456_789_012_u64);
            assert_eq!(out["gameDodge"]["state"], "PartyDodged");
        }

        #[test]
        fn known_ids_are_replaced_under_unknown_keys() {
            let mut r = Redactor::default();
            r.learn_identity(&json!({"accountId": 2_345_678_901_u64, "summonerId": 98_765_432}));
            let out = redact(
                &mut r,
                json!({"someNewField": 2_345_678_901_u64, "list": [98_765_432], "other": 98_765_433}),
            );
            assert_ne!(out["someNewField"], 2_345_678_901_u64);
            assert_ne!(out["list"][0], 98_765_432);
            assert_eq!(out["other"], 98_765_433);
            assert!(r.leak_in_text(&out.to_string()).is_none());
        }

        #[test]
        fn profile_icons_are_replaced_consistently() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!([{"profileIconId": 4568}, {"profileIconId": 29}, {"profileIconId": 4568}, {"profileIconId": 0}]),
            );
            assert_eq!(out[0]["profileIconId"], out[2]["profileIconId"]);
            assert_ne!(out[0]["profileIconId"], 4568);
            assert_ne!(out[1]["profileIconId"], 29);
            assert_eq!(out[3]["profileIconId"], 0);
        }

        #[test]
        fn champion_names_are_kept() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "champions": [{"id": 64, "name": "Lee Sin"}],
                    "map": {"name": "Summoner's Rift"},
                    "player": {"name": "Alice", "puuid": "p-1"},
                    "other": {"name": "Carol", "summonerId": 0},
                }),
            );
            assert_eq!(out["champions"][0]["name"], "Lee Sin");
            assert_eq!(out["map"]["name"], "Summoner's Rift");
            // `other` comes before `player`. Its `name` counts as a player's,
            // because the `summonerId` key is there, even though it is 0.
            assert_eq!(out["other"]["name"], "Player1");
            assert_eq!(out["player"]["name"], "Player2");
        }

        #[test]
        fn secrets_are_redacted() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "chatDetails": {"multiUserChatId": "room@pvp.net", "multiUserChatPassword": "hunter2"},
                    "accessToken": "t0k3n",
                    "jwt": "a.b.c",
                    "gameData": {"spectatorKey": "k3y"},
                    "gameClient": {"serverIp": "203.0.113.7", "observerServerIp": "203.0.113.8", "serverPort": 7397},
                    "clientSecret": 123,
                    "nested": {"authInfo": {"x": "y", "n": [1, "z"]}},
                    "emptyPassword": "",
                    "keep": "me",
                }),
            );
            assert_eq!(out["chatDetails"]["multiUserChatId"], "redacted");
            assert_eq!(out["chatDetails"]["multiUserChatPassword"], "redacted");
            assert_eq!(out["accessToken"], "redacted");
            assert_eq!(out["jwt"], "redacted");
            assert_eq!(out["gameData"]["spectatorKey"], "redacted");
            assert_eq!(out["gameClient"]["serverIp"], "redacted");
            assert_eq!(out["gameClient"]["observerServerIp"], "redacted");
            assert_eq!(out["gameClient"]["serverPort"], 7397);
            assert_eq!(out["clientSecret"], 0);
            assert_eq!(
                out["nested"]["authInfo"],
                json!({"x": "redacted", "n": [0, "redacted"]})
            );
            assert_eq!(out["emptyPassword"], "");
            assert_eq!(out["keep"], "me");
        }

        #[test]
        fn game_ids_become_fake_ids_of_the_same_type() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "gameId": 6_543_210_987_u64,
                    "gameData": {"gameId": 6_543_210_987_u64},
                    "reconnectGameId": "6543210987",
                    "platformGameId": "9999999999",
                    "other": {"gameId": 0},
                }),
            );
            assert_eq!(out["gameId"], 7_000_000_001_u64);
            assert_eq!(out["gameData"]["gameId"], 7_000_000_001_u64);
            assert_eq!(out["reconnectGameId"], "7000000001");
            assert_eq!(out["platformGameId"], "7000000002");
            assert_eq!(out["other"]["gameId"], 0);
        }

        #[test]
        fn timestamps_shift_but_keep_their_differences() {
            let mut r = Redactor::default();
            let first = redact(
                &mut r,
                json!({"timer": {"internalNowInEpochMs": 1_765_000_000_000_i64, "adjustedTimeLeftInPhase": 27_000}}),
            );
            let second = redact(
                &mut r,
                json!({"timer": {"internalNowInEpochMs": 1_765_000_004_500_i64}, "gameStartTimestamp": 1_765_000_010_000_i64, "tiny": {"startTimeMs": 5}}),
            );
            assert_eq!(
                first["timer"]["internalNowInEpochMs"],
                1_700_000_000_000_i64
            );
            assert_eq!(
                second["timer"]["internalNowInEpochMs"],
                1_700_000_004_500_i64
            );
            assert_eq!(second["gameStartTimestamp"], 1_700_000_010_000_i64);
            // Durations and small numbers are untouched.
            assert_eq!(first["timer"]["adjustedTimeLeftInPhase"], 27_000);
            assert_eq!(second["tiny"]["startTimeMs"], 5);
        }

        #[test]
        fn game_times_and_times_as_text_shift_too() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "gameCreation": 1_765_000_000_000_i64,
                    "gameStartTime": 1_765_000_004_500_i64,
                    "startTimestamp": "1765000010000",
                    "gameStartTimestamp": "",
                    "other": {"gameStartTime": "12"},
                }),
            );
            assert_eq!(out["gameCreation"], 1_700_000_000_000_i64);
            assert_eq!(out["gameStartTime"], 1_700_000_004_500_i64);
            assert_eq!(out["startTimestamp"], "1700000010000");
            assert_eq!(out["gameStartTimestamp"], "");
            assert_eq!(out["other"]["gameStartTime"], "12");
        }

        #[test]
        fn originals_are_replaced_inside_other_strings_and_the_uri() {
            let mut r = Redactor::default();
            let (uri, data) = r.redact(
                "/lol-summoner/v1/summoners/12345678",
                json!({
                    "summonerId": 12_345_678,
                    "gameName": "Alice Smith",
                    "text": "chat from ALICE smith (id 12345678, not 912345678)",
                    "list": ["alice smith"],
                }),
            );
            assert_eq!(uri, "/lol-summoner/v1/summoners/1001");
            assert_eq!(data["text"], "chat from Player1 (id 1001, not 912345678)");
            assert_eq!(data["list"][0], "Player1");
        }

        #[test]
        fn placeholders_are_not_rewritten_by_short_originals() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({"a": {"gameName": "Pla"}, "b": {"gameName": "Bob"}, "t": "Pla and Bob"}),
            );
            assert_eq!(out["a"]["gameName"], "Player1");
            assert_eq!(out["b"]["gameName"], "Player2");
            assert_eq!(out["t"], "Player1 and Player2");
        }

        #[test]
        fn short_originals_stay_where_they_are() {
            let mut r = Redactor::default();
            let out = redact(&mut r, json!({"gameName": "Jo", "text": "Jo and Jonas"}));
            assert_eq!(out["gameName"], "Player1");
            assert_eq!(out["text"], "Jo and Jonas");
        }

        #[test]
        fn learn_identity_seeds_the_mapping() {
            let mut r = Redactor::default();
            let found = r.learn_identity(&json!({
                "gameName": "Me Myself", "tagLine": "EUW", "puuid": "p-me",
                "summonerId": 12_345_678, "accountId": 87_654_321, "displayName": "Me Myself",
                "internalName": "memyself", "xpUntilNextLevel": 100,
                "lastSeenOnlineTimestamp": 1_600_000_000_000_i64,
            }));
            assert_eq!(found, 7);
            let (uri, out) = r.redact(
                "/lol-summoner/v1/summoners/87654321",
                json!({
                    "gameName": "Someone Else",
                    "friend": {"gameName": "me myself", "summonerId": 12_345_678},
                    "timer": {"internalNowInEpochMs": 1_765_000_000_000_i64},
                }),
            );
            // Seeding walks the reply in key order: the account id comes
            // first, then the names (`internalName` differs from the rest),
            // then the summoner id.
            assert_eq!(uri, "/lol-summoner/v1/summoners/1001");
            assert_eq!(out["gameName"], "Player3");
            assert_eq!(out["friend"]["gameName"], "Player1");
            assert_eq!(out["friend"]["summonerId"], 1002);
            // The seed's old timestamp didn't decide the time origin.
            assert_eq!(out["timer"]["internalNowInEpochMs"], 1_700_000_000_000_i64);
        }

        #[test]
        fn safety_check_catches_a_planted_value() {
            let mut r = Redactor::default();
            r.learn_identity(&json!({
                "gameName": "Me Myself", "tagLine": "EUW", "puuid": "p-me-1",
                "summonerId": 12_345_678,
            }));
            let clean = redact(&mut r, json!({"gameName": "Me Myself", "tagLine": "EUW"}));
            assert_eq!(r.leak_in_text(&clean.to_string()), None);

            // A name in a field the key rules don't know about is replaced by
            // the final pass; one inside a number or a key is not, and must
            // be caught.
            assert_eq!(r.leak_in_text(r#"{"x": 12345678}"#), Some("summonerId"));
            assert_eq!(r.leak_in_text(r#"{"x": "A p-ME-1 B"}"#), Some("puuid"));
            assert_eq!(r.leak_in_text(r#"{"me myself": 1}"#), Some("gameName"));
            assert_eq!(r.leak_in_text(r#"{"x": "xeuwx"}"#), Some("tagLine"));
            // Digits inside a longer number are another number.
            assert_eq!(r.leak_in_text(r#"{"x": 912345678}"#), None);
            assert_eq!(r.leak_in_text(r#"{"x": 123456789}"#), None);
        }

        #[test]
        fn riot_ids_split_into_the_same_stand_ins() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "riotId": "Alice#EUW1",
                    "riotIdGameName": "Alice",
                    "riotIdTagLine": "EUW1",
                    "summonerName": "Alice#EUW1",
                    "other": [{"summonerName": "Bob#"}, {"summonerName": "#NA1"}],
                    "text": "Alice (EUW1)",
                }),
            );
            assert_eq!(out["riotIdGameName"], "Player2");
            assert_eq!(out["riotIdTagLine"], "TAG2");
            assert_eq!(out["riotId"], "Player2#TAG2");
            assert_eq!(out["summonerName"], "Player2#TAG2");
            // `other` is walked first. Empty parts stay empty.
            assert_eq!(out["other"][0]["summonerName"], "Player1#");
            assert_eq!(out["other"][1]["summonerName"], "#TAG1");
            assert_eq!(out["text"], "Player2 (TAG2)");
        }

        #[test]
        fn a_learnt_riot_id_forbids_both_parts() {
            let mut r = Redactor::default();
            assert_eq!(r.learn_identity(&json!({"riotId": "Me Myself#EUW1"})), 2);
            assert_eq!(r.leak_in_text("x me myself x"), Some("riotId"));
            assert_eq!(r.leak_in_text("x euw1 x"), Some("riotId"));
        }

        #[test]
        fn game_words_survive_players_who_use_them() {
            let mut r = Redactor::default();
            let row = |name: &str, tag: &str, position: &str, team: &str| {
                json!({
                    "riotId": format!("{name}#{tag}"),
                    "riotIdGameName": name,
                    "riotIdTagLine": tag,
                    "position": position,
                    "team": team,
                    "championName": "Ahri",
                    "items": [{
                        "displayName": "Boots",
                        "rawDisplayName": "Item_1001_Name",
                        "rawDescription": "GeneratedTip_Item_1001_Description",
                    }],
                })
            };
            let out = redact(
                &mut r,
                json!([
                    row("Alice", "TOP", "TOP", "ORDER"),
                    row("Bob", "CHAOS", "JUNGLE", "CHAOS"),
                    row("Boots", "Item", "BOTTOM", "ORDER"),
                ]),
            );
            assert_eq!(out[0]["riotId"], "Player1#TAG1");
            assert_eq!(out[1]["riotId"], "Player2#TAG2");
            assert_eq!(out[2]["riotId"], "Player3#TAG3");
            assert_eq!(out[0]["position"], "TOP");
            assert_eq!(out[1]["team"], "CHAOS");
            for player in out.as_array().unwrap() {
                let item = &player["items"][0];
                assert_eq!(item["displayName"], "Boots");
                assert_eq!(item["rawDisplayName"], "Item_1001_Name");
                assert_eq!(item["rawDescription"], "GeneratedTip_Item_1001_Description");
            }
        }

        #[test]
        fn game_data_is_only_what_it_looks_like() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({
                    "a": {"displayName": "Alice"},
                    "b": {"gameName": "Bob", "team": "Bob", "position": "top"},
                }),
            );
            // No `rawDisplayName` next to it: a player's name.
            assert_eq!(out["a"]["displayName"], "Player1");
            // Not one of the constants: replaced like any other text.
            assert_eq!(out["b"]["team"], "Player2");
        }

        fn streamer_row(name: &str, tag: &str, champion: &str, key: &str) -> Value {
            json!({
                "championName": champion,
                "rawChampionName": format!("game_character_displayname_{key}"),
                "riotId": format!("{name}#{tag}"),
                "riotIdGameName": name,
                "riotIdTagLine": tag,
                "summonerName": format!("{name}#{tag}"),
            })
        }

        #[test]
        fn a_champion_name_in_its_own_row_is_kept() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!([
                    streamer_row(" wUKONG ", "AAA", "Wukong", "MonkeyKing"),
                    streamer_row("MonkeyKing", "BBB", "Wukong", "MonkeyKing"),
                    streamer_row("Alice", "CCC", "Wukong", "MonkeyKing"),
                    streamer_row("Bob", "DDD", "Wukong", "MonkeyKing"),
                ]),
            );
            assert_eq!(out[0]["riotIdGameName"], " wUKONG ");
            assert_eq!(out[0]["riotId"], " wUKONG #TAG1");
            assert_eq!(out[0]["riotIdTagLine"], "TAG1");
            assert_eq!(out[1]["summonerName"], "MonkeyKing#TAG2");
            // Two players on the same champion, both with their own name.
            assert_eq!(out[2]["riotId"], "Player1#TAG3");
            assert_eq!(out[3]["riotId"], "Player2#TAG4");
            for player in out.as_array().unwrap() {
                assert_eq!(player["championName"], "Wukong");
            }
        }

        /// The shape a game with hidden names really sends: the real Riot ID
        /// next to the champion's name.
        #[test]
        fn a_real_name_beside_a_shown_champion_is_replaced() {
            let mut r = Redactor::default();
            let mut row = streamer_row("Alice", "AAA", "Wukong", "MonkeyKing");
            row["summonerName"] = json!("Wukong");
            let out = redact(&mut r, json!([row]));
            assert_eq!(out[0]["riotId"], "Player1#TAG1");
            assert_eq!(out[0]["riotIdGameName"], "Player1");
            assert_eq!(out[0]["riotIdTagLine"], "TAG1");
            assert_eq!(out[0]["summonerName"], "Wukong");
        }

        #[test]
        fn a_champion_name_in_another_row_is_a_player() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!([
                    streamer_row("Ahri", "AAA", "Ahri", "Ahri"),
                    streamer_row("Ahri", "BBB", "Garen", "Garen"),
                ]),
            );
            assert_eq!(out[0]["riotIdGameName"], "Ahri");
            assert_eq!(out[1]["riotIdGameName"], "Player1");
            assert_eq!(out[0]["championName"], "Ahri");
            assert_eq!(out[0]["rawChampionName"], "game_character_displayname_Ahri");
        }

        #[test]
        fn the_active_player_name_is_a_name() {
            let mut r = Redactor::default();
            let ask = |r: &mut Redactor, name: Value| r.redact(ACTIVE_PLAYER_NAME_PATH, name).1;
            redact(
                &mut r,
                json!([streamer_row("Alice", "AAA", "Wukong", "MonkeyKing")]),
            );
            assert_eq!(ask(&mut r, json!("Alice#AAA")), "Player1#TAG1");
            assert_eq!(ask(&mut r, json!("Bob")), "Player2");
            assert_eq!(ask(&mut r, json!("Wukong")), "Wukong");
            assert_eq!(ask(&mut r, json!("monkeyking#AAA")), "monkeyking#TAG1");
            // A champion no row of this recording has.
            assert_eq!(ask(&mut r, json!("Garen")), "Player3");
            assert_eq!(ask(&mut r, json!("")), "");
            assert_eq!(ask(&mut r, json!({"name": "Alice"})), Value::Null);
        }

        fn frame(data: Value) -> Value {
            json!([8, "OnJsonApiEvent_x", {"uri": "/x", "eventType": "Update", "data": data}])
        }

        #[test]
        fn safety_check_skips_game_data() {
            let mut r = Redactor::default();
            r.learn_identity(&json!({"gameName": "Boots", "tagLine": "TOP"}));
            let out = redact(
                &mut r,
                json!({
                    "riotId": "Boots#TOP",
                    "position": "TOP",
                    "items": [{"displayName": "Boots", "rawDisplayName": "Item_1001_Name"}],
                }),
            );
            assert_eq!(out["riotId"], "Player1#TAG1");
            assert_eq!(r.leak(&frame(out)), None);
            // Anywhere else they still count.
            assert_eq!(r.leak(&frame(json!({"x": "top"}))), Some("tagLine"));
            assert_eq!(r.leak(&frame(json!({"Boots": 1}))), Some("gameName"));
            assert_eq!(r.leak(&frame(json!({"position": "Top"}))), Some("tagLine"));
        }

        #[test]
        fn the_player_lists_own_field_names_are_no_leak() {
            let list = |data: Value| json!([8, "x", {"uri": PLAYER_LIST_PATH, "eventType": "Update", "data": data}]);
            let mut r = Redactor::default();
            r.learn_identity(&json!({"gameName": "Slot", "tagLine": "BOT"}));
            let row = json!({"isBot": false, "items": [{"slot": 0}]});
            assert_eq!(r.leak(&list(json!([row.clone()]))), None);
            // Only there, only those names, and never their values.
            assert_eq!(r.leak(&frame(json!([row]))), Some("gameName"));
            assert_eq!(r.leak(&list(json!([{"slots": 0}]))), Some("gameName"));
            assert_eq!(r.leak(&list(json!([{"items": "my bot"}]))), Some("tagLine"));
        }

        #[test]
        fn champ_select_positions_survive_a_player_tagged_like_one() {
            let mut r = Redactor::default();
            let out = redact(
                &mut r,
                json!({"myTeam": [
                    {"gameName": "Alice", "tagLine": "TOP", "assignedPosition": "bottom"},
                    {"gameName": "Bob", "tagLine": "EUW1", "assignedPosition": "top"},
                ], "selectedPosition": "TOP", "note": "top"}),
            );
            assert_eq!(out["myTeam"][1]["assignedPosition"], "top");
            assert_eq!(out["selectedPosition"], "TOP");
            // Anywhere else it is still a tag.
            assert_eq!(out["note"], "TAG1");
        }

        #[test]
        fn safety_check_refuses_an_own_name_kept_as_a_champion() {
            let mut r = Redactor::default();
            r.learn_identity(&json!({"gameName": "Ahri", "tagLine": "EUW"}));
            let out = redact(&mut r, json!([streamer_row("Ahri", "EUW", "Ahri", "Ahri")]));
            assert_eq!(out[0]["riotIdGameName"], "Ahri");
            assert!(r.leak(&frame(out)).is_some());
        }

        #[test]
        fn safety_check_ignores_placeholders_and_short_values() {
            let mut r = Redactor::default();
            r.learn_identity(&json!({
                "gameName": "Player", "tagLine": "42", "puuid": "p-me-1",
                "summonerId": 1234, "accountId": 12_345_678,
            }));
            let out = redact(
                &mut r,
                json!({"gameName": "Player", "other": {"gameName": "x"}, "n": 1234, "t": 42}),
            );
            assert_eq!(r.leak_in_text(&out.to_string()), None);
            // The 2-character tag and the 4-digit id were never searched for.
            assert_eq!(r.leak_in_text(r#"{"a": 1234, "b": "42"}"#), None);
            assert_eq!(r.leak_in_text(r#"{"a": 12345678}"#), Some("accountId"));
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn args(args: &[&str]) -> Result<Option<Args>, String> {
        Args::parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn parses_arguments() {
        let parsed = args(&["out.jsonl"]).unwrap().unwrap();
        assert_eq!(parsed.path, PathBuf::from("out.jsonl"));
        assert!(!parsed.force);
        let parsed = args(&["--force", "out.jsonl"]).unwrap().unwrap();
        assert!(parsed.force);
        assert!(args(&["--help"]).unwrap().is_none());
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(args(&[]).is_err());
        assert!(args(&["--force"]).is_err());
        assert!(args(&["a.jsonl", "b.jsonl"]).is_err());
        assert!(args(&["--frobnicate", "a.jsonl"]).is_err());
    }

    #[test]
    fn refuses_to_overwrite_without_force() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.jsonl");
        drop(open_output(&path, false).unwrap());
        let err = open_output(&path, false).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert!(err.to_string().contains("--force"));
        drop(open_output(&path, true).unwrap());
    }

    #[test]
    fn event_names_follow_the_client_convention() {
        for (uri, name) in [
            (GAMEFLOW_PHASE_PATH, GAMEFLOW_PHASE),
            (champ_select::SESSION_PATH, CHAMP_SELECT_SESSION),
            (GAMEFLOW_SESSION_PATH, GAMEFLOW_SESSION),
        ] {
            assert_eq!(event_name(uri), name);
            assert_eq!(format!("OnJsonApiEvent{}", uri.replace('/', "_")), name);
        }
        assert_eq!(
            event_name("/lol-lobby/v2/lobby"),
            "OnJsonApiEvent_lol-lobby_v2_lobby"
        );
    }

    fn recorder_in(dir: &Path) -> (Recorder, PathBuf) {
        let path = dir.join("out.jsonl");
        (Recorder::new(open_output(&path, false).unwrap()), path)
    }

    fn lines(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn writes_redacted_frames_and_skips_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, path) = recorder_in(dir.path());
        recorder
            .redactor
            .learn_identity(&json!({"gameName": "Me Myself", "puuid": "p-me-1"}));

        let session = json!({"myTeam": [{"gameName": "Me Myself", "puuid": "p-me-1"}]});
        recorder
            .record(champ_select::SESSION_PATH, "Update", session.clone())
            .unwrap();
        recorder
            .record(champ_select::SESSION_PATH, "Update", session)
            .unwrap();
        recorder
            .record(GAMEFLOW_PHASE_PATH, "Update", json!("ChampSelect"))
            .unwrap();
        // A different event type is a different frame.
        recorder
            .record(champ_select::SESSION_PATH, "Delete", Value::Null)
            .unwrap();

        assert_eq!(recorder.frames, 3);
        let lines = lines(&path);
        assert_eq!(lines.len(), 3);
        let frame: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(frame[0], 8);
        assert_eq!(frame[1], CHAMP_SELECT_SESSION);
        assert_eq!(frame[2]["uri"], champ_select::SESSION_PATH);
        assert_eq!(frame[2]["eventType"], "Update");
        assert_eq!(frame[2]["data"]["myTeam"][0]["gameName"], "Player1");
        assert_eq!(frame[2]["data"]["myTeam"][0]["puuid"], "puuid-1");
        assert!(!lines.iter().any(|l| l.contains("Me Myself")));
    }

    fn rows(level: u64) -> Vec<Value> {
        vec![json!({"championName": "Ahri", "level": level})]
    }

    fn after(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    #[test]
    fn polls_only_during_a_game() {
        let start = Instant::now();
        let mut clock = GameClock::default();
        assert_eq!(clock.next_poll(), None);
        assert_eq!(clock.phase("ChampSelect", start), None);
        assert_eq!(clock.next_poll(), None);
        clock.phase("InProgress", start);
        assert_eq!(clock.next_poll(), Some(start));
        clock.polled(after(start, 1));
        assert_eq!(clock.next_poll(), Some(after(start, 6)));
        // The same phase again, as after a reconnect, changes nothing.
        clock.phase("InProgress", after(start, 2));
        assert_eq!(clock.next_poll(), Some(after(start, 6)));
        clock.phase("WaitingForStats", after(start, 3));
        assert_eq!(clock.next_poll(), None);
    }

    #[test]
    fn a_player_lists_debug_shows_no_names() {
        let rows = vec![json!({"riotId": "Alice#EUW", "summonerName": "Alice#EUW"})];
        for list in [
            PlayerList::Complete(rows.clone()),
            PlayerList::Trimmed(rows),
        ] {
            let text = format!("{list:?}");
            assert!(!text.contains("Alice") && !text.contains("EUW"), "{text}");
            assert!(text.contains('1'), "{text}");
        }
    }

    #[test]
    fn writes_the_first_list_then_one_every_four_minutes() {
        let start = Instant::now();
        let mut clock = GameClock::default();
        assert_eq!(clock.list(rows(1), start), None);
        clock.phase("InProgress", start);
        assert!(!clock.wants_name(), "no list yet");
        assert_eq!(
            clock.list(rows(1), after(start, 30)),
            Some(PlayerList::Complete(rows(1)))
        );
        // Until there is an answer, with one message about it.
        assert!(clock.wants_name());
        assert!(clock.tell_name_problem() && !clock.tell_name_problem());
        assert!(clock.wants_name());
        clock.name_known();
        assert!(!clock.wants_name());
        assert_eq!(clock.list(rows(2), after(start, 269)), None);
        assert_eq!(
            clock.list(rows(3), after(start, 270)),
            Some(PlayerList::Trimmed(rows(3)))
        );
        // Nothing is held after a list was written.
        assert_eq!(clock.phase("EndOfGame", after(start, 271)), None);

        // The next game starts afresh, and ends with what it held.
        clock.phase("InProgress", after(start, 600));
        assert_eq!(
            clock.list(rows(1), after(start, 601)),
            Some(PlayerList::Complete(rows(1)))
        );
        assert!(clock.wants_name());
        assert_eq!(clock.list(rows(4), after(start, 606)), None);
        assert_eq!(clock.list(rows(5), after(start, 611)), None);
        assert_eq!(clock.phase("Reconnect", after(start, 612)), Some(rows(5)));
    }

    #[test]
    fn reports_an_answer_when_its_kind_changes() {
        let start = Instant::now();
        let mut clock = GameClock::default();
        clock.phase("InProgress", start);
        let secs = |d: Duration| d.as_secs();
        let mut ask = |answer, at| clock.answered(answer, after(start, at)).map(secs);
        assert_eq!(ask(Answer::NoConnection, 0), Some(0));
        assert_eq!(ask(Answer::NoConnection, 5), None);
        assert_eq!(ask(Answer::Status(404), 10), Some(10));
        assert_eq!(ask(Answer::Empty, 15), Some(15));
        assert_eq!(ask(Answer::Players(10), 20), Some(20));
        assert_eq!(ask(Answer::Players(10), 25), None);
        assert_eq!(ask(Answer::Players(9), 30), Some(30));
        assert!(clock.explain_certificate());
        assert!(!clock.explain_certificate());
    }

    #[test]
    fn an_answer_says_nothing_of_the_reply() {
        assert_eq!(Answer::of(&Ok(json!([1, 2]))), Answer::Players(2));
        assert_eq!(Answer::of(&Ok(json!([]))), Answer::Empty);
        assert_eq!(Answer::of(&Ok(Value::Null)), Answer::Empty);
        assert_eq!(Answer::of(&Ok(json!({"a": 1}))), Answer::Unreadable);
        // A serde message can quote the reply.
        let error = serde_json::from_str::<u64>(r#""Alice""#).unwrap_err();
        let answer = Answer::of(&Err(Error::from(error)));
        assert_eq!(answer.to_string(), "unreadable reply");
    }

    #[test]
    fn trimmed_lists_keep_what_the_score_needs() {
        let out = trimmed(vec![json!({
            "championName": "Ahri", "level": 3, "runes": {}, "summonerSpells": {},
            "skinID": 1, "skinName": "x", "rawSkinName": "y",
            "items": [{
                "count": 1, "displayName": "Boots", "rawDisplayName": "Item_1001_Name",
                "rawDescription": "z", "itemID": 1001, "slot": 0, "price": 300,
            }],
        })]);
        assert_eq!(
            out,
            json!([{
                "championName": "Ahri", "level": 3,
                "items": [{
                    "count": 1, "displayName": "Boots",
                    "rawDisplayName": "Item_1001_Name", "itemID": 1001, "slot": 0,
                }],
            }])
        );
    }

    /// The fixture's players, renamed to look like real ones.
    const REAL_LOOKING: [(&str, &str); 8] = [
        ("Me Myself", "TOP"),
        ("Alice", "EUW1"),
        ("Bob The Brave", "CHAOS"),
        ("Carol", "1234"),
        ("Dave", "Dave"),
        ("Erin", "NA1"),
        ("Frank", "JUNGLE"),
        ("Boots", "Item"),
    ];

    fn real_looking_rows() -> Vec<Value> {
        let fixture = include_str!("../tests/fixtures/live_player_list.json");
        let mut rows: Vec<Value> = serde_json::from_str(fixture).unwrap();
        let people = rows.iter_mut().filter(|row| {
            row["riotId"]
                .as_str()
                .is_some_and(|id| id.starts_with("Player"))
        });
        let mut renamed = 0;
        for (row, (name, tag)) in people.zip(REAL_LOOKING) {
            // A hidden player keeps the champion's name here.
            if row["summonerName"] == row["riotId"] {
                row["summonerName"] = json!(format!("{name}#{tag}"));
            }
            row["riotId"] = json!(format!("{name}#{tag}"));
            row["riotIdGameName"] = json!(name);
            row["riotIdTagLine"] = json!(tag);
            renamed += 1;
        }
        assert_eq!(renamed, 8, "the fixture changed");
        rows
    }

    /// The names and tags of [`real_looking_rows`] must be gone from every
    /// place a name can be. Words the game itself uses may stay elsewhere.
    fn assert_no_real_names(line: &str) {
        let frame: Value = serde_json::from_str(line).unwrap();
        for row in frame[2]["data"].as_array().unwrap() {
            for (name, tag) in REAL_LOOKING {
                for key in ["riotId", "summonerName", "riotIdGameName", "riotIdTagLine"] {
                    let value = row[key].as_str().unwrap();
                    assert!(!value.contains(name), "{key}");
                    assert!(!value.contains(tag), "{key}");
                }
            }
        }
        for text in [
            "Me Myself",
            "Alice",
            "Bob The Brave",
            "Carol",
            "Dave",
            "Erin",
            "Frank",
        ] {
            assert!(!line.contains(text), "{text}");
        }
        for tag in ["EUW1", "1234", "NA1"] {
            assert!(!line.contains(tag), "{tag}");
        }
    }

    #[test]
    fn a_whole_player_list_is_written_without_identities() {
        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, path) = recorder_in(dir.path());
        recorder
            .redactor
            .learn_identity(&json!({"gameName": "Me Myself", "tagLine": "TOP", "puuid": "p-me-1"}));
        let start = Instant::now();
        recorder
            .record(GAMEFLOW_PHASE_PATH, "Update", json!("InProgress"))
            .unwrap();
        recorder.player_list(real_looking_rows(), start).unwrap();
        recorder
            .record(ACTIVE_PLAYER_NAME_PATH, "Update", json!("Me Myself#TOP"))
            .unwrap();
        let mut later = real_looking_rows();
        later[0]["level"] = json!(18);
        recorder.player_list(later, after(start, 10)).unwrap();
        assert_eq!(recorder.frames, 3, "the second list is held");
        recorder
            .record(GAMEFLOW_PHASE_PATH, "Update", json!("WaitingForStats"))
            .unwrap();

        let lines = lines(&path);
        let frames: Vec<Value> = lines
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let uris: Vec<&str> = frames
            .iter()
            .map(|f| f[2]["uri"].as_str().unwrap())
            .collect();
        assert_eq!(
            uris,
            [
                GAMEFLOW_PHASE_PATH,
                PLAYER_LIST_PATH,
                ACTIVE_PLAYER_NAME_PATH,
                PLAYER_LIST_PATH,
                GAMEFLOW_PHASE_PATH,
            ]
        );
        assert_no_real_names(&lines[1]);
        assert_no_real_names(&lines[3]);

        // The signed-in player is one stand-in everywhere.
        let first = &frames[1][2]["data"];
        assert_eq!(first[0]["riotId"], "Player1#TAG1");
        assert_eq!(first[0]["summonerName"], "Player1#TAG1");
        assert_eq!(frames[2][2]["data"], "Player1#TAG1");
        // Game data is untouched, whatever the players are called.
        assert_eq!(first[0]["position"], "TOP");
        assert_eq!(first[0]["team"], "ORDER");
        assert_eq!(first[0]["items"][0]["displayName"], "Doran's Blade");
        // The hidden player: the champion's name stays, the real one is gone.
        assert_eq!(first[9]["summonerName"], "Lux");
        let hidden = first[9]["riotId"].as_str().unwrap();
        assert!(hidden.starts_with("Player") && hidden.ends_with("#TAG8"));
        // The last list is trimmed and holds the latest state.
        let last = &frames[3][2]["data"];
        assert_eq!(last[0]["level"], 18);
        assert!(last[0].get("runes").is_none());
        assert_eq!(last[0]["items"][0]["displayName"], "Doran's Blade");
    }

    #[tokio::test]
    async fn polls_the_game_and_asks_the_name_once() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(PLAYER_LIST_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(real_looking_rows()))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(ACTIVE_PLAYER_NAME_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json("Me Myself#TOP"))
            .expect(1)
            .mount(&server)
            .await;
        let live = LiveClient::with_base_url(server.uri()).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, file) = recorder_in(dir.path());
        recorder
            .redactor
            .learn_identity(&json!({"gameName": "Me Myself", "tagLine": "TOP"}));
        recorder
            .record(GAMEFLOW_PHASE_PATH, "Update", json!("InProgress"))
            .unwrap();
        // Nothing to poll for until the signed-in player is known.
        assert_eq!(recorder.next_poll(), None);
        recorder.identified_for = Some(Credentials {
            pid: 1,
            port: 1,
            password: "x".into(),
            protocol: "http".into(),
        });
        assert!(recorder.next_poll().is_some());

        let before = Instant::now();
        recorder.poll_game(&live).await.unwrap();
        recorder.poll_game(&live).await.unwrap();

        assert!(recorder.next_poll().unwrap() >= before + POLL_EVERY);
        let lines = lines(&file);
        assert_eq!(lines.len(), 3, "phase, list, name");
        assert_no_real_names(&lines[1]);
        assert!(!lines[2].contains("Me Myself"));
    }

    /// Names and tags that are also parts of the game's own words.
    const WORDLIKE: [(&str, &str); 3] = [("Vis", "Pro"), ("Ram", "lol"), ("Pic", "Game")];

    /// What the client says in its own words. None of it may change.
    fn game_words() -> Value {
        json!({
            "phase": "InProgress",
            "nameVisibilityType": "VISIBLE",
            "gameMode": "ARAM",
            "type": "pick",
            "iconPath": "/lol-game-data/assets/v1/profile-icons/1.jpg",
        })
    }

    fn assert_game_words_survive(own: Option<(&str, &str)>) {
        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, path) = recorder_in(dir.path());
        if let Some((name, tag)) = own {
            recorder
                .redactor
                .learn_identity(&json!({"gameName": name, "tagLine": tag}));
        }
        let players: Vec<Value> = WORDLIKE
            .iter()
            .map(|(name, tag)| json!({"gameName": name, "tagLine": tag}))
            .collect();
        recorder
            .record("/players", "Update", Value::Array(players))
            .unwrap();
        recorder
            .record(GAMEFLOW_PHASE_PATH, "Update", json!("InProgress"))
            .unwrap();
        recorder.record("/words", "Update", game_words()).unwrap();
        recorder
            .record("/chat", "Update", json!({"body": "gg Vis, Pro play"}))
            .unwrap();

        let data: Vec<Value> = lines(&path)
            .iter()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()[2]["data"].clone())
            .collect();
        assert_eq!(data[1], "InProgress");
        assert_eq!(data[2], game_words());
        // A real name in free text still goes.
        let chat = data[3]["body"].as_str().unwrap();
        assert!(!chat.contains("Vis") && !chat.contains("Pro"), "{chat}");
    }

    #[test]
    fn names_of_others_leave_game_words_alone() {
        assert_game_words_survive(None);
    }

    #[test]
    fn game_words_holding_the_own_name_are_no_leak() {
        // Words of the values only: a name inside a field name is another matter.
        for own in [("Prog", "SIBL"), ("ARAM", "pick"), ("Progress", "lol")] {
            assert_game_words_survive(Some(own));
        }
    }

    /// The first snapshot is written while connecting, so the signed-in player
    /// has to be known before it.
    #[tokio::test]
    async fn identifies_before_the_first_snapshot() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        for (at, body) in [
            (
                CURRENT_SUMMONER_PATH,
                json!({"gameName": "Me Myself", "tagLine": "EUW9"}),
            ),
            (GAMEFLOW_PHASE_PATH, json!("InProgress")),
            // A field no rule knows: only knowing the name removes it.
            (GAMEFLOW_SESSION_PATH, json!({"somethingNew": "Me Myself"})),
        ] {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        let lockfile = format!("LeagueClient:1:{}:pw:http", server.address().port());
        let client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, file) = recorder_in(dir.path());
        recorder
            .handle(ConnectionEvent::Connected(client))
            .await
            .unwrap();

        assert!(recorder.next_poll().is_some());
        let lines = lines(&file);
        assert_eq!(lines.len(), 2, "phase and session");
        assert!(!lines.iter().any(|line| line.contains("Me Myself")));
        assert!(lines[1].contains("Player1"));
    }

    /// Ids alone leave the safety check without the name it has to look for.
    #[tokio::test]
    async fn waits_for_the_name_and_the_tag() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        // Each partial reply once, in this order, then the whole one.
        for body in [
            json!({"accountId": 12_345_678}),
            json!({"accountId": 12_345_678, "gameName": "Me Myself", "tagLine": ""}),
            json!({"accountId": 12_345_678, "gameName": "", "tagLine": "EUW9"}),
        ] {
            Mock::given(method("GET"))
                .and(path(CURRENT_SUMMONER_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path(CURRENT_SUMMONER_PATH))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"gameName": "Me Myself", "tagLine": "EUW9"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let lockfile = format!("LeagueClient:1:{}:pw:http", server.address().port());
        let client = LcuClient::new(Credentials::parse(&lockfile).unwrap()).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, _) = recorder_in(dir.path());
        recorder.identify(&client).await;

        assert_eq!(server.received_requests().await.unwrap().len(), 4);
        let frame = json!([8, "x", {"uri": "/x", "data": "euw9"}]);
        assert_eq!(recorder.redactor.leak(&frame), Some("tagLine"));
    }

    /// The fields with the game's words are not searched, so a value that is
    /// the own name must stop the recording all the same.
    #[test]
    fn the_own_name_as_a_whole_game_word_is_a_leak() {
        for (uri, data) in [
            ("/x", json!({"phase": "Me Myself"})),
            ("/x", json!({"a": [{"type": "me myself"}]})),
            ("/x", json!({"gameMode": "EUW9"})),
            (GAMEFLOW_PHASE_PATH, json!("Me Myself")),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (mut recorder, path) = recorder_in(dir.path());
            recorder
                .redactor
                .learn_identity(&json!({"gameName": "Me Myself", "tagLine": "EUW9"}));
            let result = recorder.record(uri, "Update", data.clone());
            assert!(
                matches!(result, Err(Failure::Leak(_))),
                "{data}: {result:?}"
            );
            assert!(lines(&path).is_empty());
        }
    }

    #[test]
    fn only_a_path_to_the_game_data_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, path) = recorder_in(dir.path());
        recorder
            .redactor
            .learn_identity(&json!({"gameName": "Me Myself"}));
        recorder
            .record(
                "/x",
                "Update",
                json!({"text": "Me Myself sent lol-game-data/"}),
            )
            .unwrap();
        assert!(!lines(&path)[0].contains("Me Myself"));
    }

    #[test]
    fn a_leak_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let (mut recorder, path) = recorder_in(dir.path());
        recorder
            .redactor
            .learn_identity(&json!({"summonerId": 12_345_678}));

        // The id is used as an object key, which no redaction rule rewrites.
        let result = recorder.record("/x", "Update", json!({"12345678": {"ready": true}}));
        assert!(
            matches!(result, Err(Failure::Leak("summonerId"))),
            "{result:?}"
        );
        assert_eq!(recorder.frames, 0);
        assert!(lines(&path).is_empty());
    }
}
