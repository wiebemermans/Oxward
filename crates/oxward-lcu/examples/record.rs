//! Records the League client's game phase and champ select events into a
//! `.jsonl` file, with every player identity removed, so a recording can be
//! committed to a public repository and replayed by `tests/replay.rs`.
//!
//! ```text
//! cargo run -p oxward-lcu --example record -- crates/oxward-lcu/tests/fixtures/my-game.jsonl
//! ```
//!
//! Start it, play (or just queue up and back out of champ select), then stop
//! it with Ctrl+C. It only reads: it never sends anything to the client except
//! `GET` requests and event subscriptions.
//!
//! Each line is one frame in the shape the client sends:
//! `[8, "<event name>", {"uri": ..., "eventType": ..., "data": ...}]`. Besides
//! the live events, a snapshot of the current state is written whenever the
//! recorder connects, because the client only reports changes.
//!
//! Privacy is the point of this tool. Before a frame is written, the
//! [`redact`] module replaces names, Riot IDs, PUUIDs, account ids, game ids,
//! chat credentials and timestamps. As a last line of defence, the signed-in
//! player's own identity is looked up first, and a frame that still contains
//! any of it is refused: the recorder stops with an error instead of writing
//! it. Players the game hides stay empty, as the client sends them.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use oxward_lcu::connection::{self, ConnectionEvent, Options};
use oxward_lcu::events::{CHAMP_SELECT_SESSION, GAMEFLOW_PHASE, GAMEFLOW_SESSION};
use oxward_lcu::{Credentials, Error, LcuClient, champ_select};
use serde_json::{Value, json};

const USAGE: &str = "\
Records the League client's game phase and champ select events, with all
player identities removed, into a .jsonl file.

Usage: cargo run -p oxward-lcu --example record -- <output.jsonl> [--force]

  <output.jsonl>  where to write the recording (it must not exist yet)
  --force         overwrite the output file if it exists

Stop the recording with Ctrl+C.";

const GAMEFLOW_PHASE_PATH: &str = "/lol-gameflow/v1/gameflow-phase";
const GAMEFLOW_SESSION_PATH: &str = "/lol-gameflow/v1/session";
const CURRENT_SUMMONER_PATH: &str = "/lol-summoner/v1/current-summoner";
/// The current state, written as frames whenever the recorder connects.
const SNAPSHOT_PATHS: [&str; 3] = [
    GAMEFLOW_PHASE_PATH,
    GAMEFLOW_SESSION_PATH,
    champ_select::SESSION_PATH,
];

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

struct Recorder {
    file: File,
    redactor: redact::Redactor,
    /// The last line written for each (redacted) uri, to skip repeats.
    last: HashMap<String, String>,
    frames: usize,
    /// The client whose signed-in player the redactor knows about.
    identified_for: Option<Credentials>,
}

impl Recorder {
    fn new(file: File) -> Self {
        Self {
            file,
            redactor: redact::Redactor::default(),
            last: HashMap::new(),
            frames: 0,
            identified_for: None,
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
                Ok(summoner) if self.redactor.learn_identity(&summoner) > 0 => {
                    self.identified_for = Some(client.credentials().clone());
                    return;
                }
                Ok(_) => "the reply held no player identity".to_owned(),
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

    /// Redacts one frame and appends it to the file, unless it repeats the
    /// previous frame for the same uri.
    fn record(&mut self, uri: &str, event_type: &str, data: Value) -> Result<(), Failure> {
        let (uri, data) = self.redactor.redact(uri, data);
        let frame = json!([
            WAMP_EVENT,
            event_name(&uri),
            { "uri": uri, "eventType": event_type, "data": data },
        ]);
        let mut line = frame.to_string();

        if let Some(kind) = self.redactor.leak(&line) {
            return Err(Failure::Leak(kind));
        }
        if self.last.get(&uri) == Some(&line) {
            return Ok(());
        }

        // One write per line, straight to the OS (`File` is unbuffered), so
        // stopping the recorder at any moment loses nothing.
        line.push('\n');
        self.file
            .write_all(line.as_bytes())
            .map_err(Failure::Write)?;
        line.pop();
        self.last.insert(uri.clone(), line);
        self.frames += 1;
        eprintln!("{event_type} {uri}");
        Ok(())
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
        let event = tokio::select! {
            _ = &mut ctrl_c => break Ok(()),
            event = events.recv() => event,
        };
        let Some(event) = event else {
            // The watcher only stops when we drop the receiver.
            break Ok(());
        };
        // Handling can wait on the client, so keep Ctrl+C responsive.
        let handled = tokio::select! {
            _ = &mut ctrl_c => break Ok(()),
            handled = recorder.handle(event) => handled,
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
    use std::collections::HashMap;

    use serde_json::{Number, Value};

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
    const TIME_SUFFIXES: [&str; 4] = ["EpochMs", "Timestamp", "timestamp", "TimeMs"];
    const GAME_ID_KEYS: [&str; 3] = ["gameId", "reconnectGameId", "platformGameId"];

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
    const IDENTITY_KEYS: [(&str, Kind); 15] = [
        ("gameName", Kind::Name),
        ("summonerName", Kind::Name),
        ("displayName", Kind::Name),
        ("internalName", Kind::Name),
        ("summonerInternalName", Kind::Name),
        ("riotIdGameName", Kind::Name),
        ("tagLine", Kind::Tag),
        ("riotIdTagline", Kind::Tag),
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
        first_time: Option<i64>,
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
                first_time: None,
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
                Value::Object(map) => map
                    .iter()
                    .map(|(key, child)| match identity_key(key, false) {
                        Some((kind, _)) => match child {
                            Value::String(text) => self.forbid(kind, text),
                            Value::Number(n) if !is_zero(n) => self.forbid(kind, &n.to_string()),
                            Value::Array(_) | Value::Object(_) => self.forbid_all(child),
                            _ => 0,
                        },
                        None => self.forbid_all(child),
                    })
                    .sum::<usize>(),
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
            self.walk(&mut data);
            let uri = self.finish_text(uri);
            self.finish(&mut data);
            (uri, data)
        }

        /// The safety check: the kind of field whose original value from the
        /// signed-in player is still in `line`, if any. Names match without
        /// regard to case, numbers only as whole numbers.
        pub fn leak(&self, line: &str) -> Option<&'static str> {
            let text = erase_placeholders(line).to_lowercase();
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
                    for (key, child) in map.iter_mut() {
                        if is_secret_key(key) {
                            scrub_secret(child);
                        } else if let Some((_, kind)) = identity_key(key, has_identity) {
                            self.identity(kind, child);
                        } else if GAME_ID_KEYS.contains(&key.as_str()) {
                            self.game_id(child);
                        } else if TIME_SUFFIXES.iter().any(|suffix| key.ends_with(suffix)) {
                            self.time(child);
                        } else {
                            self.walk(child);
                        }
                    }
                }
                _ => {}
            }
        }

        /// Empty strings, zero and null stay as they are: that is how hidden
        /// players arrive.
        fn identity(&mut self, kind: Kind, value: &mut Value) {
            match value {
                Value::String(text) if text.is_empty() => {}
                Value::String(text) => *text = mark(&self.text_placeholder(kind, text)),
                Value::Number(n) if !is_zero(n) => *value = self.number_placeholder(n),
                // A list of ids, such as `dodgeIds`: each one is an identity.
                Value::Array(items) => items.iter_mut().for_each(|item| self.identity(kind, item)),
                Value::Object(_) => self.walk(value),
                _ => {}
            }
        }

        fn text_placeholder(&mut self, kind: Kind, original: &str) -> String {
            let pool = match kind {
                Kind::Name => &mut self.names,
                Kind::Tag => &mut self.tags,
                Kind::Puuid => &mut self.puuids,
                // A numeric id sent as a string stays a number-like string.
                Kind::Id if is_digits(original) => &mut self.ids,
                Kind::Id => &mut self.id_words,
            };
            assign(pool, &mut self.replacements, original)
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

        /// Shifts epoch milliseconds so the recording starts at a fixed
        /// time, keeping the differences between timestamps.
        fn time(&mut self, value: &mut Value) {
            match value {
                Value::Number(n) => {
                    if let Some(millis) = n.as_i64().filter(|m| *m > MIN_EPOCH_MS) {
                        let first = *self.first_time.get_or_insert(millis);
                        *value = Value::from(millis - first + FIRST_FAKE_TIME);
                    }
                }
                Value::Array(_) | Value::Object(_) => self.walk(value),
                _ => {}
            }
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

        fn finish_text(&self, text: &str) -> String {
            let mut out = String::with_capacity(text.len());
            let mut at = 0;
            'scan: while at < text.len() {
                let rest = &text[at..];
                if let Some(inner) = rest.strip_prefix(MARK_OPEN) {
                    if let Some(end) = inner.find(MARK_CLOSE) {
                        out.push_str(&inner[..end]);
                        at += MARK_OPEN.len_utf8() + end + MARK_CLOSE.len_utf8();
                        continue;
                    }
                }
                for r in &self.replacements {
                    if matches_at(text, at, r) {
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

    /// Removes the stand-ins the redactor itself writes (`Player3`, `TAG1`,
    /// `puuid-2`, `id-1`, `redacted`), so a player called "Player" doesn't
    /// trip the safety check.
    fn erase_placeholders(line: &str) -> String {
        const PREFIXES: [&str; 5] = ["Player", "TAG", "puuid-", "id-", "redacted"];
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
            assert!(r.leak(&out.to_string()).is_none());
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
            assert_eq!(r.leak(&clean.to_string()), None);

            // A name in a field the key rules don't know about is replaced by
            // the final pass; one inside a number or a key is not, and must
            // be caught.
            assert_eq!(r.leak(r#"{"x": 12345678}"#), Some("summonerId"));
            assert_eq!(r.leak(r#"{"x": "A p-ME-1 B"}"#), Some("puuid"));
            assert_eq!(r.leak(r#"{"me myself": 1}"#), Some("gameName"));
            assert_eq!(r.leak(r#"{"x": "xeuwx"}"#), Some("tagLine"));
            // Digits inside a longer number are another number.
            assert_eq!(r.leak(r#"{"x": 912345678}"#), None);
            assert_eq!(r.leak(r#"{"x": 123456789}"#), None);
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
            assert_eq!(r.leak(&out.to_string()), None);
            // The 2-character tag and the 4-digit id were never searched for.
            assert_eq!(r.leak(r#"{"a": 1234, "b": "42"}"#), None);
            assert_eq!(r.leak(r#"{"a": 12345678}"#), Some("accountId"));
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
