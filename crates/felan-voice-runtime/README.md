# Voice runtime

This crate owns the Unix Voice control listener and the process that composes the engine, session client and media driver. It does not own credentials, terminal rendering or command-line dispatch. The wire codec remains in `felan-voice-protocol`. Ownership and endpoint checks are independent of engine composition and settings persistence.

## Use

Construct `endpoint::ControlTarget` with the configuration root of the selected daemon and the caller's build identity. The build identity must end in `-window` to advertise window-focus and key-cancel support. Use the same identity for the owner and its clients. An idle owner with another identity receives shutdown before attachment reports that no owner exists. An active call keeps its existing owner.

`connect_control` returns an optional `Arc<RemoteVoiceEngine>`. It implements `VoiceEngineHandle`. Its `lost` cancellation settles after the final off status on unexpected disconnection. Closing the handle deliberately does not settle `lost`. Keep subscriptions alive for as long as their callbacks are needed.

`serve_control` takes an `Arc<dyn VoiceEngineHandle>` and a target. Its result exposes the ready-client count, a watch receiver for current counts, synchronous `on_clients` subscriptions for every count change, and asynchronous `close`. Call `close` to wait for connection cleanup and ownership release. Dropping a server requests that cleanup without waiting. The directory is owner-only. The listener claim uses an atomic rename of a nonempty directory and reclaims only an observed token whose process no longer exists.

`ensure_engine` takes the target and a caller-supplied `control::Launcher`. The launcher receives the absolute agent directory and an already checked, append-only log file. It must start the caller's executable in a detached owner mode, pass the caller's arguments without a shell, set `FELAN_AGENT_DIR`, ignore standard input, and direct both output streams to the supplied log. The runtime deliberately does not choose executable arguments or provide a partially detached process launcher. Readiness retries discover a listener that another process creates. They do not imitate engine timing.

`run_voice` takes `RunVoiceOptions` and an optional frontend callback. The caller supplies session-client options, helper executable and internal-mode arguments, the control target and working directory. The runtime forces the client kind to headless and advertises `VOICE_INTERACTION_KINDS`. It connects and closes that client. Foreground mode requires a frontend. The frontend receives a control handle and cancellation, including when this process owns the engine. Background mode expires after five minutes with no ready control clients and an off engine. The timeout resets when either condition stops holding. SIGINT and SIGTERM cancel the lifetime.

`run::run_composed` accepts injectable daemon, media, engine and clock adapters for offline composition tests. Its `RunConfig` excludes process-launch options. `settings::DaemonSettingsStore` reads and replaces global `voice` configuration through the daemon. Its additive `save_value` method and `apply_voice_settings_update_value` accept JSON settings before language validation. They check model existence, model availability and voice compatibility before language, as the original does. The typed update API remains available. The JSON path still rejects malformed model, voice and update-delivery shapes instead of letting an unchecked JavaScript object become invalid persisted configuration; the control codec already rejects those shapes. `new_for` and `run_composed_for_platform` accept an explicit platform for settings defaults in portable replay; they do not change the native control transport. `broker::DaemonVoiceBroker` validates local engine requests against the session protocol before dispatch. The session client supplies distinct UUIDv7 IDs for connect mutations.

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
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo7b
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-voice-protocol -p felan-voice-runtime --check
cargo-clippy clippy --locked -p felan-voice-protocol -p felan-voice-runtime --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-protocol -p felan-voice-runtime --features migration --no-fail-fast --test-threads 2
export FELAN_COMPARE_SLOT=6
node migration/tools/verify/run.mjs fast
```

## Differences and limits

The caller supplies the build identity rather than deriving it from the JavaScript module's file time. A user with mismatched caller identities can therefore replace an idle owner even when both executables have the same version. The launcher starts the caller's executable rather than Node with `FELAN_CLI`. Neither change alters protocol version 1.

Cancellation carries the first abort reason through `cancel_with_reason` and `reason`. Calling `cancel` still supplies `This operation was aborted`. Broker cancellation returns the reason, including `Call ended`, and stops the wait without cancelling the daemon request.

Control and process composition compile on Unix only. This crate does not implement Windows named pipes or claim Windows isolation. `voice_endpoint_for` computes all platform endpoint vectors without opening a platform-specific transport. Both ownership errors, `file` and `symlink`, reach the user through the owner's error log, so both now retain Node's `ENOTDIR` rename message, source path and destination path. Other operating-system errors outside the recordings can still differ in wording.

Tokio signal registration is process-wide and cannot restore the operating system's default SIGINT and SIGTERM handlers after `run_voice` returns. Foreground `felan voice` and the detached background owner both exit afterward, so no later work observes that change; an embedding process that continues must use `run_composed` with caller-driven cancellation instead.

No check exercises physical microphone or speaker devices, Accessibility permission, live speech services, a real detached owner, or the production daemon.

All 163 recorded cases replay on Unix. This includes the startup race, both non-native main defaults, all 23 endpoint vectors and both ownership filesystem errors. Non-native main cases select platform-specific settings but use the native Unix listener and mocked media. No recorded case requires a Windows named-pipe transport. Replay compares application requests, commands, settings and cleanup effects. It excludes mocked factory construction and terminal-wrapper bookkeeping, which are not calls made by the composed Rust implementation. Idle replay checks every recorded clock step, checkpoint and error, not the complete mocked process log.

Background status and client-count callbacks update idle expiry synchronously for every transition. Notification wakes the owner after those updates and cannot coalesce the activity or its errors. The recorded `transient-call`, `transient-clients` and `transient-errors` bursts run without polling the owner between their events.
