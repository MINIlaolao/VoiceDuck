use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Hold,
    Toggle,
    HoldWithChordGuard,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetMode {
    DuckAllExcept,
    DuckOnly,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Linear,
    EaseOut,
}

impl Curve {
    pub(crate) fn progress(self, elapsed: u64, duration: u64) -> f32 {
        if elapsed >= duration {
            return 1.0;
        }
        let t = elapsed as f32 / duration as f32;
        match self {
            Self::Linear => t,
            Self::EaseOut => t * (2.0 - t),
        }
    }
}

/// Times use monotonic milliseconds. A nonzero percentage scales the captured level.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub hotkey: String,
    pub mode: Mode,
    pub hold_ms: u64,
    #[serde(default)]
    pub double_tap_ms: u64,
    pub target: TargetMode,
    pub apps: Vec<String>,
    pub duck_percent: u8,
    pub fade_out_ms: u64,
    pub fade_in_ms: u64,
    pub curve: Curve,
    pub bluetooth_settle_ms: u64,
}

impl Config {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.hotkey.trim().is_empty() {
            return Err("hotkey is empty");
        }
        if self.duck_percent > 100 {
            return Err("duck_percent must be in 0..=100");
        }
        if [
            self.hold_ms,
            self.double_tap_ms,
            self.fade_out_ms,
            self.fade_in_ms,
            self.bluetooth_settle_ms,
        ]
        .into_iter()
        .any(|ms| ms > 60_000)
        {
            return Err("timings must be at most 60000 ms");
        }
        if self.double_tap_ms != 0 && self.mode != Mode::Toggle {
            return Err("double_tap_ms requires toggle mode");
        }
        if self.target == TargetMode::DuckOnly && self.apps.is_empty() {
            return Err("duck_only needs at least one executable");
        }
        if self.apps.iter().any(|a| {
            a.trim() != a
                || a.len() <= 4
                || !a.to_ascii_lowercase().ends_with(".exe")
                || a.contains(['/', '\\', '*', '?', ':'])
        }) {
            return Err("apps must contain executable basenames ending in .exe");
        }
        Ok(())
    }

    pub fn targets(&self, app: &str) -> bool {
        let listed = self.apps.iter().any(|name| {
            name.eq_ignore_ascii_case(app)
                || (!name.is_ascii() && name.to_lowercase() == app.to_lowercase())
        });
        !app.is_empty() && listed == (self.target == TargetMode::DuckOnly)
    }
}
