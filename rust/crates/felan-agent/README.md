# Felan agent

`Agent` owns the transcript, listeners, queues and active cancellation token. Construct it with `AgentOptions::new(AgentLoopConfig::new(model))`. Set `config.stream_fn` or install a default with `set_default_stream_fn`. Use `prompt` for text and images, `prompt_messages` for transcript records, and `continue_run` to resume history. Cloning the agent gives another handle to the same run. `state()` returns a snapshot. Replace the active tool set with `set_tools`.

`subscribe` returns an ID for `unsubscribe`. Listeners run in registration order for each event and see the updated state. An `agent_end` listener still sees an active run. `wait_for_idle()` waits for the run active at the time of the call, including its listeners. Do not await it inside a listener on the same run. Unsubscribe listeners that capture a strong agent handle to release their reference cycle.

`AgentTool::declaration` returns the provider's `felan_models::Tool`. `execute` receives the call ID, coerced arguments, the run's `CancellationToken`, and a scoped partial-result callback. Both partials and final results are JSON objects. Return `Err(String)` for a thrown tool error, or set `isError` on a result to keep its details. Use `run_tool_call` for nested calls that should apply the same validation and hooks without emitting agent events or adding messages.

`AgentHooks` supplies context conversion, key resolution, request and turn preparation, turn decisions and tool hooks. Hooks can return replacement context, model and reasoning for later requests without changing the stateful agent's configured model. `QueueSource` supplies messages to the low-level loops. The stateful agent uses its own queues.

`run_agent_loop` and `run_agent_loop_continue` await an event sink and return the new messages. The continuation takes a mutable context because Pi appends to the caller's message array until a hook replaces that context. `agent_loop` and `agent_loop_continue` return a Tokio-backed `AgentEventStream` with a separate `result()` future.

## Reference tests

Run `cargo test -p felan-agent` to replay the saved fixtures. To regenerate them, run these commands in this crate with Node 22.23.4 and the installed Pi 1.7.0 `dist` files:

```sh
node tests/generate.mjs
node tests/generate-tools.mjs
node tests/generate-lifecycle.mjs
```

The generators run Pi in-process without a daemon, client, model server or provider credentials. The main generator records listener-time copies, provider input, queue contents and state after reset. A scripted monotonic clock and an explicit completion gate set the slow tool's duration and order. The Rust test checks complete serialized event bytes with `felan_json`, including durations, field order and omitted fields. It compares provider context as JSON data because `felan_models::Context` is typed and does not retain the incoming property order. These tests do not compare HTTP requests.

- `cases.json` contains 26 runs with 40 model requests and 537 events. Cases cover text, thinking, images, deltas without a start, parallel and sequential tool batches, slow tools, missing tools, thrown errors, explicit error results, validation, preflight blocks, truncated calls, hook exceptions, content overrides, missing content, termination, steering and follow-up modes, abort in execution and preflight, continuation admission, per-turn preparation, provider-only context conversion, changes to tool declarations and synthetic failures.
- `tool-cases.json` covers 16 nested calls. It compares argument coercion, nested validation errors, union diagnostics, local and dangling references, tool overrides, preflight cancellation, hook errors and outstanding updates.
- `lifecycle.json` covers blocked final listeners, concurrent prompt/continue/reset rejection, duplicate subscribers, cancellation and idle settlement. It also checks low-level prompt and continuation streams, input mutation and admission errors.

## Differences to account for

Rust passes owned JSON snapshots, not live JavaScript objects. Callback futures use `Result` for exceptions. A tool cannot retain its borrowed update callback past `execute`. Tokio polls parallel calls concurrently; independent external completions can have different timing. Dropping a stateful run future cleans up the active state. A low-level event stream reports a thrown run error through `result()` rather than leaving an unresolved JavaScript promise.

The request boundary accepts the typed messages and options supported by `felan-models`. It cannot preserve arbitrary JavaScript property insertion order or unknown fields inside model events. `transport` is not present in `StreamOptions`. The tested OpenAI completions adapter does not need it. Add it there before a transport-selecting adapter needs it. Custom agent messages stay in the transcript until `convert_to_llm` converts or filters them.

Tool validation uses offline `jsonschema` and a Rust implementation of Pi's coercion and diagnostics. It does not embed `pi-schema`. The checked cases match. Exotic schemas, dialect-specific or dynamic references, uncommon formats, ambiguous unions and some invalid schemas can coerce differently or produce different errors. Unrecognized diagnostic cases use the Rust validator's wording. No schema reference fetches a file or URL. Coercion stops descending after 128 levels or 100,000 visits. Validators are compiled per call rather than cached by schema identity.
