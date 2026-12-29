//! Deterministic replay. The oracle models the unducked mixer independently:
//! only a user or a new instance may change its baseline.
mod support;
use support::*;
use voiceduck_core::*;

const SEED: u64 = 0x9f4a_7c15_51a7_2026;
const RUNS: usize = 10;
const STEPS: usize = 100_000;

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[derive(Clone, Copy)]
struct Oracle {
    baseline: Levels,
    excluded: bool,
    manual_volume: bool,
    manual_mute: bool,
}

fn spawn(audio: &mut Audio, oracle: &mut Vec<Oracle>, n: usize, rng: &mut Random) {
    let mut s = session(n);
    s.id.endpoint = rng.below(3) as u64;
    let excluded = rng.below(4) == 0;
    if excluded {
        s.app = "dictation-app.exe".into();
    }
    s.levels.volume = rng.below(101) as f32 / 100.0;
    s.levels.muted = rng.below(7) == 0;
    s.profile = [Profile::Other, Profile::Stereo, Profile::HandsFree][s.id.endpoint as usize];
    oracle.push(Oracle {
        baseline: s.levels,
        excluded,
        manual_volume: false,
        manual_mute: false,
    });
    audio.list.push(s);
}

#[test]
fn one_million_events() {
    let mut random = Random(SEED);
    let mut events = [0u64; 20];
    let mut writes = 0u64;
    let mut recovered = 0u64;
    let mut owned_restarts = 0u64;
    let mut user_edits = 0u64;
    let mut arrivals = 0u64;
    let mut hands_free_to_stereo = 0u64;
    let mut edits_while_owned = 0u64;
    for run in 0..RUNS {
        let cfg = Config {
            mode: match run % 3 {
                0 => Mode::Hold,
                1 => Mode::HoldWithChordGuard,
                _ => Mode::Toggle,
            },
            hold_ms: if run % 3 == 1 { 35 } else { 0 },
            double_tap_ms: if run == 5 { 150 } else { 0 },
            duck_percent: if run % 2 == 0 { 0 } else { 15 },
            fade_in_ms: if run < 2 { 0 } else { 85 },
            fade_out_ms: if run < 3 { 0 } else { 45 },
            curve: if run % 4 < 2 {
                Curve::Linear
            } else {
                Curve::EaseOut
            },
            ..config()
        };
        let mut audio = Audio::default();
        let mut store = MemoryStore::default();
        let mut engine = Engine::open(cfg.clone(), &store).unwrap();
        let mut time = Time::default();
        let mut routes = Routes::default();
        let mut oracle = Vec::new();
        for n in 0..4 {
            spawn(&mut audio, &mut oracle, n, &mut random);
        }
        for step in 0..STEPS {
            time.0 += random.below(50) as u64 + 1;
            let i = random.below(audio.list.len());
            let event = random.below(events.len());
            events[event] += 1;
            audio.writes.clear();
            audio.expired.clear();
            let before = engine.active();
            if matches!(event, 8 | 9) && store.0.iter().any(|r| r.id == audio.list[i].id) {
                edits_while_owned += 1;
            }
            let mut input = Input::Tick;
            let crash = event == 13;
            match event {
                0 | 1 => input = DOWN,
                2 => input = Input::Down { chord: true },
                3 | 4 => input = Input::Up,
                5 => input = Input::Chord,
                6 if audio.list.len() < 8 => {
                    spawn(&mut audio, &mut oracle, step + 10, &mut random);
                    arrivals += u64::from(before);
                }
                7 if audio.list.len() > 1 => {
                    audio.expired.push(audio.list.swap_remove(i).id);
                    oracle.swap_remove(i);
                }
                8 => {
                    let mut v = random.below(101) as f32 / 100.0;
                    if v == audio.list[i].levels.volume {
                        v = if v == 0.0 { 1.0 } else { 0.0 };
                    }
                    audio.list[i].levels.volume = v;
                    oracle[i].baseline.volume = v;
                    oracle[i].manual_volume = true;
                    user_edits += 1;
                }
                9 => {
                    let mute = !audio.list[i].levels.muted;
                    audio.list[i].levels.muted = mute;
                    oracle[i].baseline.muted = mute;
                    oracle[i].manual_mute = true;
                    user_edits += 1;
                }
                // A default output swap invalidates the route. Independent
                // sessions remain on their original physical outputs.
                10 => routes.0 = true,
                11 | 12 => {
                    routes.0 = true;
                    let endpoint = audio.list[i].id.endpoint;
                    if event == 12 && audio.list[i].profile == Profile::HandsFree {
                        hands_free_to_stereo += 1;
                    }
                    for s in &mut audio.list {
                        if s.id.endpoint == endpoint {
                            s.profile = if event == 11 {
                                Profile::HandsFree
                            } else {
                                Profile::Stereo
                            };
                        }
                    }
                }
                _ => {}
            }

            let previous = store.0.clone();
            if crash {
                recovered += previous.len() as u64;
                owned_restarts += u64::from(!previous.is_empty());
                engine = Engine::open(cfg.clone(), &store).unwrap();
                engine.restore(&mut audio, &mut store).unwrap();
                assert!(store.0.is_empty());
            } else {
                engine
                    .step(input, &time, &mut routes, &mut audio, &mut store)
                    .unwrap();
            }
            if !before && engine.active() {
                // A new gesture can use the user's new baseline.
                for o in &mut oracle {
                    o.manual_volume = false;
                    o.manual_mute = false;
                }
            }
            for &(id, expected, target) in &audio.writes {
                writes += 1;
                let slot = audio.list.iter().position(|s| s.id == id).unwrap();
                let o = oracle[slot];
                assert!(!o.excluded, "excluded write at {run}/{step}");
                assert!(
                    target.valid() && target.volume <= o.baseline.volume,
                    "overshoot at {run}/{step}"
                );
                if !previous.iter().any(|r| r.id == id) {
                    assert!(
                        expected.audible() > 0.0 && engine.active(),
                        "unowned write at {run}/{step}"
                    );
                }
                if o.manual_volume {
                    assert_eq!(
                        target.volume, expected.volume,
                        "manual level at {run}/{step}"
                    );
                }
                if o.manual_mute {
                    assert_eq!(target.muted, expected.muted, "manual mute at {run}/{step}");
                }
            }
            assert_eq!(engine.outstanding(), store.0.len());
            for (s, o) in audio.list.iter().zip(&oracle) {
                let entry = store.0.iter().find(|r| r.id == s.id);
                assert!(s.levels.volume <= o.baseline.volume);
                if let Some(record) = entry {
                    assert!(!o.excluded && !crash);
                    assert_eq!(record.original, o.baseline, "baseline at {run}/{step}");
                    assert_eq!(record.last, s.levels);
                    assert!(record.pending.is_none() && record.original != record.last);
                } else {
                    assert_eq!(s.levels, o.baseline, "stuck or unjournaled at {run}/{step}");
                }
                if o.manual_volume {
                    assert_eq!(s.levels.volume, o.baseline.volume);
                }
                if o.manual_mute {
                    assert_eq!(s.levels.muted, o.baseline.muted);
                }
            }
            assert!(
                store
                    .0
                    .iter()
                    .all(|r| audio.list.iter().any(|s| s.id == r.id))
            );
        }
        engine.restore(&mut audio, &mut store).unwrap();
        for (s, o) in audio.list.iter().zip(&oracle) {
            assert_eq!(s.levels, o.baseline);
        }
    }
    assert_eq!(events.iter().sum::<u64>(), 1_000_000);
    assert!(owned_restarts > 1000 && arrivals > 1000 && writes > 10000);
    assert!(hands_free_to_stereo > 1000 && edits_while_owned > 1000);
    println!(
        "seed={SEED:#x} events={} writes={writes} manual_edits={user_edits} mid_duck_arrivals={arrivals}",
        RUNS * STEPS
    );
    println!(
        "restarts={} with_owned={owned_restarts} recovered_sessions={recovered}",
        events[13]
    );
    println!(
        "edits_while_owned={edits_while_owned} default_swaps={} hands_free_to_stereo={hands_free_to_stereo}",
        events[10]
    );
    println!("overshoots=0 manual_overwrites=0 unowned_writes=0 stuck_after_restart=0");
}
