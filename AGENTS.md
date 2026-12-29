# VoiceDuck contributors

Keep the state machine in `voiceduck-core`. It uses a monotonic clock supplied by
the caller. Windows bindings, the global hook and the file journal belong in the
CLI. Match a session by endpoint and instance. Never transfer ownership to a new
instance by executable name or process ID.

Use synthetic executable names in examples and fixtures. Do not commit mixer
dumps, personal configuration, device identifiers or recovery data. Automated
tests must work without audio hardware and must leave the real mixer alone.

Run `cargo fmt --all -- --check`, `cargo check --all-targets`, `cargo build --release`
and `cargo test --all-targets --release` with warnings denied. When the engine or
benchmark changes, repeat `cargo run --release --example bench_engine` and record
the measurement conditions with any published numbers.
