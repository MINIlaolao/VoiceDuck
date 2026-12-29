use crate::{Config, Mode};

/// Input adapters discard other key identities before delivering events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Down { chord: bool },
    Chord,
    Up,
    Tick,
}

#[derive(Default)]
pub(crate) struct Trigger {
    down: Option<u64>,
    blocked: bool,
    first: Option<u64>,
    pub active: bool,
}

impl Trigger {
    pub fn update(&mut self, input: Input, now: u64, cfg: &Config) {
        match input {
            Input::Down { chord } if self.down.is_none() => {
                self.down = Some(now);
                self.blocked = chord;
                if cfg.mode == Mode::Toggle {
                    if cfg.double_tap_ms == 0
                        || self
                            .first
                            .take()
                            .is_some_and(|first| now.saturating_sub(first) <= cfg.double_tap_ms)
                    {
                        self.active = !self.active;
                    } else {
                        self.first = Some(now);
                    }
                }
            }
            Input::Chord => self.blocked = true,
            Input::Up => self.down = None,
            _ => {}
        }
        if cfg.mode != Mode::Toggle {
            self.active = self
                .down
                .is_some_and(|start| now.saturating_sub(start) >= cfg.hold_ms)
                && !(cfg.mode == Mode::HoldWithChordGuard && self.blocked);
        }
    }
}
