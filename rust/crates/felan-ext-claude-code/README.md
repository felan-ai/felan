# Claude Code provider

`ClaudeCodeExtension::default()` registers `/claude-code` with `status` and `install` completions. It does not register a model tool. When agent storage contains a usable managed SDK, the extension asks Claude Code which models the account can use. It registers their intersection with the bundled catalog under the `claude-code` provider and API. If inspection or discovery fails, the command stays available. Activation never installs a package.

## Host requirements

- Keep the extension instance for the lifetime of the provider. Load `extension.worker_for(&runtime)` in a worker that uses the same runtime `Arc`. The worker registers only the provider hooks. They handle session start, shutdown, model selection, prompt capture at `before_agent_start`, `agent_start` and `turn_start`, and mirror invalidation after `session_compact` or `session_tree`. The before-compact and before-tree hooks identify summary calls. They do not perform compaction.
- Register `ClaudeCodeExtension::host_models(config)` as the catalog for admission. The host owns credential storage and filtering this list by the presence of a `claude-code` credential. This is separate from the session's stream registration. Claude Code uses its own sign-in. `not-used` in the session registry is not a credential for the Claude API.
- Provide agent storage and `AgentRuntime::processes().start_stdio`. The runtime needs Node.js on `PATH` and a Claude Code login for real requests. The four files in `helper/` with an `.mjs` extension are embedded by `src/pipe.rs` at compile time. The runtime starts `node --input-type=module --eval <embedded source>` without a shell or a filesystem search for the helper. The helper imports an absolute ESM entry from `claude-code/agent-sdk-0.3.322/felan-claude-agent-sdk.mjs` below the runtime's agent storage root. Node must see that path and the session working directory. Non-host runtimes use a writable `claude-code/workspace` under agent storage instead of the remote workspace.
- `/claude-code install` requests `install("claude-code", signal)` on the optional `felan.runtime.dependencies` service. The local host owns approval and cancellation. After approval, it can call `ClaudeCodeExtension::install(runtime, on_status)`. Installation requires macOS or Linux, a host runtime with `exec`, writable agent storage and file move support. It runs `npm --version`, then `npm ci --ignore-scripts --no-audit --no-fund` in a staging directory with the pinned lockfile. It verifies the platform binary and packages before promotion. Remote hosts must preinstall the same layout in their runtime image. The crate does not include the SDK or the executable.
- The configuration ID is `claude-code`. See [`src/config.json`](src/config.json) for the field descriptions and defaults. `plan`, `longContextExtraUsage` and `forceTwoHundredK` control model limits. `strictMcpConfig`, `autoMemoryEnabled`, `pathToClaudeCodeExecutable` and `inheritAnthropicEnvironment` control the SDK child. Unless inheritance is enabled, the child does not receive `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` or `ANTHROPIC_BASE_URL`. `execution()` reports support for changing thinking level. No extension-owned UI view or service implementation is required.

## Helper protocol

Each stdin or stdout line is one UTF-8 JSON object. The first request contains `entry`, `settings`, SDK `options` and one `op`:

| Operation | Request and reply |
| --- | --- |
| `probe` | No user prompt. Returns `models` with `value` and optional `resolvedModel`. The Rust side allows 20 seconds for startup and discovery after starting the helper. |
| `query` | Sends `prompt`, `tools`, `live`, optional converted `history`, `previous` session ID and `rotate`. The helper creates the SDK prompt iterator and in-process MCP server. When a rebuild is required, it writes the Claude session JSONL before requesting `resume`. An ordinary rebuild preserves the prior UUID. After an abort or an idle process failure it rotates the UUID to avoid a late writer. |
| `summary` | Sends a one-off string or image prompt. No MCP tools, no persistence, one turn. Does not advance the live session cursor. |
| `continue` | Later input on a query pipe. Sends `results` keyed by `toolCallId`, optional `prompt` and optional `effort`. The helper applies a changed effort before writing the next prompt. A refusal or ten-second timeout returns `retry`; Rust starts a fresh query. |

A query sends `inherited` before SDK events. Event frames carry `turn`, `message` and, for rate-limit resets, optional `resetTime`. The turn number starts at zero and increases on `continue`. Rust builds the model stream and handles tool results, usage, rate-limit callbacks and session UI. The helper resolves MCP requests by Claude's tool-use ID, not call order. `end` signals completion; `error` carries a helper failure. `stale` marks unsolicited output between turns; optional `rotate` distinguishes an idle SDK failure from a cleanly retired but divergent conversation. An unanswered prompt can restart on a fresh helper. Rust does not retry an interrupted answer after it has consumed SDK messages for that turn.

Closing stdin retires an idle query. The helper ends its prompt iterator; Rust waits up to ten seconds before disposing it. Abort disposes the active process instead. Session rebuilds write below the SDK's `CLAUDE_CONFIG_DIR/projects` or its normal Claude configuration directory, not the Felan transcript store.

## Offline verification

Run `cargo test -p felan-ext-claude-code` in `rust/`. The provider tests inject a fake managed entry and run the embedded helper. They do not download the SDK, invoke the real Claude executable, contact a service, or use a production daemon. `original_provider_through_stdio` compares the recorded SDK calls, model events, final messages and rate-limit callbacks. `live.json` compares reversed parallel tool calls and an effort change. `recovery.json` compares six multi-turn traces, including an actual exit of the fake helper, a mid-response abort and the session file used on recovery.

To check the recordings against the built TypeScript package, run `node tests/record-all.mjs` from this crate. Pass `--write` only when intentionally updating the recordings. The generators import the existing `packages/ext-claude-code/dist` and inject doubles. No package install or TypeScript build runs. Dynamic timestamps, synthetic record IDs and temporary directories are not golden values. The session checks compare record links, ID reuse or rotation, role, content and ordering instead.

## Not ported and differences

- Debug and diagnostic files, session-file integrity warnings, stream recording and the original debug-path environment variables are not implemented. The prompt guard reports the offending part and offset but omits the suggestion to enable a log that the Rust crate does not write.
- `felan-models::ContentBlock::Text` has no internal SDK `index` field. On abort during a text delta the TypeScript result retains that index on the unfinished block; Rust retains the text and the aborted terminal event but cannot serialize that extra field. The oracle keeps it, and the test names this exact exception.
- The SDK entry runs in a separate Node process. JavaScript singleton identity and the nested `cause` of a failed dynamic import do not cross stdio. Provider settings and captures belong to an activation and its workers. Independent activations do not share probes or prompt nodes. The Rust host must supply model admission, the runtime dependency service and the worker attachment described above.
- The port chooses platform and libc from the Rust target, not an injectable Node process report. Host filesystem and JSON parse errors can use Rust's wording. Not all staging cleanup warnings propagate to the host logger. The original can read a different platform binary when the Node executable and Rust program target different platforms; this combination is not supported here.
- Session and tool-result replay is not complete for every upstream race. The suite does not establish parity for missed or undrained in-flight steers, a second compaction while tools are parked, cancellation while a process is retiring or applying flags, concurrent summary routing, or late callbacks after a cleared session. The Rust hook serializes session mutations with a lock. A short-context query does not delete its ephemeral Claude JSONL after completion. No test establishes parity for carrying `@file` attachments into a rebuilt history.
- Prompt capture supports exact, nested, repeated and transient keys, re-recording, eviction and revival. The Rust transcript normalizer uses canonical built-in section order; it does not try prior captures' custom section orders to find an exact key. The capture tests exercise the supported paths and error diagnostics. They do not establish parity for mutation of a live Pi options object by a later extension or separate module instances sharing a JavaScript global. Rust owns its options and workers share their provider's capture store.
- The helper caps individual frames at 64 MiB and reports a runtime stdout buffer overrun. It does not decode arbitrary Pi content outside the typed `felan-models` contract. All tests are offline. No claim is made about a real SDK's sign-in, availability, billing, caching or terminal cleanup on a particular host.

## Test map

The package contains 38 upstream test files and six first-party test files. The tables list all 384 named `it` or `it.each` declarations before expansion of loops and parameter tables. Names and links refer to the TypeScript worktree, including the `.mjs` files. A case name refers to the JSON recording of that name under `tests/`. `streams`, `live` and `recovery` run through `original_provider_through_stdio`. `prompts`, `history`, `helper-cases`, `inspect`, `managed` and `sdk-entry` run through the corresponding `original_*_matrix` test. A row marked "Not ported" lacks a test of the stated behavior even when related code exists.

### Source coverage

#### `bridge-felan.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [asks Claude Code without a prompt in the child environment and closes it](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L159) | Not ported. The fake entry checks the query environment, not every probe environment field or a close spy. |
| [keeps telemetry off for the probe when the daemon environment opts out](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L186) | Not ported. The fake entry checks the query environment, not every probe environment field or a close spy. |
| [reuses one answer across activations and asks again when the child settings change](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L196) | Not ported. Rust probes per activation. The TypeScript discovery cache is not present. |
| [asks again after a failed answer](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L208) | Not ported. Rust probes per activation. The TypeScript discovery cache is not present. |
| [gives up on a Claude Code process that never answers](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L222) | Not ported. No clock-controlled test of the 20-second discovery timeout. |
| [keeps well-formed rows and rejects an answer that is not a list](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L236) | Not ported. The fake discards malformed rows, but it does not return a non-array model list. |
| [registers only the catalog models Claude Code offers](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L248) | `offered_models_and_plan_policy` |
| [registers for every activation with the same stream function before session_start](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L264) | Not ported. Provider state is per activation. No test pins an old stream function across activations. |
| [clears only the starting session on %s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L277) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [shutting down A preserves B mirror, rewrite mark, cwd and warning UI](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L302) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [leaves plan-utilization warnings to the status bar](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L330) | Not ported. No UI notification spy in the rate-limit callback fixtures. |
| [does not replant a mirror after %s while a query finishes](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L337) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [does not change a replacement mirror after a cleared query ends with %s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L363) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [answers the next prompt on the same process and stops it when the session shuts down](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L397) | `live` compares the process count, prompts and flag settings; the test closes the worker session. |
| [resumes on a fresh process once the live one exits when %s changed](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L421) | Not ported. Diverged history is covered, but not every changed spawn setting. |
| [applies another thinking level to the running process before writing the prompt](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L437) | `live` compares the process count, prompts and flag settings; the test closes the worker session. |
| [reruns the turn on a fresh process when the running one refuses the thinking level and sends %s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L454) | Not ported. The effort rejection is recorded; late frames from a retiring query during flag application are not. |
| [reruns the turn on a fresh process when the query cannot change the thinking level](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L473) | `recovery/effort-failure` rejects the live change and checks a new process and its resume ID. |
| [ends an aborted turn without writing its prompt while the thinking level is pending](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L489) | Not ported. The fixture rejects a flag change. It does not wedge it or cancel it mid-change. |
| [reruns the turn on a fresh process when the thinking level gets no answer](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L512) | Not ported. The fixture rejects a flag change. It does not wedge it or cancel it mid-change. |
| [stops declaring cache-safe thinking changes for a model Claude Code reports without per-turn effort](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L534) | Not ported. The model policy is checked against the catalog, not a per-turn capability downgrade at runtime. |
| [disables thinking for the off level on a fresh process where the model allows it](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L553) | Not ported. Model policy covers effort mappings. No live off/on/off sequence. |
| [declares cache-safe thinking changes only for per-turn effort Claude Code models](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L576) | `original_model_policy` |
| [retires an idle process when the session switches to another model](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L585) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [ends the process with a failed turn](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L598) | Not ported. Terminal errors are recorded, not the failed process lifetime. |
| [kills the process when a live turn is aborted](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L609) | `recovery/abort-response` |
| [reruns a prompt on a fresh process when the live one exited before answering it](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L627) | `recovery/exit-before-answer` |
| [keeps a delivered answer intact when the idle process later fails](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L656) | `recovery/idle-failure` |
| [ends a steered turn with its process, keeping an answer to an undrained steer in that turn](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L667) | Not ported. No fixture injects an undrained steer while the SDK is computing an answer. |
| [retires an idle process that answers a prompt pi never sent, and rebuilds the next turn](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L685) | `recovery/stale` |
| [aborts a call waiting on a retiring process without starting a query](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L703) | Not ported. No fixture holds a process in retirement while cancelling a waiting request. |
| [keeps one process per turn for sessions that never started](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L722) | Not ported. The stream cases use untracked sessions but do not count repeated launches for a single untracked ID. |
| [does not mutate the daemon environment at activation or query time](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L732) | Not ported. The fake entry rejects leaked credential variables. There is no populated environment matrix for both values of the inheritance flag. |
| [filters both query paths with inheritAnthropicEnvironment=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L746) | Not ported. The fake entry rejects leaked credential variables. There is no populated environment matrix for both values of the inheritance flag. |
| [uses a nonpersistent isolated query with tools=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L766) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [isolates a Models-service call with a synthetic session ID and tools=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L778) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [isolates exact and embedded captured prompts for untracked sessionId=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L791) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [fails closed for an uncaptured, tool-less live session after %s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L808) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [keeps exact and derived captures on the provider path for live sessionId=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L819) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [untracks a shutdown session without untracking another live session](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L845) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [untracks cleared sessions with reset sessionId=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L863) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [never tracks synthetic or undefined lifecycle sessionId=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L872) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [keeps a live session tracked after an SDK failure clears its mirror](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L880) | Not ported. No recording drives this lifecycle transition and checks both process ownership and the resulting registry state. |
| [normalizes transcript prompt and tool removals before selecting the isolated path](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L892) | Not ported. No checkpointed transcript with tool removals in the summary routing fixtures. |
| [preserves images in isolated prompts with accompanying text=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L906) | `streams/image-summary`, `image-only-summary` |
| [preserves capture failures for $label instead of bypassing them](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L925) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [keeps cacheRetention none routing for a session-scoped multi-message summary](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L938) | Not ported. `streams/summary`, `image-summary` and prompt cases check individual routes, not this full live/synthetic session matrix. |
| [rejects isolated harness text: %s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L947) | `prompts/guard-summary` |
| [allows non-harness references: %s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L965) | Not ported. References in operator text are tested, not each isolated-query reference. |
| [labels %s in provider and isolated result errors](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L975) | Not ported. `streams/invalid-login` checks one result error. It does not cover every throw, credential inheritance and sync/async combination. |
| [handles thrown SDK errors with inherited credentials=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L988) | Not ported. `streams/invalid-login` checks one result error. It does not cover every throw, credential inheritance and sync/async combination. |
| [reports synchronous SDK failures on the stream with options=%s](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L1001) | Not ported. `streams/invalid-login` checks one result error. It does not cover every throw, credential inheritance and sync/async combination. |
| [retains query-time environment attribution when a later activation changes settings](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L1010) | Not ported. `streams/invalid-login` checks one result error. It does not cover every throw, credential inheritance and sync/async combination. |
| [does not diagnose a successful mention or unrelated error as an authentication failure](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L1026) | Not ported. `streams/auth-mention` covers a successful mention. The unrelated-error branch has no dedicated capture. |
| [uses the latest activation settings even through the first registered provider](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L1035) | Not ported. Provider state is per activation. No test pins an old stream function across activations. |
| [serves a worker that loads only the worker hooks with its own instructions and cwd](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L1064) | Not ported. Worker registration and session sharing are checked; a full memory-worker execution is outside the crate test. |
| [registers no worker hooks before the provider activates](../../../packages/ext-claude-code/test/bridge-felan.test.mjs#L1084) | `original_provider_through_stdio` checks a worker before activation. |

#### `command.test.ts`

| Original test | Rust coverage |
| --- | --- |
| [shows status for %j without requiring an installation service](../../../packages/ext-claude-code/test/command.test.ts#L85) | `original_command_matrix` |
| [inspects agent storage on a non-host runtime](../../../packages/ext-claude-code/test/command.test.ts#L112) | Not ported. The command fixture uses a host runtime. Non-host storage calls are not recorded. |
| [explains that installation requires the local Felan host when the service is absent](../../../packages/ext-claude-code/test/command.test.ts#L124) | `original_command_matrix` |
| [delegates installation with the command signal and asks for a new session or reload](../../../packages/ext-claude-code/test/command.test.ts#L132) | `original_command_matrix` |
| [reports a host %s result](../../../packages/ext-claude-code/test/command.test.ts#L156) | `original_command_matrix` |
| [reports a service failure](../../../packages/ext-claude-code/test/command.test.ts#L164) | `original_command_matrix` |
| [reports a cancelled service request](../../../packages/ext-claude-code/test/command.test.ts#L171) | `original_command_matrix` |
| [shows usage for %j without inspecting or installing](../../../packages/ext-claude-code/test/command.test.ts#L179) | `original_command_matrix` |
| [completes supported arguments only](../../../packages/ext-claude-code/test/command.test.ts#L188) | `original_command_matrix` |

#### `extension.test.ts`

| Original test | Rust coverage |
| --- | --- |
| [associates the definition and optional installation service with the extension](../../../packages/ext-claude-code/test/extension.test.ts#L124) | Not ported. Command and config are checked, not the association of the optional service key with the extension. |
| [declares native thinking updates for per-turn effort models](../../../packages/ext-claude-code/test/extension.test.ts#L130) | `original_model_policy` |
| [resolves all documented defaults and omits the optional executable](../../../packages/ext-claude-code/test/extension.test.ts#L136) | `settings_from_original` compares owned Rust configuration values and validation errors. |
| [maps validated settings without sharing the model array](../../../packages/ext-claude-code/test/extension.test.ts#L151) | `settings_from_original` compares owned Rust configuration values and validation errors. |
| [rejects invalid %s: %j](../../../packages/ext-claude-code/test/extension.test.ts#L166) | `settings_from_original` compares owned Rust configuration values and validation errors. |
| [registers only the command when a non-host runtime has no installed SDK](../../../packages/ext-claude-code/test/extension.test.ts#L187) | Not ported. The successful registration is recorded. Missing SDK startup warnings and absence of an install call are not captured. |
| [logs a missing SDK without registering a provider or installing anything](../../../packages/ext-claude-code/test/extension.test.ts#L223) | Not ported. The successful registration is recorded. Missing SDK startup warnings and absence of an install call are not captured. |

#### `managed.test.ts`

| Original test | Rust coverage |
| --- | --- |
| [keeps the exported SDK version consistent with the lockfile root pin](../../../packages/ext-claude-code/test/managed.test.ts#L197) | Not ported. The pinned lockfile bytes are checked during install. No separate test traverses all integrity, registry, platform and pin fields. |
| [locks every transitive dependency to the npm registry with integrity](../../../packages/ext-claude-code/test/managed.test.ts#L201) | Not ported. The pinned lockfile bytes are checked during install. No separate test traverses all integrity, registry, platform and pin fields. |
| [locks all eight platform packages listed by the SDK](../../../packages/ext-claude-code/test/managed.test.ts#L217) | Not ported. The pinned lockfile bytes are checked during install. No separate test traverses all integrity, registry, platform and pin fields. |
| [detects glibc from the injectable process report reader](../../../packages/ext-claude-code/test/managed.test.ts#L228) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |
| [detects musl without a glibc report: %j](../../../packages/ext-claude-code/test/managed.test.ts#L233) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |
| [uses a pinned, runtime-portable directory in agent storage](../../../packages/ext-claude-code/test/managed.test.ts#L240) | `inspect/installed` checks the entry path relative to the agent storage root. |
| [reports an incomplete installation: %s](../../../packages/ext-claude-code/test/managed.test.ts#L247) | Not ported. No inspection matrix for missing entries, staging-only storage or all incomplete layouts. |
| [rejects a version mismatch for %s without modifying files](../../../packages/ext-claude-code/test/managed.test.ts#L262) | `inspect/version <package>` covers each pinned direct dependency. |
| [rejects an invalid SDK manifest: %s](../../../packages/ext-claude-code/test/managed.test.ts#L276) | Not ported. `inspect` records null, empty-object and non-string versions. Invalid JSON has runtime-specific parse errors. |
| [rejects an unusable platform package: %s](../../../packages/ext-claude-code/test/managed.test.ts#L283) | Not ported. `inspect` checks a wrong platform version and missing binary; it does not simulate all architecture and install-time failures. |
| [accepts %s/%s%s with the pinned platform binary](../../../packages/ext-claude-code/test/managed.test.ts#L304) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |
| [rejects a missing %s binary even if the other Linux variant is valid](../../../packages/ext-claude-code/test/managed.test.ts#L326) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |
| [does not mistake a completed staging directory for an installation](../../../packages/ext-claude-code/test/managed.test.ts#L340) | Not ported. No inspection matrix for missing entries, staging-only storage or all incomplete layouts. |
| [reports the installed older version and required update without changing files](../../../packages/ext-claude-code/test/managed.test.ts#L347) | `inspect/older-installed` |
| [ignores invalid and incomplete version directories and picks the newest installed SDK](../../../packages/ext-claude-code/test/managed.test.ts#L363) | `inspect/newest-complete` |
| [runs npm ci with the reviewed lockfile, verifies staging, then moves the completed installation](../../../packages/ext-claude-code/test/managed.test.ts#L381) | `managed/installed` checks both commands, the lockfile, staging and the returned entry. |
| [returns an available installation without executing npm or writing files, even without move support](../../../packages/ext-claude-code/test/managed.test.ts#L414) | Not ported. The second install is checked, but the fake does not remove file move support for it. |
| [sweeps expired staging directories across versions before creating staging, but preserves recent and unrelated entries](../../../packages/ext-claude-code/test/managed.test.ts#L429) | Not ported. No fake staging listing, expiry clock, promotion race or failed cleanup. |
| [continues installing when a stale staging %s operation fails](../../../packages/ext-claude-code/test/managed.test.ts#L457) | Not ported. No fake staging listing, expiry clock, promotion race or failed cleanup. |
| [ignores missing staging storage and unexpected listing paths](../../../packages/ext-claude-code/test/managed.test.ts#L483) | Not ported. No fake staging listing, expiry clock, promotion race or failed cleanup. |
| [preserves an installation promoted during npm ci (cleanup failure: %s)](../../../packages/ext-claude-code/test/managed.test.ts#L499) | Not ported. No fake staging listing, expiry clock, promotion race or failed cleanup. |
| [installs into a previously missing directory](../../../packages/ext-claude-code/test/managed.test.ts#L521) | `managed/installed` checks both commands, the lockfile, staging and the returned entry. |
| [accepts a musl-only Linux installation](../../../packages/ext-claude-code/test/managed.test.ts#L527) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |
| [rejects a Linux install with only the non-host libc binary on %s](../../../packages/ext-claude-code/test/managed.test.ts#L541) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |
| [keeps the previous SDK installation when an approved update succeeds=%s](../../../packages/ext-claude-code/test/managed.test.ts#L559) | Not ported. `managed/ci-fails` checks the error, not this previous-install/update matrix. |
| [preserves the previous state and removes staging on npm failure: %s](../../../packages/ext-claude-code/test/managed.test.ts#L578) | Not ported. `managed/ci-fails` checks the error, not this previous-install/update matrix. |
| [preserves the previous state when installed %s has the wrong version](../../../packages/ext-claude-code/test/managed.test.ts#L599) | Not ported. `managed/ci-fails` checks the error, not this previous-install/update matrix. |
| [rejects an installed platform package that is %s](../../../packages/ext-claude-code/test/managed.test.ts#L621) | Not ported. `inspect` checks a wrong platform version and missing binary; it does not simulate all architecture and install-time failures. |
| [cleans up when npm reports success without producing the manifests](../../../packages/ext-claude-code/test/managed.test.ts#L643) | Not ported. The fake successful npm writes complete package manifests. |
| [reports missing npm before touching storage: %s](../../../packages/ext-claude-code/test/managed.test.ts#L652) | Not ported. `managed/no-npm` covers a nonzero exit, not the entire failure table. |
| [requires move support before executing npm or modifying the target](../../../packages/ext-claude-code/test/managed.test.ts#L668) | Not ported. No injected unsupported or failing file move or removal. |
| [cleans staging when promotion fails](../../../packages/ext-claude-code/test/managed.test.ts#L681) | Not ported. No injected unsupported or failing file move or removal. |
| [reports failed staging cleanup without touching the previous state](../../../packages/ext-claude-code/test/managed.test.ts#L692) | Not ported. No injected unsupported or failing file move or removal. |
| [refuses to install on %s without accessing storage or executing npm](../../../packages/ext-claude-code/test/managed.test.ts#L706) | Not ported. No Docker, Daytona or Windows runtime in the inspection/install fixture. |
| [loads an SDK preinstalled in a %s runtime image](../../../packages/ext-claude-code/test/managed.test.ts#L718) | Not ported. No Docker, Daytona or Windows runtime in the inspection/install fixture. |
| [reports a missing SDK on %s without executing npm](../../../packages/ext-claude-code/test/managed.test.ts#L728) | Not ported. No Docker, Daytona or Windows runtime in the inspection/install fixture. |
| [rejects Windows storage %s](../../../packages/ext-claude-code/test/managed.test.ts#L737) | Not ported. No Docker, Daytona or Windows runtime in the inspection/install fixture. |
| [rejects unsupported process platform %s](../../../packages/ext-claude-code/test/managed.test.ts#L748) | Not ported. The Rust build target determines platform and libc; the fixture does not override them. |

#### `provider.test.ts`

| Original test | Rust coverage |
| --- | --- |
| [lists the bridge models only while a claude-code credential is stored](../../../packages/ext-claude-code/test/provider.test.ts#L23) | Not ported. Host admission and auth storage are outside the extension tests. |
| [applies the long-context policy the bridge registers with](../../../packages/ext-claude-code/test/provider.test.ts#L33) | `original_model_policy` and `offered_models_and_plan_policy` check context selection. |
| [ignores a malformed forceTwoHundredK setting](../../../packages/ext-claude-code/test/provider.test.ts#L42) | `original_model_policy` and `offered_models_and_plan_policy` check context selection. |

#### `sdk-runtime.test.ts`

| Original test | Rust coverage |
| --- | --- |
| [loads a managed ESM entry without installing it as the active SDK](../../../packages/ext-claude-code/test/sdk-runtime.test.ts#L38) | Not ported. SDK import runs in its own Node process. There is no global SDK injection API. |
| [rejects an entry missing %s](../../../packages/ext-claude-code/test/sdk-runtime.test.ts#L50) | `original_sdk_entry_matrix` |
| [rejects invalid export values](../../../packages/ext-claude-code/test/sdk-runtime.test.ts#L60) | `original_sdk_entry_matrix` |
| [reports a failed import with an actionable error and the original cause](../../../packages/ext-claude-code/test/sdk-runtime.test.ts#L65) | Not ported. `sdk-entry/throw` checks the error message; the nested JavaScript cause does not cross stdio. |
| [clears an injected SDK](../../../packages/ext-claude-code/test/sdk-runtime.test.ts#L73) | Not ported. SDK import runs in its own Node process. There is no global SDK injection API. |
| [uses an injected MCP server and request schemas](../../../packages/ext-claude-code/test/sdk-runtime.test.ts#L79) | `helper-cases` and `live` exercise injected MCP schemas and the SDK server. |

#### `upstream/unit-agent-start-capture-gaps.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [makes isolated subagent captures resolve via the shared registry (#64)](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture-gaps.test.mjs#L26) | Not ported. Independent activations do not share a JavaScript global registry. |
| [fails loudly when a recorded tail-stripped child has no inheritance edge (#88)](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture-gaps.test.mjs#L45) | `prompts/recorded-tail-stripped-child` |
| [does capture a handler-returned wholesale replacement: it resolves via the agent_start key](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture-gaps.test.mjs#L69) | `prompts/agent-start-rekeys` |

#### `upstream/unit-agent-start-capture.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [records ctx.getSystemPrompt() so the widened prompt itself resolves](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture.test.mjs#L29) | `prompts/agent-start-rekeys` |
| [lets a child embedding the widened parent resolve by inheritance](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture.test.mjs#L47) | `prompts/child-after-widening` |
| [carries the stashed portable parts onto the widened key](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture.test.mjs#L62) | `prompts/agent-start-rekeys` |
| [re-keys a prompt rebuilt between turns with the stashed portable parts](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture.test.mjs#L80) | `prompts/turn-start-rekeys` |
| [is idempotent when the same prompt is re-fired](../../../packages/ext-claude-code/test/upstream/unit-agent-start-capture.test.mjs#L101) | Not ported. The prompt matrix compares projections, not the size of the registry after repeated hook notifications. |

#### `upstream/unit-agents-md.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [preserves Pi's file order and labels each with its path](../../../packages/ext-claude-code/test/upstream/unit-agents-md.test.mjs#L6) | `prompts/parent-isolated` |
| [returns undefined when Pi finds no context files](../../../packages/ext-claude-code/test/upstream/unit-agents-md.test.mjs#L19) | `prompts/direct-custom-and-selected-tools` has no project context. |

#### `upstream/unit-attachments.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [keeps content-bearing kinds and drops the ones CC regenerates](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L18) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |
| [counts ordinals over prompts only, skipping tool-result user records](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L32) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |
| [ignores an attachment whose parent is not a prompt](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L43) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |
| [resolves the ordinal to an index in the array being imported](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L55) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |
| [drops it when that prompt changed rather than guessing](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L65) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |
| [drops it when history no longer reaches that prompt](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L74) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |
| [inherits the ordinal up a run so the whole run keys to one prompt](../../../packages/ext-claude-code/test/upstream/unit-attachments.test.mjs#L82) | Not ported. The session writer carries file attachments, but no fixture seeds the prior JSONL with this parent/ordinal arrangement. |

#### `upstream/unit-child-env.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [disables auto-compaction, claude.ai MCP servers and nonessential traffic](../../../packages/ext-claude-code/test/upstream/unit-child-env.test.mjs#L13) | `original_provider_through_stdio` checks the fake SDK child environment. |

#### `upstream/unit-compaction-coexistence.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [bridge leaves compaction and branch-summary ownership to Pi and other extensions](../../../packages/ext-claude-code/test/upstream/unit-compaction-coexistence.test.mjs#L10) | Not ported. The runner test checks hook names, not an actual compaction owner alongside the bridge. |
| [compaction owner: ${owner}](../../../packages/ext-claude-code/test/upstream/unit-compaction-coexistence.test.mjs#L24) | Not ported. The runner test checks hook names, not an actual compaction owner alongside the bridge. |

#### `upstream/unit-config.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [disables auto-memory by default](../../../packages/ext-claude-code/test/upstream/unit-config.test.mjs#L6) | `streams/text` |
| [allows auto-memory to be enabled](../../../packages/ext-claude-code/test/upstream/unit-config.test.mjs#L10) | Not ported. No enabled auto-memory SDK query in the request replay. |

#### `upstream/unit-convert-determinism.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [a real 310-message session converts identically twice](../../../packages/ext-claude-code/test/upstream/unit-convert-determinism.test.mjs#L67) | Not ported. No replay of the full 310-message fixture, every prefix, or repeated pairing repair. |
| [parallel calls, images, errors and thinking blocks convert identically twice](../../../packages/ext-claude-code/test/upstream/unit-convert-determinism.test.mjs#L71) | Not ported. No replay of the full 310-message fixture, every prefix, or repeated pairing repair. |
| [every settled prefix of a real session is a prefix of the full rebuild](../../../packages/ext-claude-code/test/upstream/unit-convert-determinism.test.mjs#L79) | Not ported. No replay of the full 310-message fixture, every prefix, or repeated pairing repair. |
| [a settled prefix survives every longer history, mid-turn truncation included](../../../packages/ext-claude-code/test/upstream/unit-convert-determinism.test.mjs#L86) | Not ported. No replay of the full 310-message fixture, every prefix, or repeated pairing repair. |
| [repairToolPairing is idempotent](../../../packages/ext-claude-code/test/upstream/unit-convert-determinism.test.mjs#L99) | Not ported. No replay of the full 310-message fixture, every prefix, or repeated pairing repair. |
| [a real session round-trips with every tool result intact](../../../packages/ext-claude-code/test/upstream/unit-convert-determinism.test.mjs#L107) | Not ported. No replay of the full 310-message fixture, every prefix, or repeated pairing repair. |

#### `upstream/unit-cross-session-turns.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [a foreground child in the parent's first turn cannot claim the parent's conversation](../../../packages/ext-claude-code/test/upstream/unit-cross-session-turns.test.mjs#L124) | Not ported. No simultaneous foreground/background parent and child turn, or missed-steer delivery, in the SDK fixture. |
| [a background child finishing after the parent leaves the parent's conversation in place](../../../packages/ext-claude-code/test/upstream/unit-cross-session-turns.test.mjs#L152) | Not ported. No simultaneous foreground/background parent and child turn, or missed-steer delivery, in the SDK fixture. |
| [a missed steer survives successful completion and rebuilds the next turn](../../../packages/ext-claude-code/test/upstream/unit-cross-session-turns.test.mjs#L179) | Not ported. No simultaneous foreground/background parent and child turn, or missed-steer delivery, in the SDK fixture. |
| [a missed steer in the first turn rebuilds even without an existing mirror](../../../packages/ext-claude-code/test/upstream/unit-cross-session-turns.test.mjs#L215) | Not ported. No simultaneous foreground/background parent and child turn, or missed-steer delivery, in the SDK fixture. |

#### `upstream/unit-debug-path.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [resolves lazily from activation and debug env changes made after import](../../../packages/ext-claude-code/test/upstream/unit-debug-path.test.mjs#L8) | Not ported. Rust does not implement the TypeScript debug log files. |
| [follow the activation agentDir when no debug path override is set](../../../packages/ext-claude-code/test/upstream/unit-debug-path.test.mjs#L25) | Not ported. Rust does not implement the TypeScript debug log files. |

#### `upstream/unit-deliver-tool-results.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [writes the steer to stdin before releasing any tool result](../../../packages/ext-claude-code/test/upstream/unit-deliver-tool-results.test.mjs#L56) | Not ported. `live` checks reversed tool results, but does not insert a steer during tool execution or reject its write. |
| [sends the steer with priority next so CC drains it at the tool boundary](../../../packages/ext-claude-code/test/upstream/unit-deliver-tool-results.test.mjs#L72) | Not ported. `live` checks reversed tool results, but does not insert a steer during tool execution or reject its write. |
| [keeps image blocks in the steer](../../../packages/ext-claude-code/test/upstream/unit-deliver-tool-results.test.mjs#L85) | Not ported. `live` checks reversed tool results, but does not insert a steer during tool execution or reject its write. |
| [marks the session for rebuild when the push is rejected, and still delivers results](../../../packages/ext-claude-code/test/upstream/unit-deliver-tool-results.test.mjs#L101) | Not ported. `live` checks reversed tool results, but does not insert a steer during tool execution or reject its write. |
| [marks the session for rebuild when there is no prompt stream](../../../packages/ext-claude-code/test/upstream/unit-deliver-tool-results.test.mjs#L114) | Not ported. `live` checks reversed tool results, but does not insert a steer during tool execution or reject its write. |

#### `upstream/unit-discard-rewritten-query.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [arms only the parked queries of the rewriting pi session](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L64) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [arms nothing when the rewrite cannot be attributed](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L78) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [forces the next sync down the rebuild path for the owning session's conversation](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L88) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [arms the discarding session's replacement after a second rewrite (mid-turn double compaction)](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L111) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [stops the parked query being a routing target for the turn's result](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L134) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [settles everything awaiting the subprocess before killing it](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L146) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [marks the query abandoned so its completion cannot overwrite the rebuild](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L161) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [consumes the mark for its pi session, leaving sibling sessions armed](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L171) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [rotates the session id of the discarding session's own mirror, because the rebuild follows the kill immediately](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L185) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [leaves a foreign session's mirror untouched when the foreign query discards](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L199) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [is safe on a context whose query already ended](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L215) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [separates the CC conversations of two pi sessions](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L227) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |
| [shares one bucket for unattributed callers](../../../packages/ext-claude-code/test/upstream/unit-discard-rewritten-query.test.mjs#L240) | Not ported. The replay covers stale idle queries and aborted active queries, not a rewrite while a tool handler is parked. |

#### `upstream/unit-error-result.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [treats is_error on a success-shaped result as a failure](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L43) | `streams/invalid-login`, `synthetic-error` |
| [returns undefined for a genuine success](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L47) | `streams/text` and `summary` |
| [joins errors\[\] for the dedicated error subtypes](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L51) | `streams/joined-errors` |
| [never returns an empty message for a failure](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L55) | `streams/empty-error`, `no-errors`, `budget-error` |
| [is named as a rate limit so fallback chains fire](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L82) | `streams/rate-rejection` |
| [labels only the failure it caused, not a later one](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L92) | Not ported. No script holds a late result on a previously finished or failed turn. |
| [marks the turn errored and finalizes with an error event](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L102) | `streams/invalid-login`, `synthetic-error` |
| [does not re-emit text the synthetic assistant message already delivered](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L117) | `streams/synthetic-error` |
| [keeps a synthetic report off the stream, so failover is still possible](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L133) | `streams/synthetic-error` |
| [synthetic report after a stalled stream drops the abandoned partial blocks](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L159) | `streams/stalled-synthetic` |
| [still streams and finalizes a successful result normally](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L180) | `streams/text` and `summary` |
| [records a failure that arrives after the turn ended on a tool call](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L197) | Not ported. No script holds a late result on a previously finished or failed turn. |
| [reports the dedicated error subtypes](../../../packages/ext-claude-code/test/upstream/unit-error-result.test.mjs#L207) | `streams/joined-errors` |

#### `upstream/unit-import.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [Kimi-style IDs with dots and colons](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L17) | `history/parallel-steered` |
| [IDs with spaces and special chars](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L27) | `history/parallel-steered` |
| [already-valid Anthropic IDs pass through unchanged](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L37) | `history/parallel-steered` |
| [tool_use and tool_result IDs stay paired after sanitization](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L47) | `history/parallel-steered` |
| [assistant with empty text + toolCall → only toolCall](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L64) | `history/assistant-content` |
| [assistant with only empty text → placeholder](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L77) | `history/assistant-content` |
| [assistant with multiple text blocks, some empty](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L86) | `history/assistant-content` |
| [non-Anthropic provider thinking blocks dropped](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L102) | `history/provider-thinking` |
| [Anthropic provider thinking with signature preserved](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L115) | `history/provider-thinking` |
| [thinking from pi's own Anthropic provider is dropped](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L130) | `history/provider-thinking` |
| [Anthropic provider thinking WITHOUT signature → dropped](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L141) | `history/provider-thinking` |
| [toolResult → user with tool_result content](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L155) | `history/parallel-steered` |
| [toolResult with isError=true](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L167) | `history/parallel-steered` |
| [merges the results of a parallel tool call into one user message](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L176) | `history/parallel-steered` |
| [does not merge results across an intervening user message](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L193) | `history/result-turn-boundary` |
| [mixed conversation: user → assistant(tool) → toolResult → assistant(text)](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L205) | `history/parallel-steered` |
| [user empty string → \[empty\]](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L227) | `history/user-content` |
| [user with array content containing text blocks](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L231) | `history/user-content` |
| [user with empty text blocks in array → \[image\] fallback](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L236) | `history/user-content` |
| [tool name mapping: unserved pi tools keep the MCP namespace](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L244) | `history/tool-namespace` |
| [tool name mapping: an SDK name in pi history is a double mapping, not a tool](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L257) | `history/already-prefixed` |
| [tool name mapping: pi names → SDK names](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L265) | Not ported. The provider supplies an MCP mapping. The old native tool-name conversion without a map is not exposed. |
| [toolResult with array content extracts text](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L277) | `history/tool-content` and `parallel-steered` |
| [toolResult keeps image blocks instead of flattening to text](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L289) | `history/tool-content` and `parallel-steered` |
| [toolResult without an image stays a flat string](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L305) | `history/tool-content` and `parallel-steered` |
| [toolResult keeps markers for blocks that are neither text nor image](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L312) | `history/tool-content` and `parallel-steered` |
| [toolResult with only an image keeps the image](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L326) | `history/tool-content` and `parallel-steered` |
| [keeps every result of a parallel tool call](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L355) | `history/parallel-steered` |
| [collects results that a steer interleaved, keeping the steer after them](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L367) | `history/parallel-steered` |
| [collects results that a steer preceded](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L384) | `history/steer-before-results` |
| [a turn aborted before anything streamed is dropped, not fabricated](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L400) | `history/aborted-prefix` |
| [a turn whose blocks were all filtered still says so](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L410) | `history/assistant-content` |
| [rebuilding across an aborted turn preserves the cached prefix](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L422) | `history/aborted-prefix` |
| [a result stranded after an aborted turn still lands on the real assistant](../../../packages/ext-claude-code/test/upstream/unit-import.test.mjs#L437) | `history/result-across-abort` |

#### `upstream/unit-isolated-effort.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [uses the model's thinkingLevelMap when it names the level](../../../packages/ext-claude-code/test/upstream/unit-isolated-effort.test.mjs#L49) | `original_model_policy` |
| [falls back to the generic table for levels the map leaves unnamed](../../../packages/ext-claude-code/test/upstream/unit-isolated-effort.test.mjs#L54) | `original_model_policy` |
| [sends no effort for unsupported or absent levels](../../../packages/ext-claude-code/test/upstream/unit-isolated-effort.test.mjs#L60) | `original_model_policy` |
| [passes the caller's reasoning level to Claude Code](../../../packages/ext-claude-code/test/upstream/unit-isolated-effort.test.mjs#L67) | `streams/summary`, `default-effort-summary` |
| [leaves effort to Claude Code's default without a reasoning level](../../../packages/ext-claude-code/test/upstream/unit-isolated-effort.test.mjs#L72) | `streams/summary`, `default-effort-summary` |

#### `upstream/unit-mcp-server.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [rejects a non-object parameter schema at construction, naming the tool](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L64) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [preserves top-level properties and required](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L86) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [preserves object properties nested in an array](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L92) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [preserves nested object properties, enums and required](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L99) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [preserves anyOf branches](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L107) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [flattens a top-level anyOf into one object schema CC accepts](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L128) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [keeps allOf requirements, which apply to every call](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L149) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [flattens a oneOf of $defs refs and names each group in the description](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L163) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [leaves the description alone when there is no top-level combinator](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L179) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [routes tools/call to the matching handler](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L208) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [hands the handler Claude's tool_use id, not one inferred from call order](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L221) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [fails loudly when the tool_use id is absent rather than mispairing](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L231) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [does not leak internal fields into the tool result](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L243) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |
| [invokes the handler even when arguments do not match the schema](../../../packages/ext-claude-code/test/upstream/unit-mcp-server.test.mjs#L265) | `original_helper_matrix`, recorded tool lists and `tools/call` replies in `helper-cases.json`. |

#### `upstream/unit-models.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [driven by pi-ai's real anthropic catalog, minus dated snapshot aliases](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L33) | `offered_models_and_plan_policy` compares all models in original order. |
| [sorts newest generation first within each family](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L48) | `offered_models_and_plan_policy` compares all models in original order. |
| [keeps dated aliases from stealing shortcuts from bare ids](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L56) | `offered_models_and_plan_policy` compares all models in original order. |
| [sinks unknown families below the known shortcut families](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L61) | Not ported. The port ships a recorded catalog and does not expose a JavaScript catalog builder for synthetic input. |
| [forwards pi-ai's thinkingLevelMap verbatim](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L66) | `offered_models_and_plan_policy` compares all models in original order. |
| [forwards undefined thinkingLevelMap unchanged (no fabricated defaults)](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L72) | Not ported. The port ships a recorded catalog and does not expose a JavaScript catalog builder for synthetic input. |
| [measured-1M ids send \[1m\] on every plan](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L79) | `original_model_policy` and `offered_models_and_plan_policy` |
| [unmeasured ids serve bare at 200K even when pi-ai declares 1M (sonnet-4-5)](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L85) | `original_model_policy` and `offered_models_and_plan_policy` |
| [measured exception: opus-4-6 1M is plan-gated](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L89) | `original_model_policy` and `offered_models_and_plan_policy` |
| [measured exception: sonnet-4-6 1M requires extra usage](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L95) | `original_model_policy` and `offered_models_and_plan_policy` |
| [forceTwoHundredK overrides an optimistic 1M declaration](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L100) | `original_model_policy` and `offered_models_and_plan_policy` |
| [unknown model falls back to bare id at 200K](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L107) | `original_model_policy` and `offered_models_and_plan_policy` |
| [returns the measured SDK request id](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L113) | `original_model_policy` and `offered_models_and_plan_policy` |
| [registers 1M for measured-1M models](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L123) | `original_model_policy` and `offered_models_and_plan_policy` |
| [leaves unmeasured sonnet-4-5 at 200K](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L130) | `original_model_policy` and `offered_models_and_plan_policy` |
| [plan gates only the measured exceptions](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L134) | `original_model_policy` and `offered_models_and_plan_policy` |
| [labels exactly the registered 1M models](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L151) | `original_model_policy` and `offered_models_and_plan_policy` |
| [claude-opus-5-5 requests 1M on Pro](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L162) | `original_model_policy` and `offered_models_and_plan_policy` |
| [registers and requests Claude Code's 1M context for Fable 5.2](../../../packages/ext-claude-code/test/upstream/unit-models.test.mjs#L166) | `original_model_policy` and `offered_models_and_plan_policy` |

#### `upstream/unit-nonstreaming-fallback.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [delivers the fallback's tool calls to pi and ends the stream on toolUse](../../../packages/ext-claude-code/test/upstream/unit-nonstreaming-fallback.test.mjs#L60) | `streams/fallback-after-stall` |
| [drops the dead stream's partial blocks instead of replaying them](../../../packages/ext-claude-code/test/upstream/unit-nonstreaming-fallback.test.mjs#L74) | `streams/fallback-after-stall` |
| [drops the dead stream when Claude Code retries it as a new stream](../../../packages/ext-claude-code/test/upstream/unit-nonstreaming-fallback.test.mjs#L84) | `streams/stream-after-stall` |
| [still skips the assistant message that repeats a completed stream](../../../packages/ext-claude-code/test/upstream/unit-nonstreaming-fallback.test.mjs#L99) | `streams/repeat-assistant` |

#### `upstream/unit-orphan-result-after-restart.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [after a restart, starts a fresh query that answers the turn](../../../packages/ext-claude-code/test/upstream/unit-orphan-result-after-restart.test.mjs#L97) | `streams/orphan-result` |
| [after compaction rewrote the history, tells Claude Code its context was compacted](../../../packages/ext-claude-code/test/upstream/unit-orphan-result-after-restart.test.mjs#L109) | Not ported. `recovery/exit-before-answer` covers loss of an idle helper. This test ends at a checkpointed tool result, which the recovery fixture does not simulate. |
| [after an abort, ends the turn without a query](../../../packages/ext-claude-code/test/upstream/unit-orphan-result-after-restart.test.mjs#L121) | Not ported. `recovery/exit-before-answer` covers loss of an idle helper. This test ends at a checkpointed tool result, which the recovery fixture does not simulate. |
| [a session aborted earlier still resumes a later retry ending at a tool result](../../../packages/ext-claude-code/test/upstream/unit-orphan-result-after-restart.test.mjs#L140) | Not ported. `recovery/exit-before-answer` covers loss of an idle helper. This test ends at a checkpointed tool result, which the recovery fixture does not simulate. |
| [a parked query that fails resumes on pi's retry, even after an earlier abort (#192)](../../../packages/ext-claude-code/test/upstream/unit-orphan-result-after-restart.test.mjs#L161) | Not ported. `recovery/exit-before-answer` covers loss of an idle helper. This test ends at a checkpointed tool result, which the recovery fixture does not simulate. |
| [an abort in one session does not orphan another session's resumed result](../../../packages/ext-claude-code/test/upstream/unit-orphan-result-after-restart.test.mjs#L193) | Not ported. `recovery/exit-before-answer` covers loss of an idle helper. This test ends at a checkpointed tool result, which the recovery fixture does not simulate. |

#### `upstream/unit-prompt-blocks.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [keeps images and text from the trailing run of user messages](../../../packages/ext-claude-code/test/upstream/unit-prompt-blocks.test.mjs#L10) | Not ported. The image summary checks one user message, not a multi-message user run. |
| [does not reach past the current user turn](../../../packages/ext-claude-code/test/upstream/unit-prompt-blocks.test.mjs#L26) | `streams/history` separates the current user turn from imported history. |
| [skips malformed image blocks instead of throwing](../../../packages/ext-claude-code/test/upstream/unit-prompt-blocks.test.mjs#L38) | Not ported. Malformed or off-type input is not part of the Rust model content contract. |
| [throws a legible error on off-type content](../../../packages/ext-claude-code/test/upstream/unit-prompt-blocks.test.mjs#L55) | Not ported. Malformed or off-type input is not part of the Rust model content contract. |
| [does not replay the current turn as session history](../../../packages/ext-claude-code/test/upstream/unit-prompt-blocks.test.mjs#L68) | `streams/history` separates the current user turn from imported history. |

#### `upstream/unit-prompt-capture-turn-failure.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [fails the turn on the stream when no capture accounts for the prompt](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture-turn-failure.test.mjs#L54) | Not ported. The prompt recording checks the refusal and absence of a query. Rust has no diagnostic file or Pi active-query set. |
| [fails the turn on the stream when the sendability guard refuses the capture](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture-turn-failure.test.mjs#L63) | Not ported. The prompt recording checks the refusal and absence of a query. Rust has no diagnostic file or Pi active-query set. |

#### `upstream/unit-prompt-capture.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [keeps parent and child captures isolated](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L38) | `prompts/nested-longest-and-skills`, `parent-isolated` |
| [derives a transient capture when a later extension wrapped the prompt](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L49) | `prompts/wrapped-multiple` |
| [revives an exact capture whose lookup key was evicted](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L73) | `prompts/revive-evicted` |
| [keeps a parent alive that is only ever resolved, never re-recorded](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L88) | Not ported. No test interleaves repeated parent reads with eviction pressure. |
| [throws rather than silently dropping instructions it cannot account for](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L103) | `prompts/no-known-captures`, `closest` |
| [reports tied closest keys and includes a same-length key beyond the sample limit](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L115) | `prompts/same-length-diagnostic` |
| [reports missing extension additions when a prompt is a recorded key with its tail missing](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L138) | `prompts/truncated` |
| [recursively projects an inherited prompt without Pi's harness](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L149) | `prompts/nested-longest-and-skills`, `parent-isolated` |
| [leaves direct custom and replace-mode prompts byte-identical](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L169) | `prompts/direct-custom-and-selected-tools` |
| [uses the longest inherited key for nested agents](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L178) | `prompts/nested-longest-and-skills`, `parent-isolated` |
| [retains inherited nodes after their lookup keys are evicted](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L193) | `prompts/evicted-parent-child`, `relink-evicted` |
| [relinks an evicted ancestor through the live inheritance graph](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L203) | `prompts/evicted-parent-child`, `relink-evicted` |
| [updates descendants through a re-recorded parent node](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L217) | `prompts/live-parent-update` |
| [projects every non-overlapping occurrence of an inherited prompt](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L230) | `prompts/wrapped-multiple` |
| [deduplicates inherited skills and preserves child-only skills](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L241) | `prompts/nested-longest-and-skills`, `parent-isolated` |
| [allows an enabled child skill when the inherited copy is hidden](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L255) | `prompts/nested-longest-and-skills`, `parent-isolated` |
| [projects a recorded section after the appended instructions, in pi's wrapper format](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L267) | `prompts/parent-isolated`, `nested-longest-and-skills` |
| [skips an empty section, as pi's builder does](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L277) | `prompts/parent-isolated`, `nested-longest-and-skills` |
| [keeps the recorded sections when the caller mutates its own map](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L284) | Not ported. No capture fixture mutates the original options object after recording. |
| [drops a section a later recording no longer carries](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L294) | `prompts/live-parent-update` |
| [projects an inherited prompt's section through a child, once](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L303) | `prompts/parent-isolated`, `nested-longest-and-skills` |
| [refuses a section carrying pi's preamble or Anthropic's trigger pair](../../../packages/ext-claude-code/test/upstream/unit-prompt-capture.test.mjs#L316) | `prompts/guard-section`, `guard-context` |

#### `upstream/unit-prompt-guard.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [throws when a recorded custom prompt carries pi's preamble at a line start](../../../packages/ext-claude-code/test/upstream/unit-prompt-guard.test.mjs#L12) | `prompts/guard-custom` |
| [checks the custom text after replacing a matched inherited prompt](../../../packages/ext-claude-code/test/upstream/unit-prompt-guard.test.mjs#L23) | `prompts/guard-nested` |
| [throws when a context file carries the trigger pair](../../../packages/ext-claude-code/test/upstream/unit-prompt-guard.test.mjs#L41) | `prompts/guard-context` |
| [ignores either trigger path on its own](../../../packages/ext-claude-code/test/upstream/unit-prompt-guard.test.mjs#L56) | `prompts/singleton-doc`, `split-docs` |
| [ignores a mid-line mention of pi's preamble](../../../packages/ext-claude-code/test/upstream/unit-prompt-guard.test.mjs#L66) | `prompts/mid-line` |

#### `upstream/unit-prompt-stream.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [resolves the ack only after the write completes](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L25) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |
| [delivers messages in push order and ends after draining](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L50) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |
| [carries priority through to the SDK message](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L63) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |
| [rejects a push after end instead of hanging](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L72) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |
| [fail settles queued and in-flight acks](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L83) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |
| [settles the ack when the consumer abandons the stream](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L102) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |
| [keeps the first failure rather than the last](../../../packages/ext-claude-code/test/upstream/unit-prompt-stream.test.mjs#L118) | `original_helper_matrix` checks iterator order, acknowledgments, failure and termination. |

#### `upstream/unit-provider-registration.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [first session registers at activation](../../../packages/ext-claude-code/test/upstream/unit-provider-registration.test.mjs#L40) | `original_provider_through_stdio` |
| [later session registers at activation when its registry lacks the provider](../../../packages/ext-claude-code/test/upstream/unit-provider-registration.test.mjs#L46) | Not ported. No test registers the extension twice against differently populated registries. |
| [later session registers immediately even when the registry already has the provider](../../../packages/ext-claude-code/test/upstream/unit-provider-registration.test.mjs#L57) | Not ported. No test registers the extension twice against differently populated registries. |

#### `upstream/unit-querycontext.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [resetTurnState preserves turnToolCallIds](../../../packages/ext-claude-code/test/upstream/unit-querycontext.test.mjs#L15) | Not ported. Rust keeps outstanding IDs on `Live`, not on a mutable JavaScript `QueryContext`. `live` checks the resulting routing. |

#### `upstream/unit-queue.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [hands a handler the result that arrived before it, isError included](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L50) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [parks a handler that arrives before its result, then releases it](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L62) | `live` resolves pending handlers in reverse order. |
| [pairs parallel calls by tool_use id, not by call or delivery order](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L80) | `live` resolves pending handlers in reverse order. |
| [moves an id between the maps without ever holding it in both](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L98) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [leaves only the unanswered handler parked when a result never arrives](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L120) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [answers every parked handler and forgets queued results](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L136) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [unwedges a delivery parked on the steer ack, leaving no handler waiting](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L156) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [collects only the current turn, stopping at the previous assistant message](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L179) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [walks past user messages injected among the results, keeping isError](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L196) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [finds nothing when the turn's tools have not reported yet](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L212) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |
| [releases every parked handler for a turn scraped out of context](../../../packages/ext-claude-code/test/upstream/unit-queue.test.mjs#L227) | Not ported. `live` checks the output of the two-call exchange. No assertion inspects the helper maps or inserts a missing/rejected steer here. |

#### `upstream/unit-rate-limit.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [names each unified window with Claude Code's header abbreviation](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L25) | `streams/callback-error` |
| [keeps a window name Claude Code has no abbreviation for](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L51) | `streams/callback-error` |
| [reports a rejection in the headers, not the status code](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L57) | `streams/rate-rejection` |
| [hands every recorded event to the provider call's onResponse](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L80) | `streams/text` records the SDK rate-limit callback and model ID. |
| [finishes the turn when onResponse throws](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L92) | `streams/callback-error` |
| [reports each event before the next event of the call that owns the stream](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L146) | Not ported. No two active streams competing for held rate-limit events in the recording. |
| [drops an aborted query's held event instead of reporting it on the next query](../../../packages/ext-claude-code/test/upstream/unit-rate-limit.test.mjs#L196) | Not ported. No two active streams competing for held rate-limit events in the recording. |

#### `upstream/unit-session-cwd.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [returns the remembered cwd for its session only](../../../packages/ext-claude-code/test/upstream/unit-session-cwd.test.mjs#L14) | Not ported. No isolated cwd lookup/eviction test across multiple concurrent sessions or module instances. |
| [falls back to process.cwd() for null and undefined](../../../packages/ext-claude-code/test/upstream/unit-session-cwd.test.mjs#L21) | Not ported. No isolated cwd lookup/eviction test across multiple concurrent sessions or module instances. |
| [forget removes the entry](../../../packages/ext-claude-code/test/upstream/unit-session-cwd.test.mjs#L26) | Not ported. No isolated cwd lookup/eviction test across multiple concurrent sessions or module instances. |
| [shares the store across module instances via globalThis](../../../packages/ext-claude-code/test/upstream/unit-session-cwd.test.mjs#L32) | Not ported. No isolated cwd lookup/eviction test across multiple concurrent sessions or module instances. |
| [runs Claude Code in the cwd registered at session_start](../../../packages/ext-claude-code/test/upstream/unit-session-cwd.test.mjs#L42) | `recovery/stale` and `diverged-history` open the mirror in the registered cwd. |

#### `upstream/unit-session-integrity.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [no warnings when file round-trips correctly](../../../packages/ext-claude-code/test/upstream/unit-session-integrity.test.mjs#L15) | Not ported. Rust does not run the TypeScript post-write verification or emit its diagnostic UI warnings. |
| [warns when file is missing](../../../packages/ext-claude-code/test/upstream/unit-session-integrity.test.mjs#L20) | Not ported. Rust does not run the TypeScript post-write verification or emit its diagnostic UI warnings. |
| [warns on record count mismatch](../../../packages/ext-claude-code/test/upstream/unit-session-integrity.test.mjs#L27) | Not ported. Rust does not run the TypeScript post-write verification or emit its diagnostic UI warnings. |
| [warns on sessionId drift](../../../packages/ext-claude-code/test/upstream/unit-session-integrity.test.mjs#L34) | Not ported. Rust does not run the TypeScript post-write verification or emit its diagnostic UI warnings. |
| [warns on malformed JSONL](../../../packages/ext-claude-code/test/upstream/unit-session-integrity.test.mjs#L41) | Not ported. Rust does not run the TypeScript post-write verification or emit its diagnostic UI warnings. |

#### `upstream/unit-skills.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [formats skills and names the MCP read tool for provider queries](../../../packages/ext-claude-code/test/upstream/unit-skills.test.mjs#L17) | `prompts/nested-longest-and-skills`, `query-without-read` |
| [keeps the native read-tool instruction for isolated queries](../../../packages/ext-claude-code/test/upstream/unit-skills.test.mjs#L24) | Not ported. The Rust provider exposes SDK/MCP skills, not a native-read rendering entry point. |
| [emits nothing without a usable reader or visible skills](../../../packages/ext-claude-code/test/upstream/unit-skills.test.mjs#L30) | `prompts/nested-longest-and-skills`, `query-without-read` |
| [uses Pi's XML escaping](../../../packages/ext-claude-code/test/upstream/unit-skills.test.mjs#L36) | `streams/capture` |

#### `upstream/unit-stream-replay.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [produces the assistant text and a clean stop](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L72) | `streams/text`, with init ID retention separately checked by `recovery/effort-failure`. |
| [reports usage and captures the session id](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L81) | `streams/text`, with init ID retention separately checked by `recovery/effort-failure`. |
| [estimates the cost Claude Code itself reports at list prices](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L92) | `streams/text`, with init ID retention separately checked by `recovery/effort-failure`. |
| [surfaces the ${name} turn's thinking tokens as usage.reasoning](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L107) | `streams/text`, `single-tool`, `parallel-tools` |
| [ignores counts from cycles that belong to the next pi turn](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L121) | `streams/text`, `single-tool`, `parallel-tools` |
| [surfaces the tool call under its pi name and ends the turn on it](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L134) | `streams/text`, `single-tool`, `parallel-tools` |
| [keeps every parallel call, in emission order](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L147) | `streams/text`, `single-tool`, `parallel-tools` |
| [leaves nothing unmapped when the served tool list is empty](../../../packages/ext-claude-code/test/upstream/unit-stream-replay.test.mjs#L160) | Not ported. The fake does not replay the full parallel fixture with an empty served-tool list. |

#### `upstream/unit-summary-cwd.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [concurrent native ${operation} queries use their owning session's cwd](../../../packages/ext-claude-code/test/upstream/unit-summary-cwd.test.mjs#L15) | Not ported. No concurrent compact and tree summaries with overlapping session ownership. |

#### `upstream/unit-sync-shared-session.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [takes the clean-start path when a transcript system message precedes the first user message](../../../packages/ext-claude-code/test/upstream/unit-sync-shared-session.test.mjs#L24) | Not ported. The recovery cases use user/assistant/tool histories. No dedicated shorter-context, system-message cursor or attachment case. |
| [keeps cursor arithmetic consistent when system messages punctuate the history](../../../packages/ext-claude-code/test/upstream/unit-sync-shared-session.test.mjs#L42) | Not ported. The recovery cases use user/assistant/tool histories. No dedicated shorter-context, system-message cursor or attachment case. |
| [starts a fresh session for a shorter context and preserves the parent's](../../../packages/ext-claude-code/test/upstream/unit-sync-shared-session.test.mjs#L81) | Not ported. The recovery cases use user/assistant/tool histories. No dedicated shorter-context, system-message cursor or attachment case. |
| [does not report a count mismatch when a rebuild carries an attachment](../../../packages/ext-claude-code/test/upstream/unit-sync-shared-session.test.mjs#L119) | Not ported. The recovery cases use user/assistant/tool histories. No dedicated shorter-context, system-message cursor or attachment case. |

#### `upstream/unit-transcript-replay-order.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [re-emits sections in canonical order after a delete-then-re-add reorders the Map](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L72) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [ranks a section pi does not know about after cwd](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L79) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [puts a late-introduced custom section after cwd, matching pi's builder order](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L83) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [keeps a custom section appended after the built-ins](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L92) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [uses a recorded custom order to recover the exact capture key](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L101) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [leaves a changed custom section unmatched even when its length is unchanged](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L121) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [renders the canonical head alone unchanged (fresh-session shape)](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L140) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [joins text-array content like string content](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L150) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [reconstructs the tool set through removals and re-adds](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L159) | Not ported. No system-state patch sequence in the stream fixture. Custom section order recovery from earlier captures is not implemented. |
| [returns a context without system messages unchanged (systemless call shape)](../../../packages/ext-claude-code/test/upstream/unit-transcript-replay-order.test.mjs#L175) | `streams/capture` and `history` pass systemless contexts through normalization. |

#### `upstream/unit-unfinished-tool-call.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [is not dispatched to pi, and does not end pi's turn](../../../packages/ext-claude-code/test/upstream/unit-unfinished-tool-call.test.mjs#L63) | `streams/cut-and-resume` |
| [is replaced by the resumed message's call, which ends the turn](../../../packages/ext-claude-code/test/upstream/unit-unfinished-tool-call.test.mjs#L82) | `streams/cut-and-resume` |
| [is replaced by a resume that arrives as an assistant message instead](../../../packages/ext-claude-code/test/upstream/unit-unfinished-tool-call.test.mjs#L108) | `streams/cut-and-fallback` |
| [leaves a sibling call that did close to be dispatched](../../../packages/ext-claude-code/test/upstream/unit-unfinished-tool-call.test.mjs#L126) | `streams/completed-sibling` |
| [still dispatches a tool call that does close, with its full arguments](../../../packages/ext-claude-code/test/upstream/unit-unfinished-tool-call.test.mjs#L147) | `streams/single-tool`, `cut-and-resume` |

#### `upstream/unit-unserved-tool-use.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [is skipped, and only the retry under the served name reaches pi](../../../packages/ext-claude-code/test/upstream/unit-unserved-tool-use.test.mjs#L48) | `streams/served-retry` |
| [does not end the pi stream, so the turn continues into the retry](../../../packages/ext-claude-code/test/upstream/unit-unserved-tool-use.test.mjs#L61) | `streams/served-retry` |
| [is skipped on the assistant-message path too](../../../packages/ext-claude-code/test/upstream/unit-unserved-tool-use.test.mjs#L73) | `streams/served-fallback` |

#### `upstream/unit-usage.test.mjs`

| Original test | Rust coverage |
| --- | --- |
| [reads the nested thinking count onto usage.reasoning](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L23) | `streams/text` checks the final usage and cost against the original. |
| [leaves reasoning untouched when the frame carries no details](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L29) | `streams/usage-patches` |
| [maps the four flat counters](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L35) | `streams/text` checks the final usage and cost against the original. |
| [keeps reasoning out of the token total](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L45) | `streams/text` checks the final usage and cost against the original. |
| [only overwrites counters the frame actually carries](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L52) | `streams/usage-patches` |
| [bills the counters and never the reasoning tokens](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L60) | `streams/text` checks the final usage and cost against the original. |
| [bills 1h cache writes at twice the input rate](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L69) | `streams/text` checks the final usage and cost against the original. |
| [keeps the 1h split when a later frame omits it](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L79) | `streams/usage-patches` |
| [keeps reasoning when a later frame carries none](../../../packages/ext-claude-code/test/upstream/unit-usage.test.mjs#L87) | `streams/usage-patches` |
