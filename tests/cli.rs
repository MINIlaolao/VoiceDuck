//! Subprocess tests use temporary state in the build tree and no real sessions.
use std::{fs, io, path::PathBuf, process::Command};

fn sandbox(label: &str) -> io::Result<PathBuf> {
    let dir = std::env::current_dir()?
        .join("target")
        .join(format!("{label}-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[test]
fn create_validate_and_protect_existing_config() -> io::Result<()> {
    let dir = sandbox("config")?;
    let path = dir.join("settings.toml");
    let run = |arg: &str| {
        Command::new(env!("CARGO_BIN_EXE_voiceduck"))
            .arg("--config")
            .arg(&path)
            .arg(arg)
            .output()
    };
    assert!(run("init-config")?.status.success());
    assert!(run("check-config")?.status.success());
    assert_eq!(
        fs::read_to_string(&path)?,
        include_str!("../voiceduck.example.toml")
    );
    fs::write(&path, "unknown = true")?;
    assert!(!run("check-config")?.status.success());
    assert!(!run("init-config")?.status.success());
    assert_eq!(fs::read_to_string(&path)?, "unknown = true");
    fs::remove_file(path)?;
    fs::remove_dir(dir)
}

#[cfg(windows)]
#[test]
fn watchdog_only_attempts_recovery_on_abnormal_eof() -> io::Result<()> {
    use std::{io::Write, process::Stdio};
    let dir = sandbox("watch")?;
    let launch = || {
        Command::new(env!("CARGO_BIN_EXE_voiceduck"))
            .env("LOCALAPPDATA", &dir)
            .arg("__watch")
            .stdin(Stdio::piped())
            .spawn()
    };
    let mut normal = launch()?;
    normal.stdin.take().unwrap().write_all(&[1])?;
    assert!(normal.wait()?.success());
    let lock = dir.join("VoiceDuck/instance.lock");
    assert!(!lock.exists());
    let mut crash = launch()?;
    drop(crash.stdin.take());
    assert!(crash.wait()?.success());
    assert!(lock.is_file());
    fs::remove_file(lock)?;
    fs::remove_dir(dir.join("VoiceDuck"))?;
    fs::remove_dir(dir)
}
