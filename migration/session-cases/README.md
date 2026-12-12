# Session comparison

These are black-box recordings of the built TypeScript daemon, version `0.8.15`, managed by `@felan-ai/felan` `0.42.2`, with Pi 1.8.0. They were recorded again on 2026-12-06 after main was merged into the port branch (ADR-040). `k20/reference/close-child-question` is the one recording kept from the earlier build, because its recorder excludes it. The default fixture runs a local Unix daemon with a scripted OpenAI completions provider and the three M1 extensions. They do not use a model account. The protocol is v1. The equivalence and isolation requirements are in `docs/rust/DECISIONS.md`, ADR-005, ADR-007 and ADR-008.

## Run

Use Node `22.23.4` and this worktree's existing `dist` directories. Run one command at a time from the worktree root. No package installation, build, daemon CLI command or live daemon lookup is needed.

```sh
node migration/tools/session-compare/run.mjs record --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon-cmd /absolute/path/to/daemon
node --test migration/tools/session-compare/compare.test.mjs
```

`FELAN_COMPARE_HOST` selects a host and its recordings:

| Host | Extensions and cases | Recordings |
| --- | --- | --- |
| `m1` or unset | Three extensions, 30 cases | `reference/` |
| `k4` | Thirteen extensions, 33 cases in `scenarios/` and `scenarios-k4/` | `reference-k4/` |
| `k4-title` | The original twelve plus session title. Both cases wait for the generated title before listing or renaming the session. | `reference-k4-title/` |
| `k7` | The M1 host with ten provider cases in `scenarios-k7/` | `reference-k7/` |
| `k7b` | The M1 host with setup cases in `scenarios-k7b/` | `reference-k7b/` |
| `k8` | The K4 host plus RTK, web access, browser and MCP, with their cases in `scenarios-k8/`. `config-definitions` reads the configuration schemas these extensions contribute. `cbm-absent` checks that the retired Codebase Memory tools and command are absent and that plain `grep` still works. | `reference-k8/` |
| `k9` | The M1 host with remote connector cases in `scenarios-k9/`. | `reference-k9/` |
| `k16` | The llama.cpp router runs on loopback. The management and refresh failure cases wait for `catalog.updated` after the run becomes idle because the daemon can publish it separately. | `reference-k16/` |
| `packaged` | `packaged-catalog` uses `apps/felan/src/host.json` unchanged and captures the tools, slash commands, config and host status. `packaged-prompt` runs a prompt with a tool call on it and compares the provider requests byte for byte, with the powerline footer switched off by a user setting, because the number and moment of its intermediate redraws depend on I/O timing. The user host cases exercise agent-directory lookup, missing or incompatible required services, and disabled tasks. | `reference-packaged/` |

Powerline and session title publish in the background. The original cases do not wait for them. The dedicated cases compare every frame, including the ones before each wait. Five TypeScript runs of `generated-title` received the title request before the agent request. The provider gives each its own scripted answer and compares the HTTP bodies in arrival order. No host loads account credentials. The K4 fixtures create an empty savings directory to avoid a failed background read at shutdown.

For settled TUI screens with all fifteen extensions, run `node migration/tools/tui-compare/run.mjs --host-config migration/session-cases/tui/host.k4.json`. The thirteen-extension `host.k4.json` in this directory is for frame comparisons.

`record` runs each selected scenario twice in separate fresh environments. It writes new references only after all selected pairs match under the rules below. If a reference already exists, it checks the reference instead of overwriting it. Do not edit recorded output to make a port pass. Changing the reference behavior requires approval and a new ADR.

`FELAN_COMPARE_ONLY=s01,s04` limits either command to the named cases. To refresh changed scenario inputs, use `record --daemon ts --refresh` with the host and case selectors. The runner still requires two matching TypeScript executions before it replaces any selected reference. In compare mode, `FELAN_COMPARE_KEEP=/tmp/some-dir` saves the daemon's artifacts in one folder per completed case so they can be diffed against `reference/`. A case that fails before capture finishes writes nothing.

The K8 browser cases use a stub `agent-browser` 0.37.1 for the full core skill and an interactive snapshot. The authorization case advertises no form support, so consent fails before either daemon can inspect Chrome. None of the cases starts or connects to a browser.

`compare` runs each case once and reports the first differing line and column in each unequal artifact, or the operation that could not complete. It continues with subsequent cases and exits nonzero on any failure. A reference run is installation-specific: the provider prompt contains the canonical cwd, the protocol principal contains the UID, and the composition digests include installed module URLs. These references use macOS and `/private/tmp`. A different checkout path, OS, account or package build can produce real byte differences. The runner does not disguise them as Rust parity.

The native compaction cases in `scenarios-native-compaction/` run only on M1. With the session-compaction extension loaded, the verified-summary request includes real entry IDs that differ between two TypeScript runs. Provider requests are never normalized. The K4 frame catalog keeps the extension enabled, and the K4 tmux cases exercise its verified summaries.

## Cases and artifacts

| Case | What runs |
| --- | --- |
| s01 | Exchange hello and host status, create, attach, stream `Hello` and ` 🌍`, detach, reattach and close. A detached connection cannot close the session. |
| s02 | Call `read` on `fixture.txt` in the fixture cwd. Send the tool result to the provider before the answer. |
| s03 | Call `bash` with `printf violet`. Capture its status, stdout and the follow-up answer. |
| s04 | Call `ask_user`, wait for the requested form and submit `violet` with `interaction.answer`. |
| s05 | Wait for `One`, then cancel that run. The server holds the rest of the SSE stream until the connection closes. |
| s06 | After the first text delta, a second connection sends hello and attaches. The provider sends the suffix only after that attach returns. Both connections observe the terminal run. |
| s07 | After the first prompt finishes, list sessions and fetch history at the current revision and branch. Stop with `SIGTERM`, wait for exit zero, launch a new instance on the same store, reattach and prompt again. |
| s08 | Use `TaskList` and `TaskGet` on an empty graph. The second call exercises the missing-task result. Neither call puts a newly allocated random task ID into the next HTTP body. |
| s09 | Run the built `cli.js --daemon-runtime <directory> --mode json "Say hello."`. Record both real client connections, both directions, and stdout. |

| Case | What runs |
| --- | --- |
| compact-cancelled | Reject compacting an empty session, then cancel during the summary and verify that the queued steer is discarded. |
| compact-manual | Reject an unavailable method, then compact with custom instructions and wait for the run to settle. |
| compact-threshold | Use a smaller model context window. The second turn crosses the compaction threshold, writes a summary and settles without another agent response. |
| compact-overflow | Return a context length error. Check that the summary and split-turn prefix replace the failed attempt in the next request. |
| compact-branch | Select an earlier assistant entry and summarize the abandoned branch. |

The session operations have five more cases:

| Case | What runs |
| --- | --- |
| session-tree | Prompt twice, fork before the second user message, and verify the fork ends after the first answer. Label that answer, select it, and prompt again. Clone the full tree and reload the source without an attachment. |
| session-files | Export the active branch as JSONL and import it as a new session. Delete the original, check that only the import remains listed, and try to attach to the deleted session. |
| session-export-html | Prompt once and export the conversation to standalone HTML. Compare the full template and the embedded conversation data. |
| session-legacy | List an unregistered Pi transcript seeded under the per-cwd legacy directory. Verify its title and first user message without opening it or calling the model. |
| session-cross-open | Prompt with the selected daemon, stop it, and attach and prompt with TypeScript on the same store. Stop TypeScript, launch the selected daemon again, and read both turns. With `--daemon-cmd` the order is Rust, TypeScript, Rust. The reference uses TypeScript for all three launches. |

To run just these cases:

```sh
FELAN_COMPARE_ONLY=session-cross-open,session-export-html,session-files,session-legacy,session-tree node migration/tools/session-compare/run.mjs compare --daemon ts
```

`idle-eviction` detaches and waits for the real eviction timer. The driver reads the fixture database without writing to it before the client lists and reattaches to the session. `process-control` lists a live foreground shell, reads its output, attempts a write and stops it. A foreground `shell.execute` does not open stdin, so that write returns `indeterminate` after dispatch. The tmux `process-control` case sends stdin to a background PTY.

The detached-process scenario in `tools/session-compare/live-process.test.mjs` starts background bash without a PTY, lists it, reads a byte range, rejects a write to stdin, stops it and checks the killed notice. It runs the same protocol assertions on both daemons. This case does not use a recording because the tool's random job ID enters the next model request, whose bytes the recorder does not normalize.

```sh
FELAN_TEST_DAEMON=ts node --test --test-name-pattern='detached background process' migration/tools/session-compare/live-process.test.mjs
FELAN_TEST_DAEMON=/absolute/path/to/daemon node --test --test-name-pattern='detached background process' migration/tools/session-compare/live-process.test.mjs
```

`restart-running` and `restart-question` kill the child daemon with `SIGKILL`, wait for its exit and launch a new instance on the same isolated store. The first case checks the interrupted run ID. The second answers the recovered question and checks the continuation run. In two TypeScript recordings the recovery expiry time and generated interaction UUID differed. The comparison recognizes `expiresAt` only on a known interaction; a continuation's `interaction` and its `automation` origin's `interaction:<id>` must refer to an interaction ID present in the captured events. Neither rule changes model request bodies.

Each scenario contains `steps` and one `provider` entry per expected POST. `send` supplies `op`, `params` and an optional `session`; the driver adds `v` and a fresh UUIDv7 `id`. It waits for the correlated accepted reply. `save` binds dotted field paths from a reply or event. Strings beginning with `$` reference these bindings or the fixture's cwd, client version, wire target and current daemon identity. `wait` matches all its dotted field predicates against frames since the last send on that connection, including frames that arrived before the reply. `expect` checks dotted fields of the matched frame. `reject` requires a rejected reply with the given error code. The `on` field selects the connection. `restart: "ts"` switches to TypeScript. `restart: true` launches the selected daemon again. Completion requires an idle update for the prompted **run ID**; attach can emit an earlier idle update with no run ID.

Each provider entry supplies ordered `parts`, optional `finish` and optional `usage`, or an HTTP context-length `error`. A scenario can set its scripted `model.contextWindow` and merge `model.settings` into the default fixture settings. A part carries `text` or a function `tool`, its `id` and `args`. A `delay` is in milliseconds. An `after` part waits for the driver's named `release` or a closed response. The runner opens only a loopback listener on an OS-assigned port. It installs `models.json` and `settings.json` in the isolated agent directory. `m1/script` uses `openai-completions`, the loopback `/v1` URL and a dummy local key. `host.m1.json` keeps the packaged services, including the memory scheduler service, but loads only `ext-ask-user`, `ext-tasks` and `ext-background-bash` as extensions.

A scenario with a `tools` map replaces `PATH` with a private fixture directory followed by `/usr/bin:/bin`. Each entry is an executable name and a version. The executable only answers `--version`, printing its name and version. An empty map restricts the fixture to system executables. `setup-api-key` uses an empty map, and `setup-catalog-versions` exercises the catalog with synthetic versions of the optional tools.

### Provider cases

Run the K7 catalog separately. The default comparison still selects M1.

```sh
FELAN_COMPARE_HOST=k7 node migration/tools/session-compare/run.mjs compare --daemon ts
FELAN_COMPARE_HOST=k7 node migration/tools/session-compare/run.mjs compare --daemon-cmd /absolute/path/to/daemon
```

| Case | What runs |
| --- | --- |
| `openai-responses` | Read `fixture.txt` and send the tool result to `/v1/responses`. |
| `codex-responses-sse` | Read `fixture.txt` and send the tool result to `/v1/codex/responses` over SSE without opening a WebSocket. The server waits for the user message before sending the tool call and for the tool result before the final answer. |
| `codex-websocket-continuation` | In `auto` mode, send two prompts on one connection. The second frame names the previous response ID and sends only the new input. |
| `codex-websocket-tool` | In `websocket` mode, send a read tool result back on the same connection. This mode sends the full context again. |
| `codex-websocket-reconnect` | Close the socket after the first prompt and wait for the close handshake. The second prompt opens a fresh socket and sends the full context. |
| `codex-websocket-fallback` | Reject the upgrade with HTTP 503. The daemon completes the prompt over SSE. The provider requests and client and server frames match; the transcript differs because TypeScript stores its WebSocket exception and stack. |
| `anthropic-messages` | Read `fixture.txt` and send the tool result to `/v1/messages?beta=true`. |
| `provider-switch` | Prompt with Completions, switch to OpenAI Responses, and prompt again in the same session. |
| `provider-unauthorized` | Return HTTP 401 and check that the turn ends with an assistant error. |
| `provider-shell-key` | Resolve `!printf local-fixture` from `models.json` and check that the fixture receives its output as the Bearer key. |

K7 scenarios select the provider adapter with `model.api`. `model.extraProviders` adds loopback providers for model switches. `model.compat` sets the fixture model's compatibility flags. `codex-startup-memory` on the k8 host uses it to enable system messages in the middle of a conversation, the case in which the order of the system prompt and a hidden message sent at session start shows in the request. The Responses cases attach to an empty Pi transcript with a fixed session ID so `prompt_cache_key`, `session-id` and `x-client-request-id` compare without normalization. The Codex token is an unsigned fixture value with a synthetic account ID. The server checks fixture authentication without recording authorization or API key headers.

K7 adds provider-specific headers to the existing `accept` and `content-type` capture. It records protocol and routing headers when present, including Anthropic version and beta, Codex beta, originator and account ID, and the Responses affinity headers. It does not record SDK telemetry or transport headers such as `host`. For zstd requests, `bodyBase64` holds the exact compressed request bytes. `body` holds the decoded JSON text without reserializing it. The comparison checks both fields, the selected headers and the full request path without normalization.

A WebSocket upgrade has a `connection` number in open order, starting at 1. Each client frame records that number and its exact text in `body`. A refused upgrade has `upgrade: "refused"` instead of a connection number. The fixture checks each scripted frame's expected `connection` and `previousResponse` against what the client sent. The `disconnectProvider` step closes a connection by number and waits for the client to acknowledge the close.

### Remote cases

The `k9` host uses a mock platform at `127.0.0.1:39179`. The fixed port appears in pairing results and persisted configuration. The fixture accepts only synthetic credentials in isolated storage. `waitForPlatform` waits for a given HTTP `path` or Phoenix `event`, with an optional `count`. With `path` and `seq` it waits for a publish request that carries the event with that sequence number, however the daemon cut its requests.

| Case | What runs |
| --- | --- |
| `remote-configure` | Read `remote.status`, change the host's default with `remote.configure`, then override sharing with `session.remote`. |
| `remote-publish` | Share a session with a fixed transcript and publish its message history and current state. |
| `remote-prompt` | Deliver a command hint over Phoenix, claim a prompt for the shared session, and wait for an accepted command outcome and an idle run. |
| `remote-restart` | Hold the first publication response, crash the daemon with the unacknowledged rows in SQLite, then restart it with the same isolated credential and verify that it sends the same sequence again. |
| `remote-pair` | Start browser pairing without opening a browser, approve the first poll, and wait for token exchange, registration, the Phoenix join and command claims. Confirm `remote.status` reports the paired host. |

`platform-http.jsonl` captures each HTTP call in arrival order. The fixture checks the body against its canonical JSON before capture and checks the authorization headers without storing them. `platform-websocket.jsonl` captures upgrade paths and the exact outgoing Phoenix frame bodies.

### Artifact files

Each `reference/sNN/` has:

- `client-frames.jsonl` and `server-frames.jsonl`. Each line contains a connection label and its frame. Order within each file is capture order. The launch handshake is separate from application traffic. For s09 a preload observes socket writes and incoming `data` in the CLI process. It leaves the actual peer connection and peer checks intact. It refuses client lifecycle controls and fallback daemon launches.
- `provider-requests.jsonl`. Each line has method, path, selected `accept` and `content-type` headers, and `body`. `Buffer.from(record.body, 'utf8')` recovers the exact request bytes, not a reserialization of the request JSON. Invalid UTF-8 is an error. No authorization headers are recorded. Each POST supplies all 17 tools, including the seven coding tools and the tools of the three named extensions. A case that makes no model calls has an empty file.
- `transcripts/N.jsonl` and `transcripts/paths.json`. The numbered files are byte-for-byte copies in control store row order, followed by any unregistered files in path order. The path list records their original locations relative to the agent directory. A case expects one transcript unless it sets `transcriptCount`.
- `exports/session.jsonl` in `session-files`. The daemon writes it to `$exportPath`, a path in the fixture's work directory. The capture keeps the export even after the original transcript is deleted.
- `exports/session.html` in `session-export-html`. It keeps the original HTML. The comparison checks every byte outside the `session-data` payload. It decodes the base64 payload and compares the embedded JSON with the same ID and clock rules as the transcript. The payload's `leafId` uses the branch ID rule and must point to the same entry.
- `control-store.json`. After graceful shutdown, the runner opens `daemon-control/control.sqlite` read-only, enumerates all tables by name and dumps every column and row in rowid order. Empty tables remain present. Embedded JSON remains SQL text in this artifact.
- `memory/current/` and `memory/projection/N/` capture the Markdown files in the canonical wiki and the projection for transcript `N`. The comparison checks the original Markdown bytes.
- `memory/run/manifest.json` captures the retained run manifest. It names the worker's journal under `transcripts/`. The same capture includes the canonical wiki without requiring a session projection.
- `memory/run/locks.json` lists both writer-lock directories after a crash and restart. The runner also checks that the owner file still belongs to the crashed process and has not changed.
- `cli-output.jsonl` in s09. This is the real client's stdout, not a reconstruction from the server frames.

## Normalization

`normalization.json` lists the allowed differences. `normalize.mjs` applies them in memory to both runs; the artifacts retain their original bytes.

- A host registers with the platform under the machine's host name, which changes with the network the machine is on. In `platform-http.jsonl` the `name` of a pairing, token or registration body gets a token. The committed recordings hold the placeholder names `felan-host.test` and `felan-host-two.test` where the recording machine's host name was.
- Version 4 and 7 UUIDs in the listed identity fields map to numbered tokens shared across artifacts in one case. UUID versions and references still have to agree. Only eight-digit entry IDs found in a captured Pi transcript or JSONL export get entry tokens. A copied entry keeps the same token across files. The tree parent, label target and copied transcript source must still refer to the correct entry or session. Compaction's `firstKeptEntryId` and a branch summary's `fromId` also have to refer to the same entries. A transcript filename keeps its directory, session ID and suffix; only its ISO filename timestamp gets a time token.
- Named millisecond clocks, ISO `timestamp` strings, the SQLite `meta.clock` string and nonnegative `durationMs` numbers get typed tokens. Both integer and fractional durations use `<elapsed-ms>`. `occurredAt` is one of those clocks. The remote connector stamps a published change with its wall clock, except a backfilled message, which carries the message's own timestamp. The token hides that distinction, so a Rust test in `felan-remote` checks it. No rule ignores revisions, sequence numbers, code point offsets, unverified token counts, costs, exit codes or model names.
- The built-in `llama` command in an attach or catalog update has the exact TypeScript module path relative to the checkout in `fixture.json`, truncated to 128 UTF-8 bytes. The comparator checks that path before replacing it. Older captures use the recorded checkout in `normalization.json`. An inline Rust source still requires the declared difference.
- When either capture runs on Linux, a foreground shell's first noncontrollable update uses a separate pending-time token if a later controllable update for the same process verifies the launch. The pending time cannot follow the launch time. Other observations of the launched process must still match each other. A comparison between two macOS captures still checks the original clock tokens.
- A Codex transport failure before streaming, followed by SSE, can report the raw byte count of the fallback POST. The comparator verifies that count against the captured body next to a refused or stalled WebSocket upgrade. It then compares the byte count after replacing fixture paths in the body.
- In a no-prompt attach with the default scripted model and a single hidden memory entry, Powerline estimates context from the startup transcript. The comparator verifies the attach's session, branch and model, and runs Pi's estimator on that branch. The context item's JSON, both status values and their fallback text must all report that raw count and percentage. Only those verified fields get the estimate with fixture paths replaced. The model window, transcript and other presentation fields still compare.
- In a codemode tool result's text, `Wall time <number> seconds` becomes `Wall time <seconds> seconds`. The rule follows that result into projected frames and model requests. Other tool results and other message text keep their bytes.
- The control store hashes request payloads that include fresh IDs. The runner verifies a stored digest against the original request using the built `canonicalRequestPayload` before substituting a digest token. The internal `host.stop` comes from `SIGTERM` and uses the matching hello identity and `mode: "drain"`. A crash can leave a hello without a corresponding stop. The byte count remains exact. The runner also checks the request retention deadline against `requestRetainUntil`.
- An MCP authorization link in a form's `markdown` carries a random OAuth `state` and the PKCE `code_challenge` of a random verifier. Two TypeScript runs differ in both. Only those two query values get tokens. The fixture authorization server checks that the verifier sent to the token endpoint hashes to the challenge it received, so the pairing is still verified.
- A `ui.action` request names its element in `elementId` by the random identifier the daemon gave the presentation. It gets the same tokens as the presentation's `id`, so an action aimed at another element is still a difference.
- `ord` in `control-store.json` numbers every row write. After a tool call starts a subagent, the daemon writes the child session's row when the tool runs and the projection row of the parent's streamed message when its 25 ms projection timer fires, about 5 ms later. In about one of eight full runs the timer wins, on either daemon. When that message row directly precedes the child's row, the comparison exchanges their two numbers, so both orders compare equal. No other write number is changed (ADR-028).
- With the memory extension loaded, a daemon reports a run idle only after the extension has recorded its checkpoint, and publishes the run's last messages when its 25 ms projection timer fires. The two take about equally long, so the idle frame comes before or after that flush on either daemon. In a capture whose attach snapshot lists the `memory` command, the comparison moves an idle frame behind the `message.completed`, `branch.updated` and `tool.updated` frames that directly follow it in the same session, and renumbers `rev` and the branch history revision of that group. Nothing else differs between the two orders: the control store, the transcripts and the provider requests are identical (ADR-029).
- A savings dashboard (a document with the hint `felan.savings-dashboard`) is generated at the wall-clock time of the run and its ranges end today. In its encoded `data.dashboard` the `generatedAt` instant gets a token. Each range's `from` and `to`, the periods of a daily trend, and the `lastDay` of a current session without measurements are compared as day offsets from the generation date, so a run that crosses UTC midnight compares equal. Measured dates, monthly trend periods and every amount are compared as they are.
- An insights dashboard (a document with the hint `felan.insights-report`) is generated at the wall-clock time of the run. In its encoded `data.dashboard` the values of `generatedAt`, `range.from` and `range.to` get tokens, and so do the dates in the `Range:` line of its `markdown`. Nothing else in the document is replaced. The scenarios seed a transcript whose entries are dated 2022 and that already has a thinking-level entry, so the daemon appends nothing on attach and every session time, total and row is compared.
- In the hidden `felan-memory-context` message, `/storage/sessions/<uuid>/.memory` contains a freshly allocated UUID. The comparison replaces only that UUID when it refers to the same generated transcript. It applies the same replacement to the exact copy of the message in the request body. It does not change paths from fixtures, tools, descriptions or the system prompt.
- A retained memory journal's own `sessionFile` reference and path list entry contain its creation time and generated session ID. The comparison replaces only those values. In retained run metadata it also replaces wall-clock `startedAt` and `finishedAt` ISO values. The checkpoint's filename, leaf and digest still compare.
- The memory worker's `message.sections.cwd` names its staging workspace. The comparison replaces only the generated run UUID when the path points to that worker's retained session. It makes the same replacement in the matching cwd section at the end of the provider's leading system message.
- Apart from the exact fixture paths, the memory references above and codemode result timings, provider request bodies keep their bytes. JSON must retain its key order, serialization and line boundaries. The recorder permits no order or line-count noise in these cases. `record-noise.json` counts changed raw lines by artifact in the two accepted runs. A line counts as value noise only if its normalized output matches. The absence of lines for an event is not a value difference.

## Declared differences

`declared-differences.json` lists what a Rust daemon does not reproduce. Each entry names its ADR in `docs/rust/DECISIONS.md`:

- `composition.providerDigest`, and the extra `host.status` request the real TypeScript client sends after hello when that digest differs from its own (ADR-017). The value gets a token on both sides and the request is dropped with its reply.
- Usage on a streaming delta event (ADR-022).
- The stack, error text and key position of a stored transport failure diagnostic (ADR-026).
- The place of the `diagnostics` key in a stored message with a Bedrock response failure (ADR-035).
- The boundaries between a session's publish requests to the platform (ADR-030). Consecutive `publish_session_events` requests for one session are joined into one with all their events and the last session row.

`compare --daemon-cmd` applies them before comparing, so differences after them stay visible, and prints every declared difference it applied. `record` and `compare --daemon ts` never read the file. Adding an entry needs a new ADR and the user's approval.

## Isolation and launch contract

The runner must create `/tmp/felan-session-compare-m1` with a nonrecursive, exclusive `mkdir` and mode `0700`. If anything exists at that path, including a symlink or another run, it fails before launching a child. It never adopts or deletes an existing fixture. The basename stays fixed because the model sees the cwd. Each new case gets a new directory inode and a new store. Restart steps keep the fixture between launches and wait for the previous daemon to exit before starting the next one.

Let `R` be that canonical directory and `D = R/rt`. The child cwd is `R/work`. Both the daemon and CLI get a new environment. Only `PATH` comes from the caller. `HOME=R/home`, `TMPDIR=R/tmp`, `FELAN_AGENT_DIR=D/agent`, `PI_CODING_AGENT_DIR=D/agent` and the XDG directories all point inside `R`. `TZ=UTC`, `LANG=en_US.UTF-8`, `SHELL=/bin/bash`, `CI=1`, `PI_OFFLINE=1`, `PI_SKIP_VERSION_CHECK=1` and `FELAN_SKIP_VERSION_CHECK=1` complete the environment. The runner supplies a `NODE_OPTIONS` preload that refuses non-fixture targets and points the TypeScript account home and coordinator into `R`. It does not inherit provider keys, compile cache, shell startup options or account settings. Use only a trusted binary with `--daemon-cmd`. This runner is not an OS sandbox for arbitrary software.

1. Execute `node apps/felan/dist/daemon-host.js TARGET --host-config D/agent/host.json` or `BINARY TARGET --host-config D/agent/host.json`. `TARGET` is **one argv string** containing JSON with `kind: "isolated"`, `directory: D`, `namespaceId: "cli-"` plus the first 32 lowercase hex digits of SHA-256 of `D`, and `storeRoots: [D]`. The launcher copies the host file into the namespace so the real client independently resolves the same composition. No shell interprets the arguments. `runDaemonProcess` accepts at most one each of `--host-config PATH`, `--replace IDENTITY_JSON` and `--foreground` after the target, rejects unknown or duplicate flags, and bounds the target and option values to 65,536 string units. The installed detached launcher additionally requires a bounded absolute config path. Foreground mode prints status instead of using fd 3; M1 never sets it. See `apps/felan/src/daemon-host.ts:6-22`, `apps/daemon/src/daemon/main.ts:9-59`, `apps/daemon/src/daemon/supervisor.ts:23-42` and `apps/felan/src/client-application.ts:36-42`.
2. Start the service, own the isolated store and listen on `D/runtime/ipc.sock`. In background mode fd 3 is a **bidirectional** stream. Write one UTF-8 JSON object and LF, equivalent to `{control:1,re:"launch",identity,daemonVersion,supportedProtocol:1,state:"ready",outcome:"accepted"}`. `identity` has `namespaceId`, fresh `instanceId`, canonical `agentDir` and `rootSet`. Do not put readiness on stdout. The launcher validates the schema, requires the pinned namespace and agent directory, and checks the ready/accepted receipt. M1 additionally requires exactly `[D]` as the reported roots. See `apps/daemon/src/daemon/ipc.ts:258-262`, `packages/session-protocol/src/control.ts:16-23` and `apps/daemon/src/daemon/target.ts:167-177`.
3. While fd 3 remains open, answer a separate authenticated endpoint probe. It sends `{control:1,id,op:"host.status",params:{expected:identity}}` and requires the same `re`, identity, `supportedProtocol:1`, `state:"ready"` and `outcome:"accepted"`. The launcher bounds the readiness frame to 16,384 bytes and the default readiness wait to 10 seconds; the probe gets the smaller of the remaining budget and 2 seconds. It then writes exactly one binary byte `0x01` on fd 3 and closes the channel. The child checks ownership before publishing and after the acknowledgement. EOF, an invalid byte sequence, an error or no acknowledgement within 10 seconds fails startup. See `apps/daemon/src/daemon/ipc.ts:282-315` and `apps/daemon/src/daemon/supervisor.ts:44-93`.
4. Keep running until `service.stopped`. `SIGINT` and `SIGTERM` request a graceful `host.stop` in drain mode with the daemon's own identity. They are not instructions to abandon the store. A normal stop exits zero. Startup exceptions in the installed entrypoint set exit code 1. Readiness failure, uncaught exception or unhandled rejection marks failure and requests shutdown. A rejected or failed signal shutdown also marks failure; a blocked service can remain alive. Once stopped after failure, exit code is 1. There is no separate success code for restart. See `apps/daemon/src/daemon/main.ts:33-49`, `apps/daemon/src/daemon/service.ts:194-210` and `apps/felan/src/daemon-host.ts:19-23`.

The runner retains child handles, signals only its own child or process groups, and waits for normal shutdown before opening SQLite. Error and interruption cleanup kills remaining owned groups. It removes its fixed fixture only if the inode is still the one it created. For every session connection it checks the canonical isolated target and endpoint before calling the authenticated Unix connector. The CLI always gets `--daemon-runtime D`; its capture preload checks the isolated hello target before writing it. The recorded hellos and the returned identities provide an audit of which namespace was used. The TypeScript implementation takes its normal coordinator locks and updates the claims ledger inside the fixture. The launcher preload prevents it from using the account-wide coordinator. See `apps/daemon/src/daemon/ownership.ts:93-121` and `apps/daemon/src/daemon/target.ts:106-158`.

## What the TypeScript client accepts

ADR 0046 separates wire compatibility from an installed build match. There is one idle replacement condition in today's code that the ADR does not describe. The behavior below follows the implementation, including that condition.

1. **Resolve the target and authenticate the transport.** The client pins an explicit expected identity if supplied. For a Unix target it checks private runtime paths, pins ancestors, rejects an endpoint other than an owner-only socket for the expected UID, verifies the peer UID and rechecks the pins after connecting. Windows is outside M1. There the client verifies private endpoint metadata, a live namespace lock and its generation, checks elevation and performs the binary mutual-authentication handshake on the named pipe. It does not fall back to unauthenticated transport. See `apps/felan/src/client/client.ts:125-135`, `apps/daemon/src/daemon/ipc.ts:14-18,92-118,128-175`, `apps/daemon/src/daemon/native-ownership.ts:162-195` and `apps/daemon/src/daemon/ipc-handshake.ts:38-69`.
2. **Handle absence, not an arbitrary connection failure.** An explicit connect with launch authority and no expected identity may start a daemon on `ENOENT`, `stale_endpoint` or `unavailable`. A launch receipt pins this attempt's instance. On `launch_failed` it may try connecting up to three times to a concurrent winner. Elevation mismatch is terminal. Automatic reconnects do not launch. An unpinned established client can follow a restart. See `apps/felan/src/client/client.ts:142-143,207-227,239-274,318-328`.
3. **Exchange hello.** Send `v:1`, `id`, `op:"hello"` and `params` containing `clientVersion`, `protocol:1`, client `kind`, supported `interactionKinds`, optional UI `capabilities`, and the wire target. The isolated wire target is `{kind:"isolated",runtimeDir:D/runtime,fixtureRoot:D}`. It is not the launch target. The daemon requires a matching target, refuses a repeated hello, intersects supported interaction kinds and capabilities, and advertises the operations available to this connection. The accepted reply includes `attachmentId`, `principal`, `daemonVersion`, `protocol:1`, `identity`, optional `composition`, `operations`, `interactionKinds` and optional `capabilities`. A non-v1 hello gets a correlated control `mismatch`, not permission to stop the daemon. Rejected hello, malformed or uncorrelated replies, wrong protocol, a mismatched namespace or agent directory, or the wrong pinned instance all prevent attachment. `rootSet` must be a valid nonempty unique list of absolute paths, but identity comparison does not require the client's exact root list. See `packages/session-protocol/src/schema.ts:27-34`, `packages/session-protocol/src/commands.ts:37-40,132-138`, `apps/daemon/src/daemon/server.ts:322-332,407-427`, `apps/daemon/src/daemon/target.ts:170-177` and `apps/felan/src/client/client.ts:275-288,412-441`.
4. **Compare builds without treating a digest as a protocol number.** The installed headless client supplies its own Felan version, expected daemon package version, and locally resolved host composition. `daemonVersion` uses exact string comparison. If it has an expected composition it compares manager package, manager version and `providerDigest`; missing composition can differ too. `providerDigest` hashes manager identity, service configuration and resolved provider URLs. `configDigest` includes the whole host config. It is informational for attach. A changed provider digest at the running host, or a failure to refresh its composition, can set `restartRequired`; that flag does not refuse attachment. See `apps/felan/src/acp/daemon-session.ts:25-32`, `apps/felan/src/daemon-entrypoint.ts:11-19`, `apps/daemon/src/daemon/host-config.ts:94-101`, `apps/daemon/src/daemon/server.ts:479-486` and `apps/felan/src/client/client.ts:284-303`.
5. **Replace only on the fresh, launch-capable path.** For a build difference the client checks `host.status` only when advertised. Only an accepted response with `active.work === 0` proves idle. An initial explicit launch-capable connection with no expected identity may drain-restart and relaunch if the daemon version differs. The code **also** allows this if expected composition exists and running composition is missing, or the manager packages match and the installed manager has a strictly newer stable `major.minor.patch`. Prereleases, build suffixes, whitespace and leading-zero components do not count as newer. A provider digest change alone, different manager package alone, unknown work or nonzero work does not qualify. Other compatible mismatches attach with a build warning. Established reconnects and clients pinned by the caller do not replace compatible builds. Protocol mismatch never supplies proof of idle work. A qualifying restart must be accepted; the client waits for stop and passes the old identity as `--replace` for launch. Compare `docs/decisions/0046-attach-clients-to-compatible-daemon-builds.md:25-43` with `apps/felan/src/client/client.ts:224-236,285-304,332-335,415-423,722-728` and `apps/felan/src/client/build-mismatch.ts:3-25`.
6. **Attach the session and negotiate individual operations.** The ready client sends `attach` with the session ID, pinned `expected` identity and optional strict policy or session directory. It rejects duplicate local attaches. The server restores or adopts the session, binds the connection, and sends an attachment ID and snapshot. The client decodes replies against the original operation, checks the snapshot session ID, history revision and branch, stream ID uniqueness and limits, code point offsets, interactions, queue validity and uniqueness, and presentation data. Missing advertised operations fail individually, not as a global build mismatch. See `apps/daemon/src/daemon/server.ts:489-515`, `apps/felan/src/client/client.ts:351-356,426-443,495-502,515-532`, `packages/session-protocol/src/envelopes.ts:92-99,108-116` and `packages/session-protocol/src/snapshot-invariants.ts:6-15`.

In s09 the first headless connection creates and attaches. JSON mode detaches it, opens another connection with `native.events`, verifies that capability and attaches again. An interrupted native event sequence or connection fails JSON mode because it cannot replay stdout. After the run the client issues `host.status` to drain terminal events before it flushes output and detaches. Both sets of frames are part of the reference. See `apps/felan/src/headless.ts:64-91,101-125,144-158`.

Powerline has no frame-level cases. It publishes its first status from background work when a session starts. On the TypeScript daemon that status arrives as a frame after `attach`. On the Rust daemon it can already be in the attach snapshot. Which one happens is timing, and no scenario step can fix the order without changing stored rows. Powerline is checked by the replay tests in `crates/felan-ext-powerline` and by the tmux scenarios, which compare settled screens with all fifteen extensions loaded.
