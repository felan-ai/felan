# Voice engine

The engine takes the sessions, broker, media factory, optional key monitor and monotonic clock through `felan-voice-protocol` traits. It does not open devices, sockets, credentials or session stores. Call `create_voice_engine` inside a Tokio runtime, then use the returned `VoiceEngineHandle`. `barrier` acknowledges commands already in the actor queue. It does not wait for outstanding broker or media operations.

`SettingsStore` is an optional application adapter. It loads resolved settings, validates and saves updates, and supplies choices. Without it, settings commands report the original unsupported-settings error. A supplied key monitor is an existing port instance. The engine arms it only for `right-option` while the window has focus and closes it when disabled or at shutdown. Re-enabling a closed monitor needs an adapter whose `arm` can restart it. The original creates a new monitor through a factory, but the injected protocol port is an instance. A factory adapter is still needed for a terminal monitor that cannot restart. Platform selection and permission acquisition belong to the adapter.

One actor owns call state. Async operations return generation-tagged completions. A lifecycle lock prevents a new peer from being created until the previous peer closes. The command and callback queue has 256 entries. Overflow ends the active attempt instead of dropping a key release silently. Delegations have eight waiting requests, at most 4,096 identities per attempt, six router steps, four remembered exchanges, and a 60-second deadline that includes queue time. A session tool has a 30-second deadline. Every deadline uses the injected clock.

## Source mapping

The source files are under `original/apps/felan/src/voice/engine/` at the commit in `migration/ORIGINAL`.

| Original | Rust |
| --- | --- |
| `index.ts` | `src/engine.rs` |
| `gesture.ts` | `src/gesture.rs` |
| `captions.ts` | `src/captions.rs` |
| `conversation.ts` | `src/conversation.rs` |
| `delegation.ts` | `src/delegation.rs` and the actor's queue |
| `instructions.ts` | `src/instructions.rs` |
| `protocol.ts` | `src/protocol.rs` |
| `speech.ts` | `src/speech.rs` |
| `timers.ts` | `Clock` and `SystemClock` in `src/engine.rs` |

## Record and check

The recorders execute the built original with scripted peers, sessions and brokers. They need Node.js 22.23.4 and no devices, network services or credentials. Run them from the repository root. They write only fixtures in this crate.

```sh
node crates/felan-voice-engine/tests/pure-record.mjs
node crates/felan-voice-engine/tests/record-engine.mjs
node crates/felan-voice-engine/tests/record-delegation.mjs
```

Rust replays the checked-in fixtures without Node or the original checkout.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo4
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-voice-engine --check
cargo-clippy clippy --locked -p felan-voice-engine --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-engine --no-fail-fast --test-threads 2
export FELAN_COMPARE_SLOT=8
node migration/tools/verify/run.mjs fast
```

The recorder names and fixture metadata identify the scripts and original commit. A JavaScript UTF-16 limit can split a surrogate pair. Rust replaces that unrepresentable trailing surrogate with U+FFFD. Ordinary Unicode strings, UTF-8 byte budgets and JSON escaping have recorded coverage. Status notifications follow actor turns rather than JavaScript's zero-millisecond timer coalescing. Compare named snapshots and ordered effects, not notification counts.

The fixtures contain 171 pure-component cases, 72 delegation cases and 21 engine scripts. The engine scripts contain 394 ordered effects and 71 named status checkpoints. The migration feature also runs a recorder-reproduction test.
