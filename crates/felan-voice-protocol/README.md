# Voice contracts and control protocol

This crate ports `original/apps/felan/src/voice/contracts.ts` into `types` and
`ports`, and `original/apps/felan/src/voice/control/protocol.ts` into `control`.
`limits` names the control and engine bounds used by the voice crates.
The native helper's private stdio protocol is not part of this crate.

## Public API

`types` exports the settings, commands, status, choices, captions, session data,
transcript, router and peer event types. `SettingsChange::Unchanged` omits an
update field, `Clear` writes null, and `Set` writes its value.
`VoiceLanguage` is local to this crate. Engine request and router types are
also local and do not depend on the session protocol's evolving voice types.
The runtime adapter must convert them to the host RPC types.

`ports` exports `VoiceSessions`, `VoiceBroker`, `AudioPeer`, `MediaFactory`,
`KeyMonitor`, `Clock` and `VoiceEngineHandle`. Each trait is object safe and
requires `Send + Sync`. Async operations return `VoiceResult`, except session
tool execution, which returns its error as output text. Implementations must
observe the supplied `Cancellation` while awaiting session or broker work.
Cancellation stops waiting and does not imply that a remote mutation stopped.
`Cancellation` clones share a one-way cancellation flag. `cancelled` does not
miss cancellation before subscription. It does not own or abort spawned tasks.

Callbacks receive owned event values. Retain the returned `Subscription` to
keep listening. Dropping it removes the listener. Subscribe to `AudioPeerEvent`
for data, state and playback, and `KeyMonitorEvent` for key and availability
changes. Implementations should invoke listeners outside their internal locks.
`MediaFactory::create_peer` creates one call's peer. The runtime starts a
`KeyMonitor` separately and injects it into the engine.

`Clock::now` returns monotonic elapsed time against an implementation-defined
origin. `sleep_until` uses that same origin. Scripted clocks can resolve
sleepers without waiting on the wall clock.

`control::decode_frame` reads one payload without LF and returns untrusted
JSON. `encode_frame` appends LF. `FrameDecoder::push` handles arbitrary chunk
boundaries and invokes its callback in wire order. A failure poisons the decoder.
A partial payload at EOF is ignored, as in the original. `read_hello`,
`read_command` and `read_status` check schemas. `validate_command` returns the
original error text. Status readers default missing `settings.updates` to
`immediate`. Raw value writers retain input property order. Typed writers use
Rust declaration order. `write_disposition` implements outgoing queue limits;
the transport must perform the returned write, destroy or ignore action.

The runtime constructs its own build identity and supplies it to `engine_hello`.
`supports_window_commands` preserves the version-one `-window` suffix check.
No crate code inspects a JavaScript module mtime or a token.

## Recording and checks

From the repository root, record with Node 22.23.4 against the built original.
The recorder uses in-memory fake sockets. It starts no service and reads no
credentials. It writes deterministic inputs and original results to
`tests/cases.json`. Large outputs use byte counts and FNV-1a digests.

```sh
node crates/felan-voice-protocol/tests/record.mjs
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo1
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
export CARGO=/opt/homebrew/bin/cargo FELAN_COMPARE_SLOT=6
cargo-fmt fmt -p felan-voice-protocol -- --check
cargo-clippy clippy --locked -p felan-voice-protocol --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-protocol --no-fail-fast
node migration/tools/verify/run.mjs fast
```

Replay tests use only the recording and Rust. They need no Node installation.

## Incompatibilities

`tests/json-gaps.json` records three inputs accepted by the original's
`JSON.parse` but rejected by `felan_json::parse`. They contain an unpaired
surrogate, a number outside the finite f64 range, or 130 nested arrays.
The ordinary replay corpus does not count them as matches. A separate test
checks that each remains an explicit difference rather than silently accepting
changed text. Resolving these needs changes in the shared JSON representation
or parser, outside this crate's ownership.
