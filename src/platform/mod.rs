mod audio;
mod input;
mod routes;

use crate::{EXAMPLE, journal::Journal, parse};
use audio::{Apartment, Wasapi};
use std::{
    env,
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use voiceduck_core::{AudioBackend, Clock, Config, Engine, Input, RecoveryStore};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

struct Timer(Instant);
impl Clock for Timer {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

fn journal() -> io::Result<Journal> {
    let root = env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is unavailable"))?;
    Journal::open(&PathBuf::from(root).join("VoiceDuck"))
}

pub fn list(cfg: Option<&Config>) -> io::Result<()> {
    let _com = Apartment::enter()?;
    let mut audio = Wasapi::new()?;
    let mut items = audio.sessions()?;
    items.sort_by(|a, b| a.app.cmp(&b.app));
    println!("{} readable playback session(s)", items.len());
    for s in items {
        let plan = match cfg {
            None => "",
            Some(c) if c.targets(&s.app) && s.levels.audible() > 0.0 && c.duck_percent < 100 => {
                "duck"
            }
            Some(_) => "skip",
        };
        println!(
            "{plan:4} {:>6.2}% {:7} {:?}  {}",
            s.levels.volume * 100.0,
            if s.levels.muted { "muted" } else { "unmuted" },
            s.profile,
            s.app
        );
    }
    Ok(())
}

pub fn recover(automatic: bool) -> io::Result<()> {
    let mut store = journal()?;
    if store.load()?.is_empty() {
        return Ok(());
    }
    let _com = Apartment::enter()?;
    let mut audio = Wasapi::new()?;
    // Recovery must work even if the user's config has since changed or vanished.
    let mut engine = Engine::open(parse(EXAMPLE)?.0, &store)?;
    let attempts = if automatic { 20 } else { 1 };
    for n in 0..attempts {
        if n != 0 {
            thread::sleep(Duration::from_millis(250));
        }
        engine.restore(&mut audio, &mut store)?;
        if engine.outstanding() == 0 {
            return Ok(());
        }
    }
    Err(io::Error::other(format!(
        "{} unavailable session(s) retained for retry",
        engine.outstanding()
    )))
}

// EOF on a private pipe signals an abnormal exit even if no destructors ran.
// This helper never installs a hook. A normal shutdown disarms it with a byte.
pub fn watch() -> io::Result<()> {
    let mut byte = [0u8; 1];
    if io::stdin().read_exact(&mut byte).is_ok() && byte == [1] {
        return Ok(());
    }
    // The kernel may close the pipe just before releasing the parent's file lock.
    for _ in 0..8 {
        if recover(true).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err(io::Error::other("recovery deferred until next launch"))
}

pub fn listen(cfg: Config, key: u32) -> io::Result<()> {
    let mut store = journal()?;
    let _com = Apartment::enter()?;
    let mut audio = Wasapi::new()?;
    let mut routes = routes::Routes::attach(&audio.devices)?;
    audio.refresh = routes.refresh.clone();
    let mut engine = Engine::open(cfg, &store)?;
    let mut child = Command::new(env::current_exe()?)
        .arg("__watch")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let mut pipe = child.stdin.take().expect("piped watchdog");
    engine.restore(&mut audio, &mut store)?;
    let listener = input::Listener::start(key)?;
    let clock = Timer(Instant::now());
    println!("Listening. Press Ctrl+C to restore and exit.");
    let mut last_error = None;
    while !listener.stopped() {
        let delay = if engine.active() || engine.outstanding() > 0 {
            16
        } else {
            25
        };
        let input = listener
            .events
            .recv_timeout(Duration::from_millis(delay))
            .unwrap_or(Input::Tick);
        if let Err(e) = engine.step(input, &clock, &mut routes, &mut audio, &mut store) {
            if last_error.is_none_or(|t: Instant| t.elapsed().as_secs() >= 5) {
                eprintln!("Audio update failed. Retrying. {e}");
                last_error = Some(Instant::now());
            }
            thread::sleep(Duration::from_millis(100));
        }
        if child.try_wait()?.is_some() {
            engine.restore(&mut audio, &mut store)?;
            return Err(io::Error::other("recovery helper exited unexpectedly"));
        }
    }
    drop(listener);
    engine.restore(&mut audio, &mut store)?;
    if engine.outstanding() != 0 {
        return Err(io::Error::other(
            "unavailable sessions remain in the recovery journal",
        ));
    }
    pipe.write_all(&[1])?;
    drop(pipe);
    child.wait()?;
    Ok(())
}
