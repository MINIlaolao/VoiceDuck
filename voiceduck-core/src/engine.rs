use super::*;
use crate::trigger::Trigger;
use std::collections::{HashMap, HashSet};

// A headset may remain in telephony mode because another app owns its mic.
const MAX_HANDS_FREE_MS: u64 = 4_000;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Duck,
    Release,
    Restore,
}

struct Track {
    record: Record,
    phase: Phase,
    start: u64,
    from: f32,
    profile: Profile,
    stable_since: u64,
    fade_started: Option<u64>,
}

impl Track {
    fn new(record: Record, phase: Phase, now: u64, profile: Profile) -> Self {
        Self {
            record,
            phase,
            start: now,
            from: record.last.audible(),
            profile,
            stable_since: now,
            fade_started: None,
        }
    }

    /// Relinquish edited fields independently. For example, a user mute
    /// during a soft fade still leaves our level reduction to undo.
    fn observe(&mut self, actual: Levels) -> bool {
        let r = &mut self.record;
        let pending = r.pending.take().unwrap_or(r.last);
        let level_edit = actual.volume != r.last.volume && actual.volume != pending.volume;
        let mute_edit = actual.muted != r.last.muted && actual.muted != pending.muted;
        if level_edit {
            r.original.volume = actual.volume;
        }
        if mute_edit {
            r.original.muted = actual.muted;
        }
        r.last = actual;
        if level_edit || mute_edit {
            self.phase = Phase::Restore;
            return true;
        }
        false
    }

    fn transition(&mut self, next: Phase, now: u64) {
        if self.phase == next || self.phase == Phase::Restore {
            return;
        }
        self.phase = next;
        self.start = now;
        self.from = self.record.last.audible();
        self.stable_since = now;
        self.fade_started = None;
    }

    fn target(&mut self, cfg: &Config, now: u64, profile: Profile, changed: bool) -> Levels {
        let original = self.record.original;
        let elapsed = now.saturating_sub(self.start);
        let (goal, progress) = match self.phase {
            Phase::Restore => return original,
            Phase::Duck => {
                self.profile = profile;
                let goal = original.volume * (f32::from(cfg.duck_percent) / 100.0);
                let t = cfg.curve.progress(elapsed, cfg.fade_out_ms);
                if t >= 1.0 && cfg.duck_percent == 0 {
                    // Keep the user's scalar behind the mute bit.
                    return Levels {
                        muted: true,
                        ..original
                    };
                }
                if self.record.last.muted && cfg.duck_percent == 0 {
                    return self.record.last;
                }
                (goal, t)
            }
            Phase::Release => {
                let settle = cfg.bluetooth_settle_ms;
                if changed || profile != self.profile {
                    if self.fade_started.is_some()
                        && profile != Profile::Other
                        && settle != 0
                        && elapsed < MAX_HANDS_FREE_MS + settle
                    {
                        // A late switch can interrupt a fade already in flight.
                        // Resume from the current scalar, never from silence.
                        self.from = self.record.last.audible();
                        self.fade_started = None;
                    }
                    self.stable_since = now;
                    self.profile = profile;
                }
                if self.fade_started.is_none()
                    && profile != Profile::Other
                    && settle != 0
                    && elapsed < MAX_HANDS_FREE_MS + settle
                    && (profile == Profile::HandsFree
                        || now.saturating_sub(self.stable_since) < settle)
                {
                    return self.record.last;
                }
                let started = *self.fade_started.get_or_insert(now);
                let t = cfg
                    .curve
                    .progress(now.saturating_sub(started), cfg.fade_in_ms);
                if t >= 1.0 {
                    return original;
                }
                (original.volume, t)
            }
        };
        let volume = if progress >= 1.0 {
            goal
        } else {
            self.from + (goal - self.from) * progress
        };
        Levels {
            volume: volume.clamp(0.0, original.volume),
            muted: false,
        }
    }
}

/// Holds only per-gesture state and outstanding recovery records.
/// Construct a new engine from the same store to simulate process restart.
pub struct Engine {
    cfg: Config,
    trigger: Trigger,
    tracks: HashMap<Id, Track>,
    skipped: HashSet<Id>,
    unsaved: bool,
}

impl Engine {
    pub fn open(cfg: Config, store: &impl RecoveryStore) -> io::Result<Self> {
        cfg.validate().map_err(io::Error::other)?;
        let mut tracks = HashMap::new();
        for record in store.load()? {
            if !record.original.valid()
                || !record.last.valid()
                || record.pending.is_some_and(|p| !p.valid())
                || !record.dirty()
                || tracks.contains_key(&record.id)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid recovery record",
                ));
            }
            tracks.insert(
                record.id,
                Track::new(record, Phase::Restore, 0, Profile::Other),
            );
        }
        Ok(Self {
            cfg,
            trigger: Trigger::default(),
            tracks,
            skipped: HashSet::new(),
            unsaved: false,
        })
    }

    pub fn active(&self) -> bool {
        self.trigger.active
    }
    pub fn outstanding(&self) -> usize {
        self.tracks.values().filter(|t| t.record.dirty()).count()
    }

    pub fn step(
        &mut self,
        input: Input,
        clock: &impl Clock,
        devices: &mut impl DeviceObserver,
        audio: &mut impl AudioBackend,
        store: &mut impl RecoveryStore,
    ) -> io::Result<()> {
        let now = clock.now_ms();
        let was_active = self.trigger.active;
        self.trigger.update(input, now, &self.cfg);
        if self.trigger.active != was_active {
            self.skipped.clear();
            let phase = if self.active() {
                Phase::Duck
            } else if input == Input::Chord {
                // A late shortcut cancels the gesture, including its route wait.
                Phase::Restore
            } else {
                Phase::Release
            };
            for track in self.tracks.values_mut() {
                track.transition(phase, now);
            }
        }
        if !self.active() && self.tracks.is_empty() && !self.unsaved {
            return Ok(());
        }
        self.frame(now, devices.changed(), audio, store)
    }

    /// Immediately restore reachable instances, without a fade or a route wait.
    /// Call this on startup and on orderly shutdown. Missing instances remain
    /// in the journal and are retried by subsequent steps.
    pub fn restore(
        &mut self,
        audio: &mut impl AudioBackend,
        store: &mut impl RecoveryStore,
    ) -> io::Result<()> {
        self.trigger = Trigger::default();
        self.skipped.clear();
        for t in self.tracks.values_mut() {
            t.phase = Phase::Restore;
        }
        self.frame(0, false, audio, store)
    }

    fn save(&mut self, store: &mut impl RecoveryStore) -> io::Result<()> {
        let records: Vec<_> = self
            .tracks
            .values()
            .map(|t| t.record)
            .filter(Record::dirty)
            .collect();
        self.unsaved = true;
        store.save(&records)?;
        self.unsaved = false;
        Ok(())
    }

    fn frame(
        &mut self,
        now: u64,
        changed: bool,
        audio: &mut impl AudioBackend,
        store: &mut impl RecoveryStore,
    ) -> io::Result<()> {
        let sessions = audio.sessions()?;
        let mut writes = Vec::new();
        let mut needs_intent = false;
        let active = self.active();
        self.tracks.retain(|id, t| {
            if audio.expired(*id) {
                self.unsaved |= t.record.dirty();
                return false;
            }
            true
        });
        for s in sessions {
            let id = s.id;
            if !s.levels.valid() {
                continue;
            }
            let track = match self.tracks.entry(id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    if !active
                        || self.skipped.contains(&id)
                        || !self.cfg.targets(&s.app)
                        || self.cfg.duck_percent == 100
                    {
                        continue;
                    }
                    if s.levels.audible() == 0.0 {
                        self.skipped.insert(id);
                        continue;
                    }
                    let record = Record {
                        id,
                        original: s.levels,
                        last: s.levels,
                        pending: None,
                    };
                    e.insert(Track::new(record, Phase::Duck, now, s.profile))
                }
            };
            self.unsaved |= track.record.pending.is_some();
            if track.observe(s.levels) {
                self.unsaved = true;
                if active {
                    self.skipped.insert(id);
                }
            }
            let target = track.target(&self.cfg, now, s.profile, changed);
            if target != s.levels {
                needs_intent |= target != track.record.original;
                writes.push((id, s.levels, target));
                track.record.pending = Some(target);
            }
        }

        // New changes require a durable intent. Pure undo is idempotent under
        // the existing journal, so a full disk cannot prevent emergency undo.
        if !writes.is_empty() {
            if needs_intent && let Err(err) = self.save(store) {
                for (id, ..) in &writes {
                    self.tracks.get_mut(id).unwrap().record.pending = None;
                }
                return Err(err);
            }
            self.unsaved = true;
        }
        let mut failure = None;
        for (id, expected, target) in writes {
            let t = self.tracks.get_mut(&id).unwrap();
            match audio.compare_write(id, expected, target) {
                Ok(true) => {
                    t.record.last = target;
                    t.record.pending = None;
                }
                Ok(false) => {
                    t.record.pending = None;
                    t.phase = Phase::Restore;
                    if active {
                        self.skipped.insert(id);
                    }
                }
                Err(e) => {
                    // A partially applied operation must be reconciled before
                    // this instance can participate in another gesture.
                    t.phase = Phase::Restore;
                    if active {
                        self.skipped.insert(id);
                    }
                    failure = Some(e);
                } // ambiguous until next read
            }
        }
        self.tracks
            .retain(|_, t| t.phase == Phase::Duck || t.record.dirty());
        if self.unsaved {
            self.save(store)?;
        }
        if let Some(e) = failure {
            return Err(e);
        }
        Ok(())
    }
}
