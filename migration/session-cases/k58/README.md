# Voice daemon recordings

These files record the built original at the commit in `migration/ORIGINAL`.
Expected JSON comes only from executing that original under Node 22.23.4.
No expected values were entered by hand.

## Record and check the original

Run these commands from the Rust repository root. They overwrite only this
new directory's expected JSON when the command is `record`.

```sh
export FELAN_COMPARE_SLOT=7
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
export FELAN_COMPARE_SLOT=7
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
voice service. The coordinating task builds the example without manifest changes.

```sh
export FELAN_COMPARE_SLOT=7
node migration/session-cases/k58/run.mjs check-rust /tmp/felan-rust-target/k58/release/examples/k58_voice_fixture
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

Each daemon runs under a fresh `/tmp/felan-k58-slot7-*` directory with an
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
