# VoiceDuck

Quiet selected Windows apps while you dictate or use push-to-talk. Hold a key,
tap to toggle, or require a double tap. VoiceDuck adjusts individual playback
sessions and leaves the system master volume alone.

**No audio capture, keystroke logging or telemetry.** VoiceDuck runs locally.
It supplies the audio control. Your dictation app handles speech recognition.

## Quick start

Build with stable Rust on Windows. Run these commands from the repository root
in PowerShell. A prebuilt executable accepts the same commands.

```powershell
cargo build --release --locked
$vd = ".\target\release\voiceduck.exe"
& $vd init-config
& $vd check-config
& $vd --list-sessions
& $vd --dry-run
& $vd
```

Edit `voiceduck.toml` before starting the listener. Replace the example exclusion
with the executable name shown for your voice app. The default is **hold F8
for 140 ms**. Release to fade back in. Press **Ctrl+C** to restore and quit.
The hook passes keys through, so pick a key compatible with your other apps.

- `init-config` creates a file in the current directory and refuses to overwrite it.
  Add `--config PATH` to select a different file.
- `--list-sessions` prints readable app basenames, mute state, volume and route hints.
  `--dry-run` adds the configured selection and exits. Both are read-only.
- `recover` retries outstanding restores without needing the config. It returns
  a failure status if any instance remains unavailable. Only one writer can run
  per Windows user.

## Configuration

The [starter TOML](voiceduck.example.toml) contains every setting. For example,
to keep two media apps at 15% of their own volume while you hold a modifier,
use this complete file.

```toml
hotkey = "left_alt"
mode = "hold_with_chord_guard"
hold_ms = 180
double_tap_ms = 0
target = "duck_only"
apps = ["music-player.exe", "browser.exe"]
duck_percent = 15
fade_out_ms = 60
fade_in_ms = 280
curve = "ease_out"
bluetooth_settle_ms = 650
```

| Setting | Behavior |
| --- | --- |
| `hotkey` | One physical key. F1–F24, A–Z, 0–9, `space`, `caps_lock`, `pause`, `scroll_lock`, or `left_` / `right_` followed by `alt`, `ctrl`, `shift` or `win`. Names ignore ASCII case. |
| `mode`, `hold_ms` | `hold` activates after the threshold. `hold_with_chord_guard` latches a second key until release. An Alt+Tab chord before the threshold never ducks. A later chord immediately cancels an active hold. |
| `double_tap_ms` | In `toggle` mode zero switches on each distinct press. A positive window requires two presses, with a release in between. Auto-repeat is ignored. |
| `target`, `apps` | `duck_all_except` excludes listed apps. `duck_only` requires at least one match in the configured list. Use exact, case-insensitive executable basenames, without paths or wildcards. |
| `duck_percent` | 0 sets the session mute bit. 1–99 scales the starting volume. At 15%, a 60% session goes to 9%. 100 leaves everything alone. |
| `fade_out_ms`, `fade_in_ms`, `curve` | Independent durations. Choose `linear` or quadratic `ease_out`. Zero makes the corresponding change immediate. |
| `bluetooth_settle_ms` | Wait for a stable Bluetooth render profile before fading back in. Zero disables the wait. Ordinary speakers skip it. |

All durations are integer milliseconds from 0 to 60,000. Restart the listener
after editing the file. Unknown keys and invalid values fail validation.

## How it works

```mermaid
flowchart LR
    H[Windows keyboard hook] -->|trigger or chord| E
    C[Monotonic clock] --> E
    D[Render endpoint notifications] -->|invalidate route| E
    E[voiceduck-core] <-->|snapshot and guarded changes| A[WASAPI sessions]
    E <-->|write-ahead records| J[Local recovery file]
    W[Recovery helper] -->|parent pipe closed| E
```

The [core library](voiceduck-core/src/lib.rs) has no Windows dependency. Implement
`AudioBackend`, `Clock`, `DeviceObserver` and `RecoveryStore` to embed it. Construct
`Engine::open` with a validated config and store. Call `restore` on startup,
feed key transitions and periodic `Input::Tick` events to `step`, then call
`restore` again on shutdown. The [offline tests](tests/engine.rs) show adapters,
failure injection and process restarts.

**Ownership.** The Windows adapter scans active render endpoints, refreshing
session membership about every 200 ms while ducking and on device events.
It skips system sounds, unreadable processes, itself, silent sessions and
pre-existing mutes. It can pick up players launched during a hold. Each change
is scoped to an endpoint and a session instance. It never transfers a saved
volume to a replacement instance by PID or app name.

**Manual changes.** The engine tracks volume and mute separately. If a mixer
edit is observed, VoiceDuck leaves the edited field alone, undoes its remaining
change and skips that session for the rest of the gesture. The adapter rechecks
the mixer before each setter. A fade starts from the current level, stays within
the captured volume and applies attenuation before clearing mute.

**Crash recovery.** Before a new change, VoiceDuck flushes a temporary snapshot
and replaces `%LOCALAPPDATA%\VoiceDuck\recovery-v1.json`. A record contains
fingerprints of the endpoint and session instance plus original, last and pending
levels. No app paths or names are stored. The pending state covers a crash between
the two mixer calls. A successful frame removes completed records. Pure restores
can proceed even if the disk is full.

A second copy of the executable waits on a private pipe. An unexpected close
triggers bounded recovery attempts. If Windows terminates both processes, the
next launch or `voiceduck recover` retries. An offline instance stays pending
until it returns or the backend confirms expiration. The journal can retain a
record for an instance that never returns.

## Verification

Measured on 64-bit Windows (build 26300), Rust 1.100.1, MSVC target, release
profile with warnings denied. The executable was **840,192 bytes** without debug
symbols. These measurements cover the local build and simulated mixer.

### One million simulated events

[The deterministic replay](tests/state_machine_stress.rs) used seed
`0x9f4a7c1551a72026` and ten configurations of 100,000 events each. It kept an
independent unducked mixer, checked every proposed write and compared all live
sessions with that mixer or their journal records after every event.

| Observed in the release run | Count |
| --- | ---: |
| Events / simulated writes | 1,000,000 / 245,187 |
| Manual edits / edits to owned sessions | 100,262 / 18,919 |
| Sessions arriving during a duck | 15,937 |
| Default output change notifications | 50,245 |
| Hands-free to stereo transitions | 23,475 |
| Simulated restarts / restarts with outstanding changes | 49,814 / 19,522 |
| Recovered session records | 45,997 |
| Volume overshoots / overwritten manual edits | 0 / 0 |
| Unowned writes / stuck sessions after restart | 0 / 0 |

### First triggered frame

[The benchmark](examples/bench_engine.rs) measures one triggered `Engine::step`
with every simulated session eligible, an immediate 15% soft duck and a fresh
in-memory journal. It includes snapshot cloning, matching, both journal updates
and simulated writes. Each row uses 200 warm-ups and 2,000 measured samples.
Percentiles use nearest rank. All figures are **nanoseconds**.

| Sessions | P50 | P95 | P99 |
| ---: | ---: | ---: | ---: |
| 1 | 400 | 600 | 1,600 |
| 10 | 2,800 | 3,300 | 5,100 |
| 100 | 17,000 | 43,400 | 78,700 |
| 1,000 | 248,100 | 601,900 | 829,600 |

P99 was **0.0787 ms** at 100 sessions and **0.8296 ms** at 1,000. The respective
targets were 1 ms and 10 ms. Actual key-to-audio time also includes the configured
threshold, hook scheduling, WASAPI, disk flushes, fade time and driver buffering.

```powershell
$env:RUSTFLAGS = "-D warnings"
cargo fmt --all -- --check
cargo check --all-targets
cargo build --release
cargo test --all-targets
cargo test --all-targets --release -- --nocapture
cargo run --release --example bench_engine
(Get-Item .\target\release\voiceduck.exe).Length
```

## Windows and Bluetooth limits

- The hook inspects key transitions in memory. Only a trigger press, release or
  chord flag reaches the engine. It does not suppress keys, record typed text
  or transmit data. Injected key events are ignored. Secure desktops and elevated
  apps may affect delivery.
- Bluetooth detection uses service and device identifiers, render channel count
  and endpoint notifications. Hands-free mode (HFP) can outlast dictation.
  A change can pause a fade until stereo (A2DP) settles. Waiting is capped at
  four seconds plus the configured delay. Unified endpoints, LE Audio, missing
  metadata and vendor-specific drivers can obscure switches or make mono/stereo
  hints inaccurate. A new session instance has its own identity.
- WASAPI has no atomic compare-and-set for these two fields. A change arriving
  between the final read and setter, a change back to the exact expected value,
  or a manual value identical to an interrupted pending write can be indistinguishable.
  Drivers that quantize volume may cause VoiceDuck to relinquish a session early.
- Automated tests require no audio hardware. Local Windows checks enumerated
  playback sessions read-only. Real headset transitions, live hotkeys and changes
  to other apps' audio still need device-specific testing.

## License

[MIT](LICENSE) © 2026 MINIlaolao
