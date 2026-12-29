use std::io;
use voiceduck_core::*;

#[derive(Default)]
pub struct Time(pub u64);
impl Clock for Time {
    fn now_ms(&self) -> u64 {
        self.0
    }
}

#[derive(Default)]
pub struct Routes(pub bool);
impl DeviceObserver for Routes {
    fn changed(&mut self) -> bool {
        std::mem::take(&mut self.0)
    }
}

pub fn config() -> Config {
    Config {
        hotkey: "F8".into(),
        mode: Mode::HoldWithChordGuard,
        hold_ms: 0,
        double_tap_ms: 0,
        target: TargetMode::DuckAllExcept,
        apps: vec!["dictation-app.exe".into()],
        duck_percent: 0,
        fade_out_ms: 0,
        fade_in_ms: 0,
        curve: Curve::Linear,
        bluetooth_settle_ms: 50,
    }
}

pub fn session(n: usize) -> Session {
    Session {
        id: Id {
            endpoint: 1,
            instance: n as u128,
        },
        app: "music-player.exe".into(),
        levels: Levels {
            volume: 0.8,
            muted: false,
        },
        profile: Profile::Other,
    }
}

#[derive(Default)]
pub struct Audio {
    pub list: Vec<Session>,
    pub writes: Vec<(Id, Levels, Levels)>,
    pub expired: Vec<Id>,
}

impl AudioBackend for Audio {
    fn sessions(&mut self) -> io::Result<Vec<Session>> {
        Ok(self.list.clone())
    }
    fn compare_write(&mut self, id: Id, expected: Levels, target: Levels) -> io::Result<bool> {
        let s = self.list.iter_mut().find(|s| s.id == id).unwrap();
        assert_eq!(s.levels, expected);
        assert_ne!(expected, target);
        self.writes.push((id, expected, target));
        s.levels = target;
        Ok(true)
    }
    fn expired(&self, id: Id) -> bool {
        self.expired.contains(&id)
    }
}

pub const DOWN: Input = Input::Down { chord: false };
