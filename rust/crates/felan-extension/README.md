# Writing an extension crate

Implement `felan_extension::Extension`. Register callbacks in `register` and use the context passed to each callback for current session state. The extension does not need a daemon or engine dependency.

## A complete example

This crate displays the session ID in the status area and removes it when the session closes. Put both files under `rust/crates/felan-ext-session-id/`.

`Cargo.toml`

```toml
[package]
name = "felan-ext-session-id"
version.workspace = true
edition.workspace = true
publish.workspace = true

[lints]
workspace = true

[dependencies]
async-trait.workspace = true
felan-extension.workspace = true
```

`src/lib.rs`

```rust
use async_trait::async_trait;
use felan_extension::{Extension, Init, Result, hooks::{SessionShutdown, SessionStart}};

pub struct SessionId;

#[async_trait]
impl Extension for SessionId {
    fn name(&self) -> &str {
        "@felan-ai/ext-session-id"
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        init.api.registration.on::<SessionStart>(|_, ctx| Box::pin(async move {
            ctx.set_status("session-id", Some(&ctx.session_id))?;
            Ok(None)
        }))?;
        init.api.registration.on::<SessionShutdown>(|_, ctx| Box::pin(async move {
            ctx.set_status("session-id", None)?;
            Ok(None)
        }))?;
        Ok(())
    }
}
```

To load it, the host links the crate and passes `&SessionId` to `Runner::load` with its overrides and `Binding`. Adding a Cargo dependency alone does not activate the extension.

## TypeScript calls and Rust equivalents

Here `api` is `init.api`, `reg` is `api.registration`, `ctx` is the current `ExtensionContext`, and `session` is `ctx.session()?`. Outside a callback, `api.actions.context()` returns a fresh context. [The usage inventory](../../research/engine/extension-usage.md) lists the packages that use each call.

| TypeScript | Rust |
| --- | --- |
| `pi.on(event, handler)` | `reg.on::<Event>(handler)`. See [Engine calls](#engine-calls) for event and reply types. `Ok(None)` means no reply. Call `Subscription::unsubscribe` to unregister. |
| `pi.events.on`, `pi.events.emit` | `reg.on_event::<T>(channel, handler)`, `reg.emit_event(channel, &mut data)`. The bus calls listeners synchronously in registration order. For run holds use `named_events::RunHold`. For PDF conversion claim `named_events::PdfRequest` in the listener and pass the conversion future to `respond`. |
| `pi.registerTool` | `reg.register_tool(tool, metadata)` takes an `Arc<dyn AgentTool>` and `ToolMetadata`. Use `ExtensionTool` when the tool needs the current context. Edit `ToolCall.input` to change prepared arguments before execution. |
| Nested tool inventory and `ctx.executeTool` | `ctx.callable_tools()?`, `ctx.execute_tool(name, args, options).await?`. A nested call inherits the parent's signal unless overridden. Check `outcome.is_error` for tool failures. Its events carry the parent tool call ID. |
| `pi.registerCommand`, `getArgumentCompletions` | `reg.register_command(name, command)` or `reg.register_command_with_completions(name, command, Some(callback))`. The host reads `get_argument_completions` on the resolved command. |
| `pi.registerShortcut`, `pi.registerCapability` | `reg.register_shortcut(key, shortcut)`, `init.register_capability(id, instructions)`. Register capabilities during initialization. |
| `pi.registerProvider(provider)`, `pi.registerProvider(name, config)` | `reg.register_provider` takes an `Arc<dyn ModelProvider>` with text or image models and credential resolution. `reg.register_provider_config` takes a provider ID and `ProviderConfig` with models, an optional API key and a stream function. |
| `associateExtensionConfig`, `pi.config`, `pi.updateConfig` | Return a `ConfigDefinition` from `Extension::config_definition`. Read `api.config`. Write with `api.config_binding.update(patch).await`. A successful write does not replace the current snapshot. |
| `serviceRequirements`, `pi.services.get` | Return `services::Requirements` from `Extension::service_requirements`; call `api.services.get(&CONTRACT)?`. Handle `None` for optional services. A daemon provider can export its implementation via `Service::Extension` with a typed `ProvidedService`. |
| `execution.wrapStreamFunction`, `execution.supportsNativeThinkingUpdates` | Return an `ExecutionContribution` from `Extension::execution`. Implement `wrap_stream_fn` or `supports_native_thinking_updates`. |
| `pi.runtime`, `pi.agentDir`, `pi.exec` | `api.runtime` implements `AgentRuntime`. Use `api.agent_dir` for the agent directory and `api.exec(command, args, options).await` for a process. |
| `pi.savings.report`, `pi.turnClassification.register`, `pi.turnClassification.result` | Use `report` on `api.automation.savings`, or `register` and `result` on `api.automation.turn_classification`. Both services are optional. |
| `pi.selectionAutomation.acquire`, `owner`, `isAutomated`, `onManualThinkingSelection` | On `api.automation.selection`, use `acquire`, `owner`, `is_automated` and `on_manual_thinking_selection`. Call the returned release callback to drop a claim or listener. |
| `ctx.cwd`, `mode`, `hasUI`, `model`, `thinkingLevel`, `signal` | `ctx.cwd`, `ctx.mode`, `ctx.has_ui`, `ctx.model`, `ctx.thinking_level`, `ctx.signal`. The last three are optional. |
| `ctx.getSystemPrompt`, `ctx.getSystemPromptOptions`, `ctx.getContextUsage`, `ctx.scopedModels` | Call the function in `ctx.get_system_prompt` when present. Use `session.system_prompt_options()`, `session.context_usage()` and `session.scoped_models()`. Usage can be absent, and a known context window can have an unknown token count. |
| `ctx.isIdle`, `ctx.hasPendingMessages`, `ctx.waitForIdle`, `ctx.compact` | `session.is_idle()`, `session.has_pending_messages()`, `session.wait_for_idle().await`, `session.compact(instructions).await`. Compaction requires an engine implementation. |
| `ctx.sessionManager.getSessionId`, `getSessionName`, `getSessionFile`, `getSessionDir`, `getCwd`, `getHeader` | Use `ctx.session_id` for the ID or call `ctx.read_transcript` with a closure. Its `Transcript` has `session_id()`, `session_name()`, `session_file()`, `session_dir()`, `cwd()` and `header()`. Return owned data, for example `ctx.read_transcript(\|t\| t.session_name().map(str::to_owned))?`. |
| `ctx.sessionManager.getEntries`, `getEntry`, `getLeafId`, `getBranch`, `buildContextEntries`, `buildSessionProjection` | Inside `read_transcript`, use `entries()`, `entry(id)`, `leaf_id()`, `get_branch(from_id)`, `build_context_entries()` and `build_session_projection()`. Do not reenter session actions while the transcript is locked. |
| `ctx.modelRegistry.find`, `getAll`, `getAvailable`, `hasConfiguredAuth`, `getProviderAuthStatus`, `getProviderAuth`, `getApiKeyAndHeaders` | On `ctx.model_registry` use `find`, `get_all`, `get_available`, `has_configured_auth`, `get_provider_auth` and `get_api_key_and_headers`. Codex reads only `.configured` on the status object; use `has_configured_auth` for that field. Credentials and availability calls are async. |
| `ctx.modelRegistry.streamSimple`, `complete` | `felan_models::StreamFn::stream` and `SessionModels::complete`. Both use the session registry, which includes extension provider registrations. |
| `pi.getActiveTools`, `pi.setActiveTools`, `pi.getAllTools`, `pi.getCommands` | `api.actions.get_active_tools()`, `api.actions.set_active_tools(names)`, `session.all_tools()`, `session.commands()`. Commands include extension invocation names and loaded skills. |
| `pi.getSessionName`, `pi.setSessionName`, `pi.setLabel`, `pi.appendEntry` | Read `Transcript::session_name` via `ctx.read_transcript`. Use `session.set_session_name(name).await`, `session.set_label(entry_id, label)` and `session.append_entry(custom_type, data)`. Renaming notifies `SessionInfoChanged` handlers. |
| `pi.getSettings`, `pi.getThinkingLevel`, `pi.setThinkingLevel`, `pi.setModel` | `session.settings()`, `ctx.thinking_level`, `api.set_thinking_level(level, update_default)`, `api.set_model(model, update_default).await`. |
| `pi.sendUserMessage`, `pi.sendMessage` | `session.send_user_message(UserMessage { .. }).await` enters the prompt path. `api.actions.send_message(message, options)` delivers a custom message. |
| `ctx.ui.select`, `confirm`, `input`, `editor` | Call `ContextUi::dialog` on `ctx.ui` with `Dialog::Select`, `Confirm`, `Input` or `Editor`. Check for `None` before reading the answer. |
| Host providers that present forms through `ctx.ui` | Use `ContextUi::can_request_form`, `request_form` and `subscribe_clients` with the protocol form and the intended audience. They correspond to `canPresent`, `request` and `subscribeClients` of the original execution port. |
| `ctx.ui.notify`, `setStatus`, `setWidget`, `setTitle`, `setWorkingMessage`, `setWorkingVisible` | Use `ContextUi::present` with the corresponding `PresentationChange` or `ctx.set_status(key, text)`. Pass `None` to remove a status or widget. Widgets accept lines of text. |
| `ctx.ui.getToolsExpanded`, `setToolsExpanded`, `setWorkingIndicator`, `setHiddenThinkingLabel` | `ContextUi::tools_expanded`, `PresentationChange::ToolsExpanded`, `WorkingIndicator`, `HiddenThinkingLabel`. The last two are no-ops in the daemon, as in TypeScript. |
| `pi.ui.canRequest`, `request`, `notify`, `status`, `removeStatus`, `present` | `api.ui.can_request`, `request`, `notify`, `status`, `remove_status`, `present`. Use protocol form and element types. Accept, defer and cancel are distinct request outcomes. `present` accepts an optional action handler and returns an `ElementHandle` with async `update` and `close` methods. |

`SessionModels::extension_images` returns the registered provider IDs and their available image models together. Each ID replaces the host's provider, even if its image list is empty or the registration is not configured.

## Unimplemented calls and host limits

- The daemon routes session and owner forms to the clients attached to the session and host forms to eligible local connections. An owner form carries `authority: "owner"`, and only a client with the daemon owner's principal may answer it. Every local client has that principal, so today both audiences reach the same clients. It declines an owner or host request when no connected client can present it. A requester that wants its form to end when the last such client leaves subscribes with `ContextUi::subscribe_clients` and cancels its own signal there. The UI vocabulary does this for host forms, as the original does. Transient host forms stay out of the control store. `host.open_interaction` checks the caller and the interaction state. The local runtime does not open an external application for any interaction yet.
- The browser provider can ask the session's clients for consent. It cannot discover Chrome, connect to it or save an always-allow decision. The host does not yet load the MCP, insights or memory extensions.
- `session_before_switch`, `session_before_fork`, `session_before_tree`, `session_tree`, `session_before_compact`, `session_compact` and `session_compact_failed` have typed events and runner dispatch. The engine does not yet implement the underlying history and compaction operations. `SessionAccess::compact` returns an error until the engine supplies compaction.
- `getCommands` does not return prompt-template commands because the engine does not load a template command catalog. `getProviderAuthStatus` has no full status object. `has_configured_auth` covers the configured flag used by first-party code. Typed service keys do not supply implementations: the host must bind each required service before loading a package.
- Browser authorization and live view, the MCP OAuth callback, and the memory scheduler have package-owned service types rather than constants in `felan-extension`. Declare the typed key with `ServiceContract::new(id, major)` in the package that owns it.
- The TypeScript daemon rejects terminal input handlers, custom Pi components, component widgets, editor text getters and setters, editor paste, component replacement, autocomplete and themes. Use `ContextUi::unsupported` for the same warning and error. The portable `editor` dialog and `present` for protocol documents and views do not require a terminal component.
- No first-party package uses Pi's flag API, terminal renderer registrations, `registerMarkdownTransformer`, virtual model registration, provider unregistration or MCP server registration. Felan uses config fields rather than flags, and the MCP extension registers ordinary tools. These unused Pi APIs are absent. The runtime does not load JavaScript extensions under ADR-004.

## Loading packages

Create a runner with `Runner::new(on_error)`. Call `Runner::load` once per package, in composition order. Supply its overrides and a `Binding` with the host runtime, agent directory, actions, service registry and package-specific UI. `Binding::new` uses the runtime cwd, an empty registry and `UnavailableUi`. A missing required service returns `LoadResult::MissingService` without calling the factory. A duplicate package or invalid config returns an error. Read `execution_contributions()` in load order after registration succeeds.

`Extension::register` receives `Init`. Use `init.register_capability` during this call. Clone `init.api.registration` to register a shortcut or replace a tool later. `Registration::on::<E>` binds a handler to its event and reply types. The handler borrows the event and context until its future resolves. `Ok(None)` means no reply. Call `Subscription::unsubscribe` to remove that registration. Dropping the handle does not unsubscribe. The runner takes a snapshot before awaiting the first handler for an event. Unsubscribing another package during a dispatch cannot remove it from that snapshot.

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
| `before_provider_headers` | `BeforeProviderHeaders` | `notify` with the credential and caller headers, before the adapter adds its own. Apply the mutated map, where `None` deletes a header. |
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

## Rust and JavaScript values

- An owned Rust field does not distinguish assigning a new JS property from mutating its referenced object. Use the documented reply for replacements, `edit_options` for prompt edits, and mutable maps for header and tool argument edits. Rust represents absent values separately from explicit JSON null in tool-result details and structured content. It does not represent JS getters, sparse arrays, symbols or cyclic objects in config. `CliOption::parse` uses `felan_json::parse`; its invalid-JSON diagnostic is not V8's text, and it inherits that parser's numeric and Unicode limits.

## Verification

`tests/generate.mjs` binds two compiled-workspace JS probe factories through `bindFelanExtension`, loads them through Pi's `loadExtensionFromFactory`, then dispatches events with Pi's runner. It sets isolated directories before importing either package. It does not start Felan. It records call order, the values observed by each handler, merged replies and errors in `tests/pi.json`. `bindings.mjs` probes late tool and shortcut registration, service scoping, capability order, UI cancellation and config writes. `hooks.json` records every overload name in Pi's installed `types.d.ts`.

```sh
node rust/crates/felan-extension/tests/generate.mjs           # check recorded files
node rust/crates/felan-extension/tests/generate.mjs --write   # regenerate from Pi
cd rust
cargo test -p felan-extension
```

Rust compares the recorded JSON using `felan_json::parse` and `felan_json::to_string`. The live oracle check prints a skip reason if Node or the built workspace dependencies are missing. The checked-in data remains usable without Node. The end-to-end binding probe uses `HostAgentRuntime` on Unix and does no host file or process I/O.
