# Voice sessions

This crate ports the seven files in `original/apps/felan/src/voice/sessions/`.
It implements `felan_voice_protocol::VoiceSessions` with nine session tools,
numbered question answers, speech-safe text, per-session voice framing and a
session watcher. Child sessions do not appear in the session list or overview.

`SessionIo` supplies request, attach, detach and attachment snapshots. `ClientIo`
wraps an existing `felan_client::SessionClient`; it does not connect or launch a
daemon. The caller configures that client with `VOICE_INTERACTION_KINDS` and
ordinary headless-client credentials and permissions. Voice never opts into
setup or approval interactions.

Create `Sessions` with `SessionsOptions::new(io, cwd)`. Set an optional initial
focus, a monotonic `Clock` and a wall-clock `now` function before construction.
The wall clock returns milliseconds since the epoch. Call `start` to sample
sessions and schedule a new poll 2,500 ms after each completed sample. Tools,
focus reads and watcher samples share one ordered lane. Call `close` to cancel
the timer and detach every attachment that this instance owns. Existing
attachments remain the caller's responsibility. The explicit `poll` method
supports a caller-controlled scheduler and returns its sample without starting
a timer. Subscriptions remove their listener when dropped.

## Record

Use Node.js 22.23.4 and the built checkout pinned by `migration/ORIGINAL`.
The recorder refuses a changed, unbuilt or differently pinned original. It
imports the original session functions and scripts their test client. It uses
synthetic session data and controlled time, with no daemon, credentials or
network access.

Run these commands from the repository root:

```sh
node crates/felan-voice-sessions/tests/record.mjs
node crates/felan-voice-sessions/tests/record.mjs --check
```

`session-cases.json` records initial snapshots, scripted actions, outputs and
ordered request, attach and detach effects. Each effect includes its actual
original reply. Rust checks the request before replaying that reply. The script
also records text/question vectors and the original tool definitions. If a tool
definition changes, copy only the recorded `tools` array to `src/tools.json` and
port the corresponding behavior. Never change a recorded expected result by
hand.

The recorder covers the original session-tool and watcher tests, including
stale questions, ordinary confirmations, protected interactions, partial forms,
history pages, accepted-send framing, progress deduplication and attachment
cleanup. It does not start the live-daemon arbitration fixture. Native Rust
tests cover the timer, ordered operations, close during a queued start, focus
publication, observer isolation and preservation of the last successful sample.

## Check

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo2
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
export CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-voice-sessions -- --check
cargo-clippy clippy --locked -p felan-voice-sessions --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-sessions --no-fail-fast --test-threads=2
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-sessions --features migration --no-fail-fast --test-threads=2
```

The `migration` feature enables the Node recording check. Ordinary builds and
tests need only Rust and the committed recordings.
