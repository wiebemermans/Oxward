//! Command-line arguments, parsed by hand: a handful of flags don't need a
//! crate.

use std::path::PathBuf;

pub const USAGE: &str = "\
Usage: oxward [OPTIONS]

Follows the League client and shows champ select in a window.

Options:
      --minimized      Start hidden in the tray
      --terminal       Print to the terminal instead (debug builds: release
                       builds have no console)
      --replay <FILE>  Play a recording instead of following the client
      --speed <N>      Replay speed in events per second (default 1)
      --demo           Show made-up ranks, icons and prices in the replay
  -h, --help           Print this help";

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    /// The terminal view instead of the window.
    pub terminal: bool,
    /// Start the window hidden in the tray, whatever the setting says.
    pub minimized: bool,
    /// Play this recording instead of following the live client.
    pub replay: Option<PathBuf>,
    /// Replay pace in events per second; positive and finite.
    pub speed: f64,
    /// Made-up player data, icons and item prices. Replay only.
    pub demo: bool,
    /// Print the usage and quit.
    pub help: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            terminal: false,
            minimized: false,
            replay: None,
            speed: 1.0,
            demo: false,
            help: false,
        }
    }
}

/// Parses the arguments after the program name. The error is the message to
/// show, without the usage.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = args.into_iter();
    let mut parsed = Args::default();
    let mut speed_given = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(Args {
                    help: true,
                    ..Args::default()
                });
            }
            "--replay" => parsed.replay = Some(PathBuf::from(value(&arg, args.next())?)),
            "--speed" => {
                let text = value(&arg, args.next())?;
                parsed.speed = match text.parse::<f64>() {
                    Ok(speed) if speed.is_finite() && speed > 0.0 => speed,
                    _ => return Err(format!("--speed must be a positive number, not {text:?}")),
                };
                speed_given = true;
            }
            "--demo" => parsed.demo = true,
            "--terminal" => parsed.terminal = true,
            "--minimized" => parsed.minimized = true,
            other if other.starts_with('-') => return Err(format!("unknown option {other:?}")),
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    if parsed.minimized && parsed.terminal {
        return Err("--minimized only works with the window, not --terminal".to_owned());
    }
    if parsed.replay.is_none() {
        // Made-up ranks must never sit next to real players' names, so demo
        // data is only allowed on a recording.
        if parsed.demo {
            return Err(
                "--demo only works with --replay: made-up ranks must never be \
                 shown next to real players' names"
                    .to_owned(),
            );
        }
        if speed_given {
            return Err("--speed only works with --replay".to_owned());
        }
    }
    Ok(parsed)
}

/// The value after a flag. Another flag in its place means the value is
/// missing.
fn value(flag: &str, next: Option<String>) -> Result<String, String> {
    match next {
        Some(value) if !value.starts_with("--") => Ok(value),
        _ => Err(format!("{flag} needs a value")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(|a| (*a).to_owned()))
    }

    fn error(args: &[&str]) -> String {
        parse_args(args).unwrap_err()
    }

    #[test]
    fn terminal_view() {
        let args = parse(["--terminal".to_owned()]).unwrap();
        assert!(args.terminal);
        assert!(!parse(Vec::<String>::new()).unwrap().terminal);
    }

    #[test]
    fn minimized_starts_in_the_tray_but_not_in_the_terminal() {
        assert!(parse_args(&["--minimized"]).unwrap().minimized);
        // Next to a replay too, which is how the pop-up is tested.
        assert!(
            parse_args(&["--replay", "a", "--minimized"])
                .unwrap()
                .minimized
        );
        assert!(error(&["--minimized", "--terminal"]).contains("--minimized"));
    }

    #[test]
    fn no_arguments_follow_the_live_client() {
        let args = parse_args(&[]).unwrap();
        assert_eq!(args, Args::default());
        assert_eq!(args.replay, None);
        assert_eq!(args.speed, 1.0);
        assert!(!args.demo && !args.help && !args.minimized);
    }

    #[test]
    fn replay_takes_a_path() {
        let args = parse_args(&["--replay", "some dir/a.jsonl"]).unwrap();
        assert_eq!(args.replay, Some(PathBuf::from("some dir/a.jsonl")));
        assert_eq!(args.speed, 1.0);
        assert!(!args.demo);
    }

    #[test]
    fn speed_and_demo_go_with_replay_in_any_order() {
        let args = parse_args(&["--demo", "--speed", "2.5", "--replay", "a.jsonl"]).unwrap();
        assert_eq!(args.replay, Some(PathBuf::from("a.jsonl")));
        assert_eq!(args.speed, 2.5);
        assert!(args.demo);
        assert_eq!(
            parse_args(&["--replay", "a", "--speed", "0.25"])
                .unwrap()
                .speed,
            0.25
        );
    }

    #[test]
    fn help_wins() {
        for flag in ["--help", "-h"] {
            let args = parse_args(&[flag]).unwrap();
            assert!(args.help);
            // Not an error even next to flags that need `--replay`.
            assert!(parse_args(&["--demo", flag]).unwrap().help);
        }
    }

    #[test]
    fn unknown_flags_and_stray_words_are_errors() {
        assert!(error(&["--bogus"]).contains("--bogus"));
        assert!(error(&["-x"]).contains("-x"));
        assert!(error(&["a.jsonl"]).contains("a.jsonl"));
        assert!(error(&["--replay", "a", "--nope"]).contains("--nope"));
    }

    #[test]
    fn flags_need_their_value() {
        assert!(error(&["--replay"]).contains("--replay needs a value"));
        assert!(error(&["--replay", "--demo"]).contains("--replay needs a value"));
        assert!(error(&["--replay", "a", "--speed"]).contains("--speed needs a value"));
    }

    #[test]
    fn speed_must_be_positive_and_finite() {
        for bad in ["fast", "", "0", "-1", "NaN", "inf", "-inf", "1e999"] {
            let message = error(&["--replay", "a", "--speed", bad]);
            assert!(message.contains("--speed must be"), "{bad:?}: {message}");
        }
    }

    #[test]
    fn demo_and_speed_need_a_replay() {
        let demo = error(&["--demo"]);
        assert!(
            demo.contains("--demo") && demo.contains("real players"),
            "{demo}"
        );
        assert!(error(&["--speed", "2"]).contains("--speed only works with --replay"));
    }
}
