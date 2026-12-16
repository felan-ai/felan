# Voice configuration and dispatch checks

`config.json` comes from the built original's configuration provider. It records
11 save, read, replacement, scoped-refusal and clear steps. Run this command
from the repository root with Node 22.23.4 to record it again.

```sh
export FELAN_COMPARE_SLOT=7
node crates/felan-daemon/tests/voice/record-config.mjs
```

The recorder uses a fresh directory under `/tmp` and removes it on exit.
`global_voice_configuration_matches_recorded_provider_cases` replays the saved
steps against the Rust provider and checks the settings file after every step.
It also checks refusal of session voice overrides.

`voice_dispatch_is_optional_fresh_validated_and_cancelled_on_disconnect` uses
Unix socket pairs. It checks hello eligibility, calls before hello, repeated
connect and route IDs, absence of durable request rows, bounded sanitized
errors, invalid service results and connection cancellation for all three
voice operations. Synchronization uses notifications and cancellation tokens,
not sleeps.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k58
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
export CARGO=/opt/homebrew/bin/cargo
/opt/homebrew/bin/cargo nextest run --locked -p felan-daemon --no-fail-fast
```

The concrete provider replay and its recorder are in `../host_voice/`.
The original and release-daemon session comparisons are in
`migration/session-cases/k58/`.
