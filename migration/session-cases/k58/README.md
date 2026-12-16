# Voice daemon recordings

These files record the built original at the commit in `migration/ORIGINAL`.
Expected JSON comes only from executing that original under Node 22.23.4.
No expected values were entered by hand.

## Record and check the original

Run these commands from the Rust repository root. They overwrite only this
new directory's expected JSON when the command is `record`.

```sh
export FELAN_COMPARE_SLOT=8
node migration/session-cases/k58/run.mjs record
node migration/session-cases/k58/provider-run.mjs record
node migration/session-cases/k58/run.mjs check-original
node migration/session-cases/k58/provider-run.mjs check-original
```

The session recorder starts two original daemons and checks 20 cases. It checks
the voice operation list with and without a voice service, a refused project
write, global save, whole-object replacement, clear, global and project reads,
and the settings file after each change. An unrelated saved property must
survive. The saved objects cover `language: bg` and both update modes.

The concrete original voice provider uses synthetic credentials and a scripted
model runtime. A loopback HTTP server receives two speech requests and two
router requests. Repeated request IDs must produce fresh calls. The recorder
checks that neither repeated request ID appears in any control-store table.
It checks the speech authentication headers locally but never records their
values. It also checks the captured results and daemon logs for the synthetic
token and account ID.

The provider recorder checks 21 cases without starting a daemon. They cover
signed-in and signed-out availability, default voice, unknown model and voice,
HTTP status errors, transport errors, malformed and oversized answers, token
echoes, missing authentication, routing, safe router failure, and provider-level
refusal of project, session and session-override voice settings.

## Check Rust configuration with a normal daemon

A built debug binary is enough. This command does not build anything.

```sh
export FELAN_COMPARE_SLOT=8
node migration/session-cases/k58/run.mjs check-rust-config /tmp/felan-rust-target/k58/debug/felan-daemon
```

The command compares 11 configuration cases with the original recording. It
makes no voice calls and does not compare the hello operation list. The release
binary can replace the debug binary in this command.

## Check all Rust session cases

The full comparison uses `crates/felan-daemon/examples/k58_voice_fixture.rs`.
The example wraps the local session-runtime provider. It replaces host model
discovery and the optional voice service without replacing configuration or
session dispatch. Connect and route use the concrete `LocalHostVoice` provider.
The regular daemon cannot supply the synthetic model runtime or omit its local
voice service. The slot 8 helper below builds an adapter without manifest changes.

```sh
export FELAN_COMPARE_SLOT=8
node migration/session-cases/k58/run.mjs check-rust /tmp/felan-rust-target/k58b/release/examples/k58b_voice_fixture
```

The fixture takes the normal serialized isolated target and `--host-config`
arguments. It publishes normal readiness on descriptor 3 and waits for the
parent's acknowledgment. It serves the ordinary session protocol socket and
stops on SIGTERM. The fixture must not build or start another daemon.

The runner supplies these fixture inputs:

- `FELAN_K58_VOICE` is `absent` or `present`. Omit the host voice service when it
  is `absent`. Use the concrete local voice provider when it is `present`.
- `FELAN_K58_ORIGIN` is a dynamically assigned `http://127.0.0.1:<port>` origin.
  Supply the equivalent of `fixtureModels` in `fixture.mjs`. Its synthetic
  credential uses a base URL of `<origin>/backend///`. Never use real auth.
- Model availability returns `gpt-6.1-sol` with provider `openai-codex` and API
  `openai-codex-responses`. Subscription availability is true.
- Text completion posts `{model, context, options}` to `<origin>/router`.
  `options` contains only `reasoning` and `maxTokens`. Decode the returned
  assistant message and return it through the model runtime.
- `FELAN_K58_ROOT` names the fresh fixture root. The serialized target, HOME,
  agent directory, settings and host configuration all stay inside this root.

A compatible fixture checks all 20 recorded session cases. The separate 21-case
provider recording does not yet have a Rust runner.

## Isolation and compared fields

Each daemon runs under a fresh `/tmp/felan-k58-slot8-*` directory with an
explicit isolated target, a fresh HOME and agent directory, and an allowlisted
environment. PATH starts with `claude` and `agy` stand-ins. Dependency installs
are denied. The original loader blocks fetch outside the one loopback origin,
replaces credential storage with an empty in-memory service, avoids reading an
agent `.env`, and restricts target resolution to this one isolated target.
It does not edit the original on disk. Cleanup stops the child and removes its
root on success or failure. No shared comparison tool or catalog is changed.

The hello comparison selects only `host.voice.*` operations. Configuration
reads select voice settings and `cacheWarming`. Configuration write results,
voice results, errors and persisted settings compare without field removal.
HTTP captures omit transport-generated headers and credential headers. Router
message timestamps become `<clock>`. Request IDs contain the current timestamp
because mutation admission requires a current UUIDv7. They are not recorded,
but the actual IDs are checked against the control store. No other fields are
normalized.

One original daemon startup exited with code 1 during verification. Its cause
was not captured. The runner now includes runtime diagnostics on failure, and
the original loader prints the caught startup exception. The runner does not
retry. A subsequent original check matched all 20 session cases.

No cargo build, format, lint, shared `fast`, or shared `affected` check belongs
to this recorder's run. The coordinating task owns those checks.

## Checks completed

Node 22.23.4 recorded and matched all 20 session cases and all 21 provider cases.
The debug daemon at `/tmp/felan-rust-target/k58/debug/felan-daemon` matched all
11 configuration cases. `node --check` passed for all four JavaScript files.
The release Rust fixture matched all 20 session cases. The separate 51-case
concrete-provider replay in `crates/felan-daemon/tests/host_voice.rs` also passed.
No fixture directories or daemon processes remained after these checks.

## Flooded voice connection

The separate `flood-expected.json` recording preserves `expected.json` and
`provider-expected.json`. Run every command with slot 8 and Node 22.23.4.
Build the slot 8 adapter with the helper below.

```sh
export FELAN_COMPARE_SLOT=8
node migration/session-cases/k58/run.mjs record-flood
node migration/session-cases/k58/run.mjs check-original-flood
node migration/session-cases/k58/run.mjs check-rust-flood /tmp/felan-rust-target/k58b/release/examples/k58b_voice_fixture
```

The eight cases use the same isolated daemon, synthetic credentials and loopback
HTTP stand-in as the existing session recordings. The first connect waits at
the HTTP server while a configuration read succeeds on the same connection.
Then 62 more connects reach the HTTP server and wait there. A promise resolves
only when all 63 bodies have arrived. No sleep controls admission or release.
The original's `inflightRequests` limit is 64, with one slot reserved for safety
operations, so the 63 held requests fill non-safety capacity.

The client sends 130 further connects before releasing any response. Every one
must return the same recorded `request_capacity` rejection. The recording keeps
one rejection plus the count after the script checks equality for every
response. A configuration read at full capacity returns that rejection too.
Only then does the HTTP server release all 63 held calls. The script checks
every connect result against the first and records the count and that result.
A configuration read and another connect must then succeed on the same socket.
Exactly 64 HTTP calls reach the stand-in. The rejected calls never reach HTTP.

The recorded rejection is `request_capacity`, with message
`Operation unavailable or rejected.` and `retryable: false`. All 63 released
calls return `answer: "v=0\r\ns=synthetic answer\r\n"`.
The wall-clock timeouts only fail stalled fixtures. They do not release calls.

## Failed subscription check

`availability-run.mjs` imports the concrete original provider with an injected
model runtime in a fresh isolated directory. It records both an Error and a
non-Error thrown by `isUsingSubscription`. The injected failures contain
synthetic credential details. Neither recording may expose those details.
No daemon starts and every HTTP request is forbidden in this script.

```sh
export FELAN_COMPARE_SLOT=8
node migration/session-cases/k58/availability-run.mjs record
node migration/session-cases/k58/availability-run.mjs check-original
```

Both cases in `availability-expected.json` call `isUsingSubscription` with
`openai-codex` and throw `GPT-Live availability could not be checked.`. These
cases document the original. They do not claim a match with the Rust boolean
subscription interface. The coordinating task owns the Rust interface decision
and the separate controlled-clock route timeout replay.

The original checks matched eight flood cases and two failed-availability
cases under Node 22.23.4. The unchanged recordings still matched all 20 session
cases and all 21 provider cases. The coordinating task runs the Rust flood
comparison after it builds the release fixture.

## Build the slot 8 Rust fixture

The existing example requires slot 7 in both its environment and its isolated
root guard. Do not launch it in slot 8. This helper compiles a slot 8 adapter
under the caller's private target directory without changing the example or a
manifest. It reads Cargo's compiled dependency paths and changes only the two
slot guards in temporary source. It removes that source after compilation.

```sh
export FELAN_COMPARE_SLOT=8
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k58b
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
export CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
node migration/session-cases/k58/build-fixture.mjs
node migration/session-cases/k58/run.mjs check-rust "$CARGO_TARGET_DIR/release/examples/k58b_voice_fixture"
node migration/session-cases/k58/run.mjs check-rust-flood "$CARGO_TARGET_DIR/release/examples/k58b_voice_fixture"
```

The adapter preserves all isolation guards except their slot number. It uses
the concrete provider and the same loopback fixture as the original. The
recorded route deadline and its Rust replay live in
`crates/felan-daemon/tests/host_voice/`.
