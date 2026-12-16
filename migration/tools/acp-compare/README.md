# ACP comparison

Run these commands at the repository root with Node.js 22.23.4 and the existing TypeScript build. The runner uses `sandbox-exec` on macOS and the system Python 3 for the two terminal login cases. It does not install or rebuild the TypeScript workspace.

The client and daemon launch with a private environment that denies managed dependency installs. Explicit fixture tools come before the `claude` and `agy` stand-ins. The rest of `PATH` comes from the fixture and system directories, not the caller.

```sh
node migration/tools/acp-compare/run.mjs record
node migration/tools/acp-compare/run.mjs compare --client ts
node migration/tools/acp-compare/run.mjs compare --client-cmd /absolute/path/to/felan --daemon ts
node migration/tools/acp-compare/run.mjs compare --client-cmd /absolute/path/to/felan --daemon-cmd /absolute/path/to/felan-daemon
node --test migration/tools/acp-compare/compare.test.mjs
```

`--daemon ts` is the default. Use `--client ts --daemon-cmd /absolute/path/to/felan-daemon` to test a daemon with the TypeScript client. Pass `--case <name>` one or more times to select cases. Run one command at a time in the foreground. The runner refuses an existing `/tmp/felan-acp-compare` directory. It never uses the account's agent directory or daemon socket. Each run has an isolated home, agent directory, work directory and runtime directory. The sandbox permits outbound IP connections only to the fixture provider's loopback port. If cleanup cannot confirm a daemon exit, the runner leaves the runtime directory in place and reports its path.

The executable receives `acp --daemon-runtime <runtime-directory>`, or `acp login --daemon-runtime <runtime-directory>` for login cases. It must start its daemon through `FELAN_DAEMON_COMMAND`. That variable names a private wrapper, which validates the isolated target and starts the chosen daemon. It passes the launch protocol over descriptor 3 and waits for daemon exit during cleanup. The TypeScript client uses a Node loader hook to resolve the same wrapper. No case starts a daemon before the client asks for one.

With a TypeScript daemon, the loader taps the incoming daemon socket. With a Rust daemon, the native tap from `cli-compare` records incoming frames, including readiness probes. Both taps number connections by their first observed frame. The runner fails if the daemon starts but no frames are captured.

`record` runs each case twice with the TypeScript client and daemon. It writes the first capture for that case only if both captures agree under the printed normalization rules. Each reference directory contains the ordered editor and agent JSON-RPC messages, stderr, exit code and signal, outgoing daemon frames and provider requests. Terminal login uses a separate output transcript and input JSONL file instead of the JSON-RPC exchange. A mismatch names the case and the first differing line and column in each compared artifact. Do not edit the references by hand.

The `setup-read-runs` rule applies only to terminal login comparisons. The TypeScript client polls while it waits for input or work and reads again after cancellation. The number of polls can change when scheduling or cleanup takes longer. The comparison joins consecutive `host.setup.read` requests for the same connection and job if their only difference is the generated request ID. It keeps at least one read in each run, so a missing read after an answer or cancellation still fails. It compares all other frames in order and leaves the recorded poll counts intact.

## The Rust daemon

Build `felan-daemon-bin` and `felan-acp` in release mode. Pass the resulting `felan-daemon` and `felan-acp` executables to `compare`. Build the ACP client from the same checkout so it sends the current isolated target format.

The daemon's `acp-strict` cases live in `migration/session-cases/scenarios-k4/`. They cover attach and detach, approval answers, abort without an eligible client, an exempt tool, a subagent, and import, clone, reload and restart. To record a new policy case or check the existing cases, run one command at a time from the repository root:

```sh
node migration/session-cases/record-acp-strict.mjs acp-strict-new-case
cases=$(printf '%s\n' migration/session-cases/scenarios-k4/acp-strict-*.json | sed 's@.*/@@;s/\.json$//' | paste -sd, -)
FELAN_COMPARE_HOST=k4 FELAN_COMPARE_ONLY="$cases" node migration/tools/session-compare/run.mjs compare --daemon ts
FELAN_COMPARE_HOST=k4 FELAN_COMPARE_ONLY="$cases" node migration/tools/session-compare/run.mjs compare --daemon-cmd /absolute/path/to/felan-daemon
```

The recorder runs each new case twice against the TypeScript daemon and refuses to replace an existing reference. Before recording or comparing, check that neither the session comparison nor the policy recorder is running. They share the same private `/tmp` directory.

## Scenario format

The cases live in `migration/acp-cases/scenarios/catalog.mjs`. Each case lists the steps in the order the editor runs them.

- `send` sends a request or notification. Provide a `method`, optional `params`, and an `id` for a request. The runner adds `jsonrpc: "2.0"`.
- `wait` matches an incoming message by object subset. It advances the read position. `save` maps names to dotted paths in that message. Use `{"$ref":"name"}` for a saved value or `${name}` in a string. `${work}`, `${home}`, and `${rt}` refer to the current fixture paths.
- `reply` sends the saved request ID and a `result` or `error`. The same format works for permission, elicitation, file and terminal requests. A test may withhold a response to exercise cancellation.
- `replyDelayMs` on a `reply` step delays the editor's answer while the driver still receives agent messages. `task-create` uses 100 ms so the pending tool update flushes before permission is granted. Record with `FELAN_COMPARE_SLOT=9 node migration/tools/acp-compare/run.mjs record --refresh --case task-create`. Check with `node --test migration/tools/acp-compare/compare.test.mjs` and the corresponding `compare --client ts --daemon ts --case task-create` run.
- `providerRequests` waits for the specified request count. `release` opens a named provider gate. A provider part with `after` waits for that gate. Use these to control streaming without delays in the driver.
- Login cases use `waitText`, `choose`, `input`, or `end` for terminal output and input. `choose` matches one numbered option by prefix and sends its number. The API key cases use the same local-only DiscreteStack setup path and synthetic key as the session comparison's k7b cases.

## Recorded cases

| Behavior | Cases |
| --- | --- |
| Initialization | `initialize-default`, `initialize-newer-version`, `initialize-terminal-auth`, `initialize-legacy-terminal-auth`, `initialize-file-terminal-form`, `invalid-initialize` |
| Method errors | `unknown-method`, `authenticate-unsupported`, `list-unsupported`, `set-model-unsupported`, `set-mode-unsupported`, `set-config-option-unsupported` |
| Session lifecycle | `new-and-close`, `new-bad-cwd`, `new-missing-mcp-servers`, `new-additional-directories`, `new-with-mcp-descriptor`, `close-unknown-session`, `load-missing`, `load-legacy`, `load-active`, `two-sessions` |
| Prompt content and streaming | `prompt-unknown-session`, `prompt-text`, `prompt-unicode-and-blocks`, `prompt-empty`, `prompt-nul`, `prompt-image-rejected`, `prompt-resource-block-rejected`, `prompt-resource-link`, `prompt-max-tokens`, `stream-message`, `stream-thought` |
| Slash text and tasks | `slash-tasks`, `slash-plan`, `task-list`, `task-create` |
| Tools, permissions and forms | `read-tool`, `permission-allow`, `permission-deny`, `permission-cancel`, `ask-user-form`, `ask-user-decline` |
| Cancellation and concurrent prompts | `cancel-unknown-session`, `cancel-during-tool`, `cancel-while-form-open`, `prompt-busy`, `cancel-during-reply` |
| Terminal login | `login-cancel-menu`, `login-invalid-selection`, `login-api-key`, `login-cancel-api-key` |

## Paths the reference does not exercise

The TypeScript ACP server registers initialize, new, load, close, prompt and cancel. It advertises terminal authentication, but it does not register the ACP `authenticate` request. The login cases cover the synthetic API key path in `felan acp login`. They do not start a browser, contact an OAuth provider, or enroll an account.

The server rejects image and embedded resource blocks. It converts resource links to text before it asks the daemon to run the prompt. It does not call the editor's file or terminal APIs, even when the editor advertises them. The file write scenario emits a tool location and text result but no file diff. The ACP update implementation does not emit a plan, command list, model, mode or config update. Slash text reaches the model as a prompt. Session listing and model, mode and config setters return method errors. The MCP descriptor scenario records that the server accepts the descriptor without using it.
