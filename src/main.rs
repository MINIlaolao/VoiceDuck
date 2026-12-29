mod journal;
#[cfg(windows)]
mod platform;

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use voiceduck_core::Config;

const EXAMPLE: &str = include_str!("../voiceduck.example.toml");
const USAGE: &str = "VoiceDuck — per-app ducking for Windows

voiceduck [--config PATH] [COMMAND]

  init-config      Create voiceduck.toml without overwriting a file
  check-config     Validate TOML, targets, key and timings
  --list-sessions  List readable render sessions and route profiles
  --dry-run        Preview session selection once, without changes
  recover          Restore pending instances without loading TOML
  --help           Print this help

No command starts the global hotkey listener. Press Ctrl+C to restore and exit.";

fn virtual_key(name: &str) -> Option<u32> {
    let name = name.to_ascii_uppercase();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(u32::from(name.as_bytes()[0]));
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    Some(match name.as_str() {
        "LEFT_ALT" => 0xa4,
        "RIGHT_ALT" => 0xa5,
        "LEFT_CTRL" => 0xa2,
        "RIGHT_CTRL" => 0xa3,
        "LEFT_SHIFT" => 0xa0,
        "RIGHT_SHIFT" => 0xa1,
        "LEFT_WIN" => 0x5b,
        "RIGHT_WIN" => 0x5c,
        "SPACE" => 0x20,
        "CAPS_LOCK" => 0x14,
        "PAUSE" => 0x13,
        "SCROLL_LOCK" => 0x91,
        _ => return None,
    })
}

fn parse(text: &str) -> io::Result<(Config, u32)> {
    let cfg: Config =
        toml::from_str(text.trim_start_matches('\u{feff}')).map_err(io::Error::other)?;
    cfg.validate().map_err(io::Error::other)?;
    let key = virtual_key(&cfg.hotkey).ok_or_else(|| io::Error::other("unsupported hotkey"))?;
    Ok((cfg, key))
}

fn load(path: &Path) -> io::Result<(Config, u32)> {
    let text = fs::read_to_string(path).map_err(|e| {
        io::Error::other(format!(
            "{} ({e}). Run voiceduck init-config to create a file.",
            path.display()
        ))
    })?;
    parse(&text)
}

fn run() -> io::Result<()> {
    let mut path = PathBuf::from("voiceduck.toml");
    let mut args = env::args_os().skip(1);
    let mut command = None;
    while let Some(arg) = args.next() {
        if arg == "--config" {
            path = args
                .next()
                .ok_or_else(|| io::Error::other("--config requires a path"))?
                .into();
        } else if command.replace(arg).is_some() {
            return Err(io::Error::other(USAGE));
        }
    }
    let arg = command
        .as_deref()
        .unwrap_or_default()
        .to_str()
        .ok_or_else(|| io::Error::other(USAGE))?;
    match arg {
        "--help" | "-h" => println!("{USAGE}"),
        "init-config" => {
            fs::File::create_new(&path)?.write_all(EXAMPLE.as_bytes())?;
            println!("Created {}", path.display());
        }
        "check-config" => {
            let (cfg, _) = load(&path)?;
            println!(
                "Valid config. Key {}, mode {:?}, level {}%",
                cfg.hotkey, cfg.mode, cfg.duck_percent
            );
        }
        #[cfg(windows)]
        "--list-sessions" => platform::list(None)?,
        #[cfg(windows)]
        "--dry-run" => platform::list(Some(&load(&path)?.0))?,
        #[cfg(windows)]
        "recover" => platform::recover(false)?,
        #[cfg(windows)]
        "__watch" => platform::watch()?,
        #[cfg(windows)]
        "" => {
            let (cfg, key) = load(&path)?;
            platform::listen(cfg, key)?;
        }
        #[cfg(not(windows))]
        "" | "--list-sessions" | "--dry-run" | "recover" => {
            return Err(io::Error::other("live audio requires Windows"));
        }
        _ => return Err(io::Error::other(USAGE)),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("voiceduck: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn example_and_validation() {
        let (cfg, key) = parse(EXAMPLE).unwrap();
        assert_eq!(key, 0x77);
        assert!(!cfg.targets("Dictation-App.exe"));
        assert!(cfg.targets("browser.exe"));
        for (src, dst) in [
            ("F8", "F25"),
            ("F8", "Alt+Space"),
            ("duck_percent = 0", "duck_percent = 101"),
            ("hold_ms", "bad_option"),
            ("dictation-app.exe", "*.exe"),
            ("ease_out", "spline"),
            ("650", "60001"),
            ("hold_with_chord_guard", "invalid"),
        ] {
            assert!(parse(&EXAMPLE.replace(src, dst)).is_err(), "{dst}");
        }
    }
}
