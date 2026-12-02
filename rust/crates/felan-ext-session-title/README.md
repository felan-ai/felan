# Automatic session titles

Load `SessionTitleExtension` through `felan_extension::Runner::load`. It uses
optional `felan.models@1`. If the service is absent, it writes one debug record
and registers no hooks. It works in TUI, RPC, JSON and print modes without a UI.

The extension starts a detached title request on an eligible user turn. Named
sessions, sessions with a previous user message, and forks do not get a request.
The default host looks up text models under the current provider and passes only
`{ provider, id }` to the Models service for authorization and completion. It
prefers low-tier models and falls back to the least expensive estimated request.
The request uses at most 4,000 Unicode code points and 64 output tokens, with no
provider retries or cache retention. The default logger records metadata and
provider-reported usage. It omits prompts, titles, endpoints and raw errors.

`create_session_title_extension` accepts a `SessionTitleHost` and
`SessionTitleExtensionOptions`. The custom host can replace the prompt, choose
a provider, gate persistence or report skips and failures. With no error
reporter, the extension uses a warning notification when a context UI is
available. Retryable failures can be retried on later user turns that still
pass the prechecks, up to three attempts by default. Shutdown cancels and waits
for active work. A custom persistence gate or provider that does not return on
cancellation can delay shutdown, as in TypeScript.

`format_session_terminal_title` strips control characters, collapses whitespace
and falls back to a directory basename when no usable name is set. It accepts
both slash styles regardless of the runtime operating system.

## Verification

The Node generator loads the built TypeScript package. It runs both real
factories against fake services and records hook registration, discovery,
request data, authorization at dispatch, diagnostics, persistence, session names
and cancellation. It does not start Felan or call a model. Rust replays the
checkpoints through the real extension runner and in-memory transcripts, and
compares the JSON bytes with `felan_json`. Both sides validate and normalize
generated timestamps and UUIDv7 strings. The traces show cancellation by signal
state rather than by object identity. The deadline
cases fake the Node timer and advance Tokio's paused clock from 29,999 to
30,000 milliseconds. The live check prints a skip reason if Node or the built
TypeScript dependencies are missing. The checked-in fixtures work without Node.

```sh
# From the repository root, using the existing TypeScript build.
LC_ALL=en_US.UTF-8 LANG=en_US.UTF-8 node rust/crates/felan-ext-session-title/tests/generate.mjs
LC_ALL=en_US.UTF-8 LANG=en_US.UTF-8 node rust/crates/felan-ext-session-title/tests/generate.mjs --write
cd rust
export CARGO_TARGET_DIR=/tmp/felan-rust-target/X2
cargo-fmt fmt -p felan-ext-session-title -- --check
cargo-clippy clippy -p felan-ext-session-title --all-targets -- -D warnings
cargo test -p felan-ext-session-title
```

### TypeScript test map

The names in the replay column are labels in `tests/behavior.jsonl`, except where
an integration test or fixture file is named directly.

| `test/index.test.ts` | Rust replay |
| --- | --- |
| Declares Models optional and disables only titles when absent | `missing Models`, including `registration.json` |
| Ignores custom turns without consuming an attempt | `custom turn costs no attempt` |
| Runs the provider asynchronously and awaits persistence | `publication waits for persistence and ignores overlapping turn` |
| Cancels and drains provider work without publishing | `shutdown drains complete`, `shutdown drains persistence` |
| Passes endpoint-free current-model metadata | Explicit-host cases compare the complete `prepare` request, including `thinkingLevelMap`, against an input model with endpoint and headers |
| Bounds titles, including the eight Unicode and word-boundary cases | `emoji cutoff`, `astral CJK cutoff`, `lone high surrogate cutoff`, `lone low surrogate`, `at code point limit`, `word boundary at 30`, `word boundary before 30`, `trailing whitespace cutoff` |
| Selects the cheapest text model and bounds the prompt | `cost fallback and 4,000 character prompt cap` |
| Bounds the prompt on code points | `prompt cap on code points` |
| Bounds empty-title diagnostic excerpts on code points | `empty-title code-point excerpt` |
| Retries a failed title request on the next prompt | `completion retry succeeds` |
| Stops after repeated failures or permanent skips | `explicit default retry cap`, `declined preparation stops` |
| Reports skips without attempting completion | `missing current model` |
| Prefers the current low-tier model to a free medium-tier model | `prefers low tier to free medium tier` |
| Uses the host's preferred model and custom attempt limit | `host preferred model and custom retry cap` |
| Formats titles without a Pi prefix, all six inputs | `terminal_titles` replays the six inputs plus three more in `tests/terminal.jsonl` |
| Reports failures with and without a host reporter | `failure reporter present`, `failure reporter absent` |
| Suppresses abort diagnostics during shutdown | `shutdown is silent on provider abort` |

| `test/models.test.ts` | Rust replay |
| --- | --- |
| Names new roots in all four modes without consulting UI | `fresh tui`, `fresh rpc`, `fresh json`, `fresh print` |
| Does not discover or dispatch for named, resumed or forked sessions | `named`, `resumed`, `forked` |
| Prefers an eligible low-tier current model in the same provider | `preferred low tier and provider scope` |
| Does not fall back to another provider without an eligible text model | `no current-provider text models` |
| Discovers again after auth or scope changes and does not dispatch a revoked model | `revoked selection then new authorization` |
| Retries transient discovery and completion failures up to the limit | `discovery and completion retry cap` |
| Returns provider usage unchanged and logs only completion metadata | The `fresh` cases compare the entire completion record, including the response model and usage. The persistence cases compare the response value delivered to the custom host. Rust does not compare JavaScript object identity. |
| Preserves manual rename during discovery or completion | `manual rename during discovery`, `manual rename during complete` |
| Aborts and drains discovery or completion, ignoring late success | `shutdown drains discovery`, `shutdown drains complete` |

| `test/package.test.ts` | Rust replay |
| --- | --- |
| Publishes a compatible package with its license and notice | `package_license_and_attribution` compares the license and notice; npm publishing checks do not apply |
| Exposes skip reporting and endpoint-free metadata to hosts | The typed `SessionTitleHost` implementation in the replay exercises `report_skip` and accepts `TextModelInfo`, not a transport model |

## Not ported and differences

- This crate does not wire the extension into an application or provide a live
  Models service. No application, daemon or client changes are needed for the
  crate tests. The host needs to load it and bind Models to enable automatic
  titles. The low-tier selector lives in this crate because the existing
  selector is in `felan-engine`, not in a lower crate available to extensions.
- Rust uses ICU default collation for equal-cost model IDs. The TypeScript
  original lets `localeCompare` use the Node process locale. The recording fixes
  Node's locale to `en-US`. A different locale can select a different tie winner.
- The service contract uses valid UTF-8 strings and reports errors as strings.
  It cannot carry an unpaired surrogate, JavaScript exception object or DOM
  abort reason. The surrogate fixtures feed the original raw UTF-16 and replay
  its well-formed title against Rust's lossy UTF-16 decode. This checks the title
  but cannot compare a raw unpaired surrogate passed back to a host.
- Tokio may first poll detached work after the hook returns. It drops the
  deadline when the attempt settles, so a signal retained after success does
  not later observe the TypeScript timeout. While work is active, shutdown and
  the deadline cancel the same request token.
- The extension rechecks the current title after async work. `SessionAccess`
  has no atomic `set_session_name_if_missing`, so a separate writer racing
  between the last check and the write is not covered by that check. A custom
  host may provide a conditional persistence gate, as in TypeScript.
