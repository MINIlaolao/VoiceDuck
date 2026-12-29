mod support;
use std::io;
use support::*;
use voiceduck_core::*;

struct Rig {
    audio: Audio,
    store: MemoryStore,
    engine: Engine,
    routes: Routes,
}
impl Rig {
    fn new(cfg: Config) -> Self {
        let store = MemoryStore::default();
        Self {
            audio: Audio {
                list: vec![session(0)],
                ..Audio::default()
            },
            engine: Engine::open(cfg, &store).unwrap(),
            store,
            routes: Routes::default(),
        }
    }
    fn at(&mut self, time: u64, input: Input) -> Levels {
        self.engine
            .step(
                input,
                &Time(time),
                &mut self.routes,
                &mut self.audio,
                &mut self.store,
            )
            .unwrap();
        self.audio.list[0].levels
    }
}

#[test]
fn threshold_chord_latch_and_repeat() {
    let mut r = Rig::new(Config {
        hold_ms: 100,
        ..config()
    });
    r.at(0, DOWN);
    r.at(90, Input::Chord);
    r.at(101, DOWN);
    r.at(201, Input::Up);
    r.at(202, Input::Down { chord: true });
    r.at(400, Input::Tick);
    r.at(401, Input::Up);
    r.at(402, DOWN);
    r.at(501, Input::Tick);
    assert!(r.audio.writes.is_empty());
    assert!(r.at(502, Input::Tick).muted);
    assert!(!r.at(503, Input::Chord).muted);
    assert!(!r.at(800, Input::Tick).muted);
}

#[test]
fn double_tap_expires_and_ignores_repeat() {
    let mut r = Rig::new(Config {
        mode: Mode::Toggle,
        double_tap_ms: 200,
        ..config()
    });
    for (t, key) in [
        (0, DOWN),
        (100, DOWN),
        (120, Input::Up),
        (300, DOWN),
        (350, Input::Up),
    ] {
        assert!(!r.at(t, key).muted);
    }
    assert!(r.at(450, DOWN).muted);
    assert!(r.at(480, Input::Up).muted);
    assert!(r.at(500, DOWN).muted);
    assert!(r.at(510, Input::Up).muted);
    assert!(!r.at(600, DOWN).muted);
}

#[test]
fn fade_and_rearm_preserve_baseline() {
    for curve in [Curve::Linear, Curve::EaseOut] {
        for duck_percent in [0, 15] {
            let mut r = Rig::new(Config {
                fade_in_ms: 100,
                fade_out_ms: 100,
                curve,
                duck_percent,
                ..config()
            });
            let original = r.at(0, DOWN);
            let half = r.at(50, Input::Tick);
            let low = r.at(100, Input::Tick);
            assert!(original.audible() > half.audible() && half.audible() > low.audible());
            assert_eq!(low.muted, duck_percent == 0);
            assert!((low.audible() - 0.8 * duck_percent as f32 / 100.0).abs() < 0.00001);
            r.at(101, Input::Up);
            let partial = r.at(150, Input::Tick);
            assert_eq!(partial, r.at(152, DOWN));
            r.at(180, Input::Tick);
            r.at(190, Input::Up);
            assert_eq!(r.at(290, Input::Tick), original);
            assert!(r.store.0.is_empty());
        }
    }
}

#[test]
fn hands_free_settles_after_stereo_and_speakers_release_independently() {
    let mut r = Rig::new(config());
    r.audio.list[0].profile = Profile::HandsFree;
    r.audio.list.push(session(1));
    r.at(0, DOWN);
    assert!(r.at(1, Input::Up).muted);
    assert!(!r.audio.list[1].levels.muted);
    assert!(r.at(300, Input::Tick).muted);
    r.audio.list[0].profile = Profile::Stereo;
    assert!(r.at(400, Input::Tick).muted);
    r.routes.0 = true;
    assert!(r.at(438, Input::Tick).muted);
    assert!(r.at(487, Input::Tick).muted);
    assert!(!r.at(488, Input::Tick).muted);
    r.audio.list[0].profile = Profile::HandsFree;
    r.at(500, DOWN);
    r.at(501, Input::Up);
    assert!(!r.at(4551, Input::Tick).muted);
}

#[test]
fn only_selected_live_audible_instances_are_owned() {
    let mut r = Rig::new(Config {
        target: TargetMode::DuckOnly,
        apps: vec!["MUSIC-PLAYER.exe".into()],
        ..config()
    });
    for n in 1..4 {
        r.audio.list.push(session(n));
    }
    r.audio.list[1].app = "browser.exe".into();
    r.audio.list[2].levels.muted = true;
    r.audio.list[3].levels.volume = 0.0;
    r.at(0, DOWN);
    assert_eq!(r.store.0.len(), 1);
    r.audio.list[2].levels.muted = false;
    r.audio.list[3].levels.volume = 0.1;
    r.audio.list.push(session(4));
    r.at(1, Input::Tick);
    assert_eq!(r.audio.writes.len(), 2);
    assert_eq!(r.store.0.len(), 2);
    let old = r.audio.list.remove(0);
    r.at(2, Input::Up);
    assert_eq!(r.engine.outstanding(), 1);
    let mut replacement = session(88);
    replacement.levels.muted = true;
    r.audio.list.push(replacement);
    r.at(3, Input::Tick);
    assert_eq!(r.engine.outstanding(), 1);
    r.audio.list.insert(0, old);
    assert!(!r.at(4, Input::Tick).muted);
    assert!(r.audio.list.last().unwrap().levels.muted);
    assert!(r.store.0.is_empty());
}

#[test]
fn independent_user_edits_and_crash() {
    for percent in [0, 15] {
        let cfg = Config {
            duck_percent: percent,
            ..config()
        };
        let mut r = Rig::new(cfg.clone());
        r.at(0, DOWN);
        if percent == 0 {
            r.audio.list[0].levels.volume = 0.13;
        } else {
            r.audio.list[0].levels.muted = true;
        }
        let mut fresh = Engine::open(cfg, &r.store).unwrap();
        fresh.restore(&mut r.audio, &mut r.store).unwrap();
        assert_eq!(
            r.audio.list[0].levels,
            Levels {
                volume: if percent == 0 { 0.13 } else { 0.8 },
                muted: percent != 0
            }
        );
        assert!(r.store.0.is_empty());
    }
}

#[derive(Default)]
struct FaultStore {
    disk: MemoryStore,
    saves: u32,
    fail: u32,
}
impl RecoveryStore for FaultStore {
    fn load(&self) -> io::Result<Vec<Record>> {
        self.disk.load()
    }
    fn save(&mut self, records: &[Record]) -> io::Result<()> {
        self.saves += 1;
        if self.saves == self.fail {
            return Err(io::Error::other("disk failure"));
        }
        self.disk.save(records)
    }
}

#[test]
fn journal_must_precede_audio_and_survive_failed_commit() {
    for fail in [1, 2] {
        let mut store = FaultStore {
            fail,
            ..FaultStore::default()
        };
        let mut r = Rig::new(config());
        assert!(
            r.engine
                .step(DOWN, &Time(0), &mut r.routes, &mut r.audio, &mut store)
                .is_err()
        );
        assert_eq!(r.audio.list[0].levels.muted, fail == 2);
        assert_eq!(store.disk.0.len(), usize::from(fail == 2));
        let mut fresh = Engine::open(config(), &store).unwrap();
        fresh.restore(&mut r.audio, &mut store).unwrap();
        assert!(!r.audio.list[0].levels.muted);
        assert!(store.disk.0.is_empty());
    }
}

#[test]
fn crash_before_between_and_after_unmute_calls() {
    let s = session(0);
    let original = s.levels;
    let last = Levels {
        muted: true,
        ..original
    };
    let next = Levels {
        volume: 0.0,
        muted: false,
    };
    for (actual, expected) in [
        (last, original),
        (
            Levels {
                muted: true,
                ..next
            },
            original,
        ),
        (next, original),
        (
            Levels {
                volume: 0.11,
                ..next
            },
            Levels {
                volume: 0.11,
                ..original
            },
        ),
    ] {
        let mut store = MemoryStore(vec![Record {
            id: s.id,
            original,
            last,
            pending: Some(next),
        }]);
        let mut audio = Audio {
            list: vec![Session {
                levels: actual,
                ..s.clone()
            }],
            ..Audio::default()
        };
        let mut engine = Engine::open(config(), &store).unwrap();
        engine.restore(&mut audio, &mut store).unwrap();
        assert_eq!(audio.list[0].levels, expected);
        assert!(store.0.is_empty());
    }
}

#[test]
fn mixer_change_in_compare_window_cancels_ownership() {
    struct Race(Session);
    impl AudioBackend for Race {
        fn sessions(&mut self) -> io::Result<Vec<Session>> {
            Ok(vec![self.0.clone()])
        }
        fn compare_write(&mut self, _: Id, _: Levels, _: Levels) -> io::Result<bool> {
            self.0.levels.volume = 0.123;
            Ok(false)
        }
    }
    let mut r = Rig::new(config());
    let mut race = Race(session(0));
    r.engine
        .step(DOWN, &Time(0), &mut r.routes, &mut race, &mut r.store)
        .unwrap();
    r.audio.list[0] = race.0;
    r.at(10, Input::Tick);
    r.at(11, Input::Up);
    assert_eq!(r.audio.list[0].levels.volume, 0.123);
    assert!(r.audio.writes.is_empty() && r.store.0.is_empty());
}

#[test]
fn disk_full_does_not_block_emergency_undo() {
    let mut r = Rig::new(config());
    r.at(0, DOWN);
    let mut failing = FaultStore {
        disk: r.store,
        fail: 1,
        saves: 0,
    };
    assert!(r.engine.restore(&mut r.audio, &mut failing).is_err());
    assert_eq!(r.audio.list[0].levels, session(0).levels);
    assert_eq!(failing.disk.0.len(), 1);
    let count = r.audio.writes.len();
    let mut retry = Engine::open(config(), &failing).unwrap();
    retry.restore(&mut r.audio, &mut failing).unwrap();
    assert_eq!(r.audio.writes.len(), count);
    assert!(failing.disk.0.is_empty());
}

#[test]
fn late_chord_bypasses_bluetooth_wait() {
    let mut r = Rig::new(Config {
        hold_ms: 100,
        fade_in_ms: 500,
        ..config()
    });
    r.audio.list[0].profile = Profile::HandsFree;
    r.at(0, DOWN);
    assert!(r.at(105, Input::Tick).muted);
    assert_eq!(r.at(110, Input::Chord), session(0).levels);
    assert!(r.store.0.is_empty());
    assert!(!r.at(400, Input::Tick).muted);
}

#[test]
fn late_route_switch_pauses_and_resumes_a_fade() {
    let mut r = Rig::new(Config {
        fade_in_ms: 100,
        ..config()
    });
    r.audio.list[0].profile = Profile::Stereo;
    r.at(0, DOWN);
    r.at(1, Input::Up);
    r.at(51, Input::Tick);
    let partial = r.at(91, Input::Tick);
    assert!(partial.volume > 0.0 && partial.volume < 0.8);
    r.audio.list[0].profile = Profile::HandsFree;
    assert_eq!(r.at(92, Input::Tick), partial);
    assert_eq!(r.at(901, Input::Tick), partial);
    r.audio.list[0].profile = Profile::Stereo;
    assert_eq!(r.at(902, Input::Tick), partial);
    assert_eq!(r.at(952, Input::Tick), partial);
    assert_eq!(r.at(1052, Input::Tick), session(0).levels);
}

#[test]
fn partial_backend_error_is_reconciled_on_the_next_frame() {
    struct Partial(Session);
    impl AudioBackend for Partial {
        fn sessions(&mut self) -> io::Result<Vec<Session>> {
            Ok(vec![self.0.clone()])
        }
        fn compare_write(&mut self, _: Id, expected: Levels, target: Levels) -> io::Result<bool> {
            assert!(expected.muted && !target.muted);
            self.0.levels.volume = target.volume;
            Err(io::Error::other("device disconnected before unmute"))
        }
    }
    let mut r = Rig::new(Config {
        fade_in_ms: 150,
        ..config()
    });
    r.at(0, DOWN);
    let mut partial = Partial(r.audio.list[0].clone());
    assert!(
        r.engine
            .step(
                Input::Up,
                &Time(3),
                &mut r.routes,
                &mut partial,
                &mut r.store
            )
            .is_err()
    );
    assert!(r.store.0[0].pending.is_some());
    r.audio.list[0] = partial.0;
    assert_eq!(r.at(4, Input::Tick), session(0).levels);
    assert!(r.store.0.is_empty());
}
