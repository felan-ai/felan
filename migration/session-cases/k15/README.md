# Codemode session scenario

The scenario uses `host.k15.json`, a loopback model, an isolated daemon and a fixture file. It asks the daemon to run a script that awaits `tools.read`. The recorder asserts that the tool result reaches the model and the transcript records a successful nested call. It does not use a real provider or a real agent directory.

From the repository root, use Node 22.23.4 and the existing TypeScript build:

```sh
node migration/session-cases/k15/record.mjs record --daemon ts
```

The recorder writes a reference only if two TypeScript runs agree under the existing session comparison. For a comparison before a stable reference exists, build the release daemon and run:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k15 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo build --release -p felan-daemon-bin
node migration/session-cases/k15/record.mjs probe --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```

`probe` runs both daemons and prints comparison failures without writing a recording. After recording, replace `probe` with `compare` to check the release daemon against the recorded reference.

No reference exists yet. The session comparison only replaces integer `durationMs` values. Codemode also publishes fractional `durationMs` in `details.calls` and a rounded `Wall time` line in its text. Both values can change between TypeScript runs.
