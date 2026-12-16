# Voice media

The native modules retain the audio and key helper source from `original/packages/voice/native/src`. They and their audio, WebRTC and key-monitor dependencies compile only on macOS. The macOS library entry points are `run_helper(reader, writer)` and `run_keys(reader, writer)`. They must run only when the caller requests their internal executable modes. Starting an audio peer or a key monitor starts a subprocess. It does not run either native entry point in the caller's process.

The process driver, its line protocol and its implementations of the voice protocol traits compile on every platform. `native_helper_available() -> bool` reports whether this build contains the native helper. It does not inspect the environment, devices or permissions. Callers must gate internal helper entry-point references with `#[cfg(target_os = "macos")]`. On Linux and Windows, callers must require an external helper through `FELAN_VOICE_HELPER` before starting Voice. The caller owns the unavailable-build message. The driver's explicit `binary_override` remains available for adapters and tests.

`driver.rs` and `driver/` port these original sources:

- `packages/voice/src/helper-process.ts`, `lines.ts` and `protocol.ts` become `driver/process.rs` and `driver/protocol.rs`.
- `packages/voice/src/index.ts` and `key-monitor.ts` become `driver.rs`.
- `apps/felan/src/voice/audio.ts` and `keys.ts` provide the adapter behavior for the protocol traits.

The native source attribution and licensing remain in `NOTICE` and `licenses/`. `LINKING.md` records the release link inspection.

## Driver API

```rust
use felan_voice_media::driver::{
    HelperCommand, ProcessAudioPeer, ProcessKeyMonitor, ProcessMediaFactory,
};

let command = HelperCommand::new(executable, audio_mode_args, key_mode_args);
let factory = ProcessMediaFactory::new(command.clone());
let audio = ProcessAudioPeer::start(command.clone()).await?;
let keys = ProcessKeyMonitor::start(command).await?;
```

The arguments are `Vec<OsString>`. The concrete audio peer implements `AudioPeer`, the factory implements `MediaFactory`, and the key monitor implements `KeyMonitor`. The caller must retain each returned `Subscription` until it no longer needs those events.

`HelperCommand.env` adds child-only environment values. `FELAN_VOICE_HELPER` chooses an external helper instead of the caller's executable. External helpers receive no audio arguments or the single key argument `keys`, as in the original. `binary_override` has higher precedence and uses the caller's supplied arguments. This also lets migration tests invoke Node with its fixture path. `on_log` receives bounded stderr lines.

The concrete audio peer additionally exposes `list_devices`, `create_offer_with_devices`, `stop`, `try_set_input_muted`, `try_set_speaker_suppressed`, and `try_send`. The key monitor exposes `try_arm`. These methods return validation and transport errors. The protocol traits have void command methods, so callers that need synchronous errors must use the concrete fallible methods. The factory maps an unavailable executable to the application's platform-specific message. Concrete startup methods retain the helper package's unavailable-executable message.

Reply slots reject overlapping requests. Readiness, command, offer and connection deadlines match the original. Shutdown writes a final command, waits two seconds, sends safe SIGTERM on Unix, waits one second and then forces termination with a final one-second deadline. Unix assumes `/bin/kill` exists. The driver invokes it directly with literal arguments for SIGTERM and signal-name lookup, without a shell. Those subprocesses have bounded waits. If signal-name lookup fails, the exit error uses the signal number. Windows uses Tokio's process termination. Closing is idempotent. Dropping all handles also asks the process task to terminate and reap the child.

## Record the original

From the repository root, with the built pinned `original/` checkout and Node.js 22.23.4:

```sh
node crates/felan-voice-media/tests/record.mjs
```

The recorder imports the original built helper factories and validators. It adapts only subprocess launch, as the original `voice-helper.test.ts` does, so Node runs the unchanged `original/packages/voice/test/fixtures/helper.mjs`. It records 30 process cases, 72 parser cases and 7 line-framing cases in `tests/recording.json`. No expected result is authored by hand.

The process cases cover device enumeration and selection, muted startup, state changes, provider data, playback, recoverable helper errors, failed answers, child exit, UTF-8 byte caps, oversized and invalid events, overlapping requests, readiness and connection deadlines, key status and actions, malformed key output, duplicate readiness, missing executables, repeated close, and children that ignore shutdown. The recorder uses Node's mock timers for deadlines. Helper log process IDs become `<pid>`. The stuck key case checks its status with a normalized process ID and omits the startup status event, whose delivery before or after listener registration depends on pipe scheduling.

## Check

Ordinary Rust tests replay the parser and framing recordings without Node. The subprocess replay needs Node and the original fixture, so the test is ignored unless `migration` is enabled. No test starts the native helper, opens a device, requests a permission, contacts a service or uses credentials.

The coordinating session runs Cargo with the workspace's isolated target and offline settings:

```sh
cargo-fmt fmt -p felan-voice-media
cargo-clippy clippy --locked -p felan-voice-media --all-targets --features migration -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-media --features migration --no-fail-fast
```

Run the verification tier once after the crate checks:

```sh
export FELAN_COMPARE_SLOT=8
node migration/tools/verify/run.mjs fast
```

No session comparison or `affected` tier is part of this check.

## Limits

No test proves live microphone, speaker, Accessibility permission, WebRTC or speech-service behavior. Native audio algorithms keep their original tests, but real device checks need a person. The driver accepts valid Rust JSON strings. Like the workspace JSON parser, it cannot represent lone UTF-16 surrogate escapes or nonfinite numbers that JavaScript's JSON parser accepts. Windows cleanup and executable hiding require a Windows runner.
