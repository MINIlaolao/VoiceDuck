//! A single exclusive writer and one durable file. Never truncate the
//! previous snapshot while preparing a replacement.
#![cfg(any(windows, test))]
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use voiceduck_core::{Record, RecoveryStore};

pub struct Journal {
    _lock: File,
    path: PathBuf,
}

impl Journal {
    pub fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("instance.lock"))?;
        lock.try_lock().map_err(|e| {
            io::Error::other(format!(
                "cannot lock journal (another listener active?): {e}"
            ))
        })?;
        Ok(Self {
            _lock: lock,
            path: dir.join("recovery-v1.json"),
        })
    }
}

#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use windows::{
        Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        },
        core::HSTRING,
    };
    unsafe {
        MoveFileExW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(io::Error::other)
    }
}
#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

impl RecoveryStore for Journal {
    fn load(&self) -> io::Result<Vec<Record>> {
        match fs::read(&self.path) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
    fn save(&mut self, records: &[Record]) -> io::Result<()> {
        let temp = self.path.with_extension("tmp");
        let mut file = File::create(&temp)?;
        let bytes = serde_json::to_vec(records)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        replace(&temp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voiceduck_core::{Id, Levels};
    #[test]
    fn exact_roundtrip_exclusive_lock_and_interrupted_replace() -> io::Result<()> {
        let dir = PathBuf::from("target").join(format!("journal-test-{}", std::process::id()));
        let mut j = Journal::open(&dir)?;
        assert!(Journal::open(&dir).is_err());
        let val = Levels {
            volume: 0.81231445,
            muted: false,
        };
        let rec = Record {
            id: Id {
                endpoint: 3,
                instance: u128::MAX,
            },
            original: val,
            last: Levels {
                volume: 0.1583224,
                ..val
            },
            pending: Some(Levels { muted: true, ..val }),
        };
        j.save(&[rec])?;
        fs::write(j.path.with_extension("tmp"), b"truncated")?;
        drop(j);
        let mut j = Journal::open(&dir)?;
        assert_eq!(j.load()?, vec![rec]);
        j.save(&[])?;
        assert!(j.load()?.is_empty());
        fs::write(&j.path, b"invalid")?;
        assert!(j.load().is_err());
        drop(j);
        fs::remove_file(dir.join("recovery-v1.json"))?;
        fs::remove_file(dir.join("instance.lock"))?;
        fs::remove_dir(dir)
    }
}
