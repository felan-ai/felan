# felan-extension

`Extension` is the package contract for compiled extensions. `Runner` dispatches hooks. Neither starts an agent, opens a session, discovers packages on disk, nor owns the daemon's UI or credentials.

## Loading packages

Create a runner with `Runner::new(on_error)`. Call `Runner::load` once per package, in composition order. Supply its overrides and a `Binding` with the host runtime, agent directory, actions, service registry and package-specific UI. `Binding::new` uses the runtime cwd, an empty registry and `UnavailableUi`. A missing required service returns `LoadResult::MissingService` without calling the factory. A duplicate package or invalid config returns an error. Read `execution_contributions()` in load order after registration succeeds.

`Extension::register` receives `Init`. Use `init.register_capability` during this call. Clone `init.api.registration` to register a shortcut or replace a tool later. `Registration::on::<E>` binds a handler to its event and reply types. The handler borrows the event and context until its future resolves. `Ok(None)` means no reply. Call `Subscription::unsubscribe` to remove that registration. Dropping the handle does not unsubscribe. The runner takes a snapshot before awaiting the first handler for an event. Unsubscribing another package during a dispatch cannot remove it from that snapshot.

| Registration in Pi or Felan | Rust |
| --- | --- |
| `on` | `Registration::on::<E>` |
| `registerTool` | `Registration::register_tool`, with an `Arc<dyn AgentTool>` and `ToolMetadata`. `ExtensionTool` adapts execution to include a fresh context. It forwards argument preparation, schema, execution mode, call ID, signal and update callback. |
| `registerCommand` | `Registration::register_command`. `Runner::commands` returns resolved invocation names, including numeric suffixes for collisions. |
| `registerShortcut` | `Registration::register_shortcut`. `Runner::shortcuts` takes resolved built-in bindings and returns the winning registrations and warnings. |
| `registerCapability` | `Init::register_capability`. `Runner::capabilities` retains the source and order. `format_capabilities` builds the prompt section. |
| `associateExtensionConfig`, `serviceRequirements`, `execution` | `Extension::config_definition`, `service_requirements`, `execution` |
| `registerFlag`, `getFlag` | Omitted. Felan removes both from its declared API and uses extension config instead. |
| `registerMessageRenderer`, `registerEntryRenderer`, `registerMarkdownTransformer`, `registerToolRenderer` | Omitted. These register Pi terminal components or transform the client's rendered text. The three compiled packages use protocol UI instead. |
| Both `registerProvider` overloads, `unregisterProvider`, `registerVirtualModel`, `unregisterVirtualModel` | Omitted. The M1 model registry has no extension-owned provider or virtual routing registration. None of the three packages registers one. |
| `registerMcpServer`, `unregisterMcpServer`, `getMcpServers` | Omitted. The slice has no MCP connector or server-config validator. The `McpServersChange` hook accepts host-supplied server records. |

`Runner::tools` returns the first package's current definition of each tool. Re-registering within a package replaces the definition without moving it. Registration calls `HostActions::refresh_tools` after releasing the registry lock. The engine supplies active tool selection and custom-message delivery through `HostActions`. Do not hold a host lock across dispatch if a handler can reacquire it.

## Engine calls

Event types below are in `hooks`. A row naming two hooks lists their types in the same order. Await each call with the current `ExtensionContext`. `project_trust` uses the narrower `ProjectTrustContext`.

| Pi hook | Event type | `Runner` method |
| --- | --- | --- |
| `project_trust` | `ProjectTrust` | `project_trust`, which returns a decision and separate errors |
| `resources_discover` | `ResourcesDiscover` | `resources`, which returns paths with the contributing package |
| `session_start`, `session_shutdown` | `SessionStart`, `SessionShutdown` | `notify` |
| `session_info_changed` | `SessionInfoChanged` | `notify` |
| `session_before_switch`, `session_before_fork` | `SessionBeforeSwitch`, `SessionBeforeFork` | `session_before` |
| `session_before_compact`, `session_before_tree` | `SessionBeforeCompact`, `SessionBeforeTree` | `session_before` |
| `session_compact`, `session_compact_failed` | `SessionCompact`, `SessionCompactFailed` | `notify` |
| `session_tree`, `mcp_servers_change` | `SessionTree`, `McpServersChange` | `notify` |
| `input` | `Input` | `input`. Use transformed text and images or stop on `Handled`. |
| `before_agent_start` | `BeforeAgentStart` | `before_agent_start`. Construct the event with `BeforeAgentStart::new`, the trigger, normalized prompt options and the engine's prompt renderer. Append the returned custom messages and read the final `options()`. Both prompt getters render the current options. |
| `agent_start`, `agent_end` | `AgentStart`, `AgentEnd` | `notify` |
| `turn_start` | `TurnStart` | `notify` with the index and timestamp |
| `context`, `context_with_system` | `Context`, `ContextWithSystem` | Call `context` **once** per request with the full transcript. It runs both phases and returns the request messages. `ContextMessage::edit` edits an existing message. Cloning the handle keeps its identity. |
| `before_provider_request` | `BeforeProviderRequest` | `before_provider_request`, which returns the final payload, even when it is JSON null |
| `before_provider_headers` | `BeforeProviderHeaders` | `notify` with the assembled headers. Apply the mutated map, where `None` deletes a header. |
| `after_provider_response`, `provider_stream_event` | `AfterProviderResponse`, `ProviderStreamEvent` | `notify` |
| `cache_warming_decision` | `CacheWarmingDecision` | `cache_warming_decision` |
| `message_start`, `message_update` | `MessageStart`, `MessageUpdate` | `notify` |
| `message_end` | `MessageEnd` | `message_end`. Apply an accepted same-role replacement before persisting the message. |
| `tool_call` | `ToolCall` | `tool_call`. Use the mutated input, propagate errors, and stop on `block`. |
| `tool_result` | `ToolResult` | `tool_result`. Use the returned content, details, structured content, error flag and usage when the reply is present. A content-only patch drops old structured content. |
| `tool_execution_start`, `tool_execution_update`, `tool_execution_end` | `ToolExecutionStart`, `ToolExecutionUpdate`, `ToolExecutionEnd` | `notify` |
| `turn_end`, `agent_before_settle` | `TurnEnd`, `AgentBeforeSettle` | `boundary` with the engine's preview builder. It rebuilds the preview after each handler. Commit the final drafts only if `valid`; use `should_continue` for the continuation decision. |
| `agent_settled` | `AgentSettled` | `notify` after retries, compaction and queued continuations have finished |
| `model_select`, `thinking_level_select` | `ModelSelect`, `ThinkingLevelSelect` | `notify` on selection, with previous values |
| `ui_prompt_start`, `ui_prompt_end` | `UiPromptStart`, `UiPromptEnd` | `notify` for the outermost blocking Pi-style prompt. `REASON` is `ui_prompt`. |
| `user_bash` | `UserBash` | `user_bash`. `Ok(None)` allows local execution. Never use local execution as fallback after an error. |

The engine intercepts tool calls and results. The registered tool wrapper does not dispatch these hooks. Error reporting is synchronous. Most hooks continue after a handler returns `Err`. `tool_call` propagates the error without reporting it. `user_bash` reports it and stops. A session-before handler replaces the entire previous reply. Cancellation stops dispatch. `has_handlers::<E>()` is available when event construction costs matter.

## Host bindings

`Services::set` and `get` use typed `ServiceContract<T>` keys. A fork checks its own providers before its parent. Revoking a scope clears its providers and rejects new reads, writes and forks. `ExtensionApi::services` exposes only the declared service keys. `services` defines `HOST_RUNTIME_SERVICE`, `MODELS_SERVICE`, `RUNTIME_DEPENDENCIES_SERVICE`, `SECRETS_SERVICE`, `SESSIONS_HISTORY_SERVICE` and `SESSIONS_SERVICE`. Grant `Arc<dyn SessionsHistory>` rather than `Arc<dyn SessionsService>` to a history-only consumer. The runtime crate supplies the logger.

`config::resolve_configs` validates defaults and applies overrides in order. `ExtensionApi::config` is the resolved snapshot. `config_binding.update` validates a patch and serializes calls to the writer. It does not change the snapshot. Keep one `ConfigActivations` per bound package across reloads. A new activation invalidates earlier handles, even a write already waiting for the writer. A package with a writer automatically revokes its binding in its shutdown hook.

`ui::ExtensionUi` takes `UiForm`, `UiStatus` and `UiActionSource` from `felan-protocol`. It provides availability, notifications, status changes, form requests and element presentation. Actions carry a request ID and cancellation signal. The returned element handle supports update and close. A request can answer, defer or cancel. An unavailable UI cancels with `Unsupported` or `Abort` and rejects other output. Context status text uses `ExtensionContext::set_status`, separate from portable `UiStatus` items. Hosts may supply package-bound savings, classification and selection automation through `Binding::automation`.

## Limits and integration work

- ADR-004 excludes JavaScript loading. Rust types exclude invalid JS replies such as a `user_bash` result containing both `operations` and `result`. `Err(String)` has no JS stack or arbitrary thrown value. API registration handles expire with the runner. A host must revoke its session-bound actions when a session is replaced.
- The engine supplies context for each dispatch. This is a snapshot, not Pi's proxy with live getters for model registry, session manager and every terminal command. `session_id`, status, UI availability, cancellation, model, thinking level and the prompt getter support the three packages. Pi's named event bus, command completion and session-replacement callbacks, nested `executeTool`, terminal renderers and other unused Pi actions are not implemented. Opening, closing and nesting blocking terminal prompts belongs to the presenting host. Service contracts do not implement providers.
- `ToolCall.input` is an object map so custom tool names keep their arguments. The runner exposes mutations. To pass them through `felan-agent` before execution, `AgentHooks::before_tool_call` needs a mutable prepared argument or a replacement in its return type. `felan-models::StreamOptions` has payload, response and chunk hooks but no assembled-header hook. It needs one to inject or delete transport-generated headers. Neither limitation prevents testing the runner directly.
- An owned Rust field does not distinguish assigning a new JS property from mutating its referenced object. Use the documented reply for replacements, `edit_options` for prompt edits, and mutable maps for header and tool argument edits. Rust represents absent values separately from explicit JSON null in tool-result details and structured content. It does not represent JS getters, sparse arrays, symbols or cyclic objects in config. `CliOption::parse` uses `felan_json::parse`; its invalid-JSON diagnostic is not V8's text, and it inherits that parser's numeric and Unicode limits.
- The caller resolves the prompt and validates boundary drafts against the session branch. The crate provides the compaction hook contract, not an implementation of compaction. Update the workspace lockfile when integrating the crate dependencies.

## Verification

`tests/generate.mjs` binds two compiled-workspace JS probe factories through `bindFelanExtension`, loads them through Pi's `loadExtensionFromFactory`, then dispatches events with Pi's runner. It sets isolated directories before importing either package. It does not start Felan. It records call order, the values observed by each handler, merged replies and errors in `tests/pi.json`. `bindings.mjs` probes late tool and shortcut registration, service scoping, capability order, UI cancellation and config writes. `hooks.json` records every overload name in Pi's installed `types.d.ts`.

```sh
node rust/crates/felan-extension/tests/generate.mjs           # check recorded files
node rust/crates/felan-extension/tests/generate.mjs --write   # regenerate from Pi
cd rust
cargo test -p felan-extension
```

Rust compares the recorded JSON using `felan_json::parse` and `felan_json::to_string`. The live oracle check prints a skip reason if Node or the built workspace dependencies are missing. The checked-in data remains usable without Node. The end-to-end binding probe uses `HostAgentRuntime` on Unix and does no host file or process I/O.
