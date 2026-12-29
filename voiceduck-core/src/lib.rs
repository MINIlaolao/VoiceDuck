//! Deterministic per-session ducking. Supply a monotonic clock and adapters.
//! Call [Engine::step] on input and periodically during fades. On exit call
//! [Engine::restore]. The next process can replay an interrupted frame.
#![forbid(unsafe_code)]

mod config;
mod engine;
mod trigger;

pub use config::{Config, Curve, Mode, TargetMode};
pub use engine::Engine;
use serde::{Deserialize, Serialize};
use std::io;
pub use trigger::Input;

/// A unique render endpoint and session *instance*. Never reuse an app name or PID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Id {
    pub endpoint: u64,
    pub instance: u128,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Levels {
    pub volume: f32,
    pub muted: bool,
}

impl Levels {
    pub fn valid(self) -> bool {
        (0.0..=1.0).contains(&self.volume)
    }
    pub fn audible(self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Other,
    Bluetooth,
    HandsFree,
    Stereo,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: Id,
    pub app: String,
    pub levels: Levels,
    pub profile: Profile,
}

pub trait AudioBackend {
    /// Enumerate readable playback sessions, at most once per ID.
    fn sessions(&mut self) -> io::Result<Vec<Session>>;

    /// Re-read before touching either field. Return false on a comparison
    /// conflict, or an error if the write might have partially succeeded.
    /// Lower volume before clearing mute. Set mute before raising volume.
    fn compare_write(&mut self, id: Id, expected: Levels, target: Levels) -> io::Result<bool>;

    /// A lost or offline endpoint does not imply session expiration.
    fn expired(&self, _id: Id) -> bool {
        false
    }
}

pub trait Clock {
    fn now_ms(&self) -> u64;
}

pub trait DeviceObserver {
    /// Consume any route invalidation since the previous frame.
    fn changed(&mut self) -> bool;
}

/// A write-ahead record. A crash can leave either field at its previous or
/// its intended value. Divergent fields belong to the user.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: Id,
    pub original: Levels,
    pub last: Levels,
    pub pending: Option<Levels>,
}

impl Record {
    pub(crate) fn dirty(&self) -> bool {
        self.last != self.original || self.pending.is_some()
    }
}

pub trait RecoveryStore {
    fn load(&self) -> io::Result<Vec<Record>>;
    /// Atomically replace the whole journal, including when clearing it.
    fn save(&mut self, records: &[Record]) -> io::Result<()>;
}

#[derive(Default, Clone)]
pub struct MemoryStore(pub Vec<Record>);

impl RecoveryStore for MemoryStore {
    fn load(&self) -> io::Result<Vec<Record>> {
        Ok(self.0.clone())
    }
    fn save(&mut self, records: &[Record]) -> io::Result<()> {
        self.0.clear();
        self.0.extend_from_slice(records);
        Ok(())
    }
}
