//! Measure the first triggered frame. This includes snapshot cloning, rule
//! matching, both in-memory journal replacements and simulated writes.
use std::{hint::black_box, io, time::Instant};
use voiceduck_core::*;

const SAMPLES: usize = 2_000;
const WARMUP: usize = 200;

struct Sim(Vec<Session>);
impl Clock for Sim {
    fn now_ms(&self) -> u64 {
        0
    }
}
impl DeviceObserver for Sim {
    fn changed(&mut self) -> bool {
        false
    }
}
impl AudioBackend for Sim {
    fn sessions(&mut self) -> io::Result<Vec<Session>> {
        Ok(self.0.clone())
    }
    fn compare_write(&mut self, id: Id, expected: Levels, target: Levels) -> io::Result<bool> {
        let s = &mut self.0[id.instance as usize];
        if s.levels != expected {
            return Ok(false);
        }
        s.levels = target;
        Ok(true)
    }
}

fn measure(count: usize) -> [u128; 3] {
    let cfg = Config {
        hotkey: "F8".into(),
        mode: Mode::Hold,
        hold_ms: 0,
        double_tap_ms: 0,
        target: TargetMode::DuckAllExcept,
        apps: vec!["dictation-app.exe".into()],
        duck_percent: 15,
        fade_out_ms: 0,
        fade_in_ms: 250,
        curve: Curve::EaseOut,
        bluetooth_settle_ms: 500,
    };
    let mut audio = Sim((0..count)
        .map(|i| Session {
            id: Id {
                endpoint: (i % 3) as u64,
                instance: i as u128,
            },
            app: format!("player-{i}.exe"),
            levels: Levels {
                volume: 0.8,
                muted: false,
            },
            profile: Profile::Other,
        })
        .collect());
    let clock = Sim(Vec::new());
    let mut routes = Sim(Vec::new());
    let mut samples = Vec::with_capacity(SAMPLES);
    for i in 0..WARMUP + SAMPLES {
        for s in &mut audio.0 {
            s.levels.volume = 0.8;
        }
        let mut store = MemoryStore::default();
        let mut engine = Engine::open(cfg.clone(), &store).unwrap();
        let start = Instant::now();
        engine
            .step(
                black_box(Input::Down { chord: false }),
                &clock,
                &mut routes,
                &mut audio,
                &mut store,
            )
            .unwrap();
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(black_box(store.0.len()), count);
        assert!(audio.0.iter().all(|s| s.levels.volume < 0.13));
        if i >= WARMUP {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    [50, 95, 99].map(|p| samples[(p * SAMPLES).div_ceil(100) - 1])
}

fn main() {
    println!(
        "Triggered frame | nanoseconds | {SAMPLES} samples after {WARMUP} warm-ups | nearest rank"
    );
    println!("sessions        p50        p95        p99");
    for n in [1, 10, 100, 1000] {
        let [p50, p95, p99] = measure(n);
        println!("{n:>8} {p50:>10} {p95:>10} {p99:>10}");
    }
}
