# Voice runtime

This crate owns the Unix Voice control listener and the process that composes the engine, session client and media driver. It does not own credentials, terminal rendering or command-line dispatch. The wire codec remains in `felan-voice-protocol`. Ownership and endpoint checks are independent of engine composition and settings persistence.

## Use

Construct `endpoint::ControlTarget` with the configuration root of the selected daemon and the caller's build identity. The build identity must end in `-window` to advertise window-focus and key-cancel support. Use the same identity for the owner and its clients. An idle owner with another identity receives shutdown before attachment reports that no owner exists. An active call keeps its existing owner.

`connect_control` returns an optional `Arc<RemoteVoiceEngine>`. It implements `VoiceEngineHandle`. Its `lost` cancellation settles after the final off status on unexpected disconnection. Closing the handle deliberately does not settle `lost`. Keep subscriptions alive for as long as their callbacks are needed.

`serve_control` takes an `Arc<dyn VoiceEngineHandle>` and a target. Its result exposes the ready-client count, a watch receiver for count changes, and asynchronous `close`. Call `close` to wait for connection cleanup and ownership release. Dropping a server requests that cleanup without waiting. The directory is owner-only. The listener claim uses an atomic rename of a nonempty directory and reclaims only an observed token whose process no longer exists.

`ensure_engine` takes the target and a caller-supplied `control::Launcher`. The launcher receives the absolute agent directory and an already checked, append-only log file. It must start the caller's executable in a detached owner mode, pass the caller's arguments without a shell, set `FELAN_AGENT_DIR`, ignore standard input, and direct both output streams to the supplied log. The runtime deliberately does not choose executable arguments or provide a partially detached process launcher. Readiness retries discover a listener that another process creates. They do not imitate engine timing.

`run_voice` takes `RunVoiceOptions` and an optional frontend callback. The caller supplies session-client options, helper executable and internal-mode arguments, the control target and working directory. The runtime forces the client kind to headless and advertises `VOICE_INTERACTION_KINDS`. It connects and closes that client. Foreground mode requires a frontend. The frontend receives a control handle and cancellation, including when this process owns the engine. Background mode expires after five minutes with no ready control clients and an off engine. The timeout resets when either condition stops holding. SIGINT and SIGTERM cancel the lifetime.

`run::run_composed` accepts injectable daemon, media, engine and clock adapters for offline composition tests. Its `RunConfig` excludes process-launch options. `settings::DaemonSettingsStore` reads and replaces global `voice` configuration through the daemon. `broker::DaemonVoiceBroker` validates local engine requests against the session protocol before dispatch. The session client supplies distinct UUIDv7 IDs for connect mutations.

`keys::RestartableKeys` serializes monitor creation, arm changes and close. A later arm can create another monitor after close. Its enabled state follows engine settings, so focus changes while right Option is disabled do not start a helper. `FELAN_VOICE_HELPER` retains the media driver's executable override behavior. Builds without the native helper reject native media creation unless the caller or environment supplies an external helper.

The frontend should call `terminal_focus::observe_terminal_focus` before its terminal library consumes input. It reports exact focus sequences and returns the original input unchanged. The crate has no terminal dependency.

## Source mapping

All original paths below start at `original/apps/felan/src/voice/`.

| Original | Rust |
| --- | --- |
| `control/client.ts` | `src/control/client.rs` |
| `control/endpoint.ts` | `src/endpoint.rs` |
| `control/ensure.ts` | `src/control/ensure.rs` |
| `control/ownership.ts` | `src/ownership.rs` |
| `control/server.ts` | `src/control/server.rs` and `src/control/transport.rs` |
| `main.ts` | `src/run.rs` and `src/keys.rs` |
| `settings.ts` | `src/settings.rs` |
| `broker.ts` | `src/broker.rs` |
| `terminal-focus.ts` | `src/terminal_focus.rs` |

## Record and check

The recorder needs Node.js 22.23.4 and the built checkout at `migration/ORIGINAL`. It imports that checkout through `original/`, replaces application factories in memory, and uses fresh temporary directories for real sockets. It never starts a daemon, media helper or detached owner. It writes only the checked-in cases beside the recorder. Run it from the repository root.

```sh
node crates/felan-voice-runtime/tests/record.mjs
```

Rust replays the checked-in cases without Node. Original-only reproduction checks, if enabled, belong to the `migration` feature.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo7
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-voice-runtime --check
cargo-clippy clippy --locked -p felan-voice-runtime --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-runtime --no-fail-fast --test-threads 2
export FELAN_COMPARE_SLOT=6
node migration/tools/verify/run.mjs fast
```

## Differences and limits

The caller supplies the build identity rather than deriving it from the JavaScript module's file time. A user with mismatched caller identities can therefore replace an idle owner even when both executables have the same version. The launcher starts the caller's executable rather than Node with `FELAN_CLI`. Neither change alters protocol version 1.

The local cancellation contract carries no reason. Broker cancellation therefore returns `This operation was aborted`, even when the original's AbortSignal carried a custom message such as `Call ended`. Cancellation still stops the wait without cancelling the daemon request. Invalid-language settings cannot inhabit the typed update and fail at deserialization instead of at the settings function.

Control and process composition currently compile on Unix only. This crate does not implement Windows named pipes or claim Windows isolation. Operating-system error text can differ from Node's error text. Tokio signal registration is process-wide and cannot restore the operating system's default handler after this function returns. An embedding caller can instead drive the cancellation passed to `run_composed`.

No check exercises physical microphone or speaker devices, Accessibility permission, live speech services, a real detached owner, or the production daemon.

Replay compares application requests, commands, settings and cleanup effects. It excludes mocked factory construction and terminal-wrapper bookkeeping, which are not calls made by the composed Rust implementation. The separate idle replay checks every recorded clock step, checkpoint and error, not the complete mocked process log. The startup-race main script and two non-native main scripts are not replayed. Native socket tests cover simultaneous owners separately. Fourteen non-native endpoint vectors and the exact Node error strings for ownership `file` and `symlink` are also outside replay.

Background status and client-count observers currently read the latest values after notification. A transient active status or connection that starts and ends between observer polls can therefore fail to reset idle expiry. Intermediate errors can also be coalesced. The original background callbacks check each transition synchronously. The controlled-clock test covers transitions with explicit barriers, not this coalescing case.
