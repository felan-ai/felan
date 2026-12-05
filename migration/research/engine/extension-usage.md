# First-party extension contract usage

This table covers production sources under all 26 `packages/ext-*/src` directories, including package helpers and both the Felan and Pi entry points. Package names omit the `ext-` prefix. A service row names a lookup, not a guarantee that every host supplies the service. In-process worker code that owns a transcript can also use `Transcript` directly. See [Writing an extension crate](../../../crates/felan-extension/README.md) for call signatures, the example and the limits of each host binding.

| TypeScript member | Extensions | Rust coverage |
| --- | --- | --- |
| `associateExtensionConfig` | background-bash, browser, claude-code, codebase-memory, codex, fusion, output-style, powerline, prewalk, rtk-optimizer, session-compaction, web-access | Implemented |
| `command.getArgumentCompletions` | claude-code, insights, mcp, rtk-optimizer | Implemented: `Registration::register_command_with_completions`. |
| `ctx.compact` | codex, session-compaction | Declared as `SessionAccess::compact`. The engine has no compaction operation yet. |
| `ctx.cwd` | claude-code, context, memory, powerline, prompt-history, rtk-optimizer | Implemented |
| `ctx.getContextUsage` | context-view, powerline, session-compaction | Implemented: `SessionAccess::context_usage`. |
| `ctx.getSystemPrompt` | claude-code, context-view | Implemented |
| `ctx.getSystemPromptOptions` | context-view | Implemented: `SessionAccess::system_prompt_options`. |
| `ctx.hasPendingMessages` | session-compaction | Implemented: `SessionAccess::has_pending_messages`. |
| `ctx.hasUI` | codebase-memory, context, fusion, mcp, prewalk, rtk-optimizer, tasks | Implemented |
| `ctx.isIdle` | codex, fusion, prewalk, session-compaction | Implemented: `SessionAccess::is_idle`. |
| `ctx.mode` | prewalk, session-title, subagents | Implemented |
| `ctx.model` | browser, codex, context-view, fusion, markitdown, output-style, powerline, prewalk, rtk-optimizer, session-compaction, session-title, subagents | Implemented |
| `ctx.modelRegistry.complete` | session-compaction | Implemented: `SessionModels::complete`. |
| `ctx.modelRegistry.find` | prewalk | Implemented: `SessionModels::find`. |
| `ctx.modelRegistry.getAll` | web-access | Implemented: `SessionModels::get_all`. |
| `ctx.modelRegistry.getApiKeyAndHeaders` | web-access | Implemented: `SessionModels::get_api_key_and_headers`. |
| `ctx.modelRegistry.getAvailable` | fusion, powerline, prewalk, session-compaction, subagents | Implemented: `SessionModels::get_available`. |
| `ctx.modelRegistry.getProviderAuth` | codex | Implemented: `SessionModels::get_provider_auth`. |
| `ctx.modelRegistry.getProviderAuthStatus` | codex | `SessionModels::has_configured_auth` supplies the configured flag Codex reads. No full status object. |
| `ctx.modelRegistry.hasConfiguredAuth` | fusion, prewalk, web-access | Implemented: `SessionModels::has_configured_auth`. |
| `ctx.modelRegistry.streamSimple` | fusion | Implemented: `StreamFn::stream` on `SessionModels`. |
| `ctx.scopedModels` | fusion, prewalk, session-compaction, subagents | Implemented: `SessionAccess::scoped_models`. |
| `ctx.sessionManager.buildContextEntries` | memory | Implemented: `Transcript::build_context_entries`. |
| `ctx.sessionManager.buildSessionProjection` | context-view | Implemented: `Transcript::build_session_projection`. |
| `ctx.sessionManager.getBranch` | context-view, fusion, memory, session-compaction | Implemented: `Transcript::get_branch`. |
| `ctx.sessionManager.getCwd` | prompt-history | Implemented: `Transcript::cwd`. |
| `ctx.sessionManager.getEntries` | memory, powerline, prompt-history, session-title | Implemented: `Transcript::entries`. |
| `ctx.sessionManager.getEntry` | codex | Implemented: `Transcript::entry`. |
| `ctx.sessionManager.getHeader` | memory, session-title | Implemented: `Transcript::header`. |
| `ctx.sessionManager.getLeafId` | memory | Implemented: `Transcript::leaf_id`. |
| `ctx.sessionManager.getSessionDir` | memory, prompt-history | Implemented: `Transcript::session_dir`. |
| `ctx.sessionManager.getSessionFile` | memory, prompt-history | Implemented: `Transcript::session_file`. |
| `ctx.sessionManager.getSessionId` | ask-user, background-bash, browser, claude-code, mcp, memory, prewalk, prompt-history, session-compaction, session-title, subagents, tasks | Implemented: `Transcript::session_id`. |
| `ctx.sessionManager.getSessionName` | prompt-history | Implemented: `Transcript::session_name`. |
| `ctx.signal` | claude-code, codebase-memory, fusion, insights, markitdown, mcp, rtk-optimizer | Implemented |
| `ctx.thinkingLevel` | powerline, session-compaction | Implemented |
| `ctx.ui.confirm` | prewalk | Implemented: `ContextUi::dialog` with `Dialog::Confirm`. |
| `ctx.ui.input` | fusion, prewalk | Implemented: `ContextUi::dialog` with `Dialog::Input`. |
| `ctx.ui.notify` | claude-code, codebase-memory, codex, context, fusion, insights, mcp, prewalk, rtk-optimizer, session-compaction, session-title | Implemented: `ContextUi::present`. |
| `ctx.ui.select` | mcp, prewalk | Implemented: `ContextUi::dialog` with `Dialog::Select`. |
| `ctx.ui.setStatus` | codebase-memory, context, fusion, insights, prewalk, rtk-optimizer, tasks | Implemented |
| `ctx.waitForIdle` | prewalk | Implemented: `SessionAccess::wait_for_idle`. |
| `element.close` | background-bash, context-view, fusion, insights, memory, powerline, prompt-history, tasks | Implemented |
| `element.update` | background-bash, fusion, insights, powerline, prompt-history, tasks | Implemented |
| `events.emit` | web-access | Implemented: `Registration::emit_event`. |
| `events.on` | codex, markitdown, prewalk | Implemented: `Registration::on_event`. |
| `execution.supportsNativeThinkingUpdates` | claude-code, codex | Implemented |
| `execution.wrapStreamFunction` | codex | Implemented |
| `pi.agentDir` | claude-code, mcp, memory, output-style, rtk-optimizer, subagents | Implemented |
| `pi.appendEntry` | fusion, session-compaction | Implemented: `SessionAccess::append_entry`. |
| `pi.config` | background-bash, browser, claude-code, codebase-memory, codex, fusion, output-style, powerline, prewalk, rtk-optimizer, session-compaction, web-access | Implemented |
| `pi.events` | codex, markitdown, prewalk, web-access | Implemented: `Registration::on_event` and `Registration::emit_event`. |
| `pi.exec` | powerline | Implemented |
| `pi.getActiveTools` | background-bash, codex, context-view, prewalk | Implemented |
| `pi.getAllTools` | context-view | Implemented: `SessionAccess::all_tools`. |
| `pi.getCommands` | context-view | `SessionAccess::commands` returns extension commands and skills. No template command catalog. |
| `pi.getSessionName` | session-title | Implemented: `Transcript::session_name` via `ExtensionContext::read_transcript`. |
| `pi.getSettings` | session-compaction | Implemented: `SessionAccess::settings`. |
| `pi.getThinkingLevel` | prewalk, subagents | Implemented: `ExtensionContext::thinking_level`. |
| `pi.on(after_provider_response)` | powerline | Implemented |
| `pi.on(agent_before_settle)` | prewalk | Implemented |
| `pi.on(agent_end)` | background-bash, powerline, rtk-optimizer | Implemented |
| `pi.on(agent_settled)` | codex, memory, prewalk, session-compaction | Implemented |
| `pi.on(agent_start)` | claude-code, codex, powerline, session-compaction | Implemented |
| `pi.on(before_agent_start)` | claude-code, context-view, output-style, prewalk, rtk-optimizer, session-title, subagents, tasks | Implemented |
| `pi.on(before_provider_request)` | codex | Implemented |
| `pi.on(context)` | context, prewalk | Implemented |
| `pi.on(context_with_system)` | context-view | Implemented |
| `pi.on(input)` | context, prewalk | Implemented |
| `pi.on(message_end)` | background-bash, prewalk | Implemented |
| `pi.on(message_start)` | background-bash | Implemented |
| `pi.on(model_select)` | background-bash, claude-code, codex, memory, powerline, prewalk, session-compaction | Implemented |
| `pi.on(session_before_compact)` | claude-code, codex, session-compaction | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(session_before_fork)` | fusion, session-compaction | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(session_before_switch)` | fusion, session-compaction | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(session_before_tree)` | claude-code, fusion, session-compaction | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(session_compact)` | claude-code, codex, memory, powerline, session-compaction | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(session_compact_failed)` | session-compaction | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(session_shutdown)` | background-bash, browser, claude-code, codebase-memory, codex, context-view, fusion, insights, markitdown, mcp, memory, powerline, prewalk, prompt-history, rtk-optimizer, session-compaction, session-title, subagents, tasks | Implemented |
| `pi.on(session_start)` | background-bash, claude-code, codebase-memory, codex, context, mcp, memory, model-tools, powerline, prewalk, rtk-optimizer, session-compaction, subagents, tasks | Implemented |
| `pi.on(session_tree)` | claude-code, memory, powerline, session-compaction, tasks | Typed hook and runner dispatch. The engine does not yet implement the underlying operation. |
| `pi.on(thinking_level_select)` | powerline, prewalk | Implemented |
| `pi.on(tool_call)` | codebase-memory, markitdown, prewalk, rtk-optimizer | Implemented |
| `pi.on(tool_execution_end)` | powerline, rtk-optimizer | Implemented |
| `pi.on(tool_execution_start)` | rtk-optimizer | Implemented |
| `pi.on(tool_execution_update)` | rtk-optimizer | Implemented |
| `pi.on(tool_result)` | codebase-memory, codex, context, markitdown, rtk-optimizer | Implemented |
| `pi.on(turn_end)` | output-style, powerline, prewalk | Implemented |
| `pi.on(turn_start)` | claude-code, prewalk | Implemented |
| `pi.registerCapability` | ask-user, browser, codebase-memory, context, felan-api, markitdown, mcp, memory, prewalk, subagents, tasks | Implemented |
| `pi.registerCommand` | background-bash, claude-code, codebase-memory, context, context-view, fusion, insights, markitdown, mcp, memory, prewalk, prompt-history, rtk-optimizer, tasks | Implemented |
| `pi.registerProvider` | claude-code, codex, discretestack | Implemented: `Registration::register_provider` and `Registration::register_provider_config`. |
| `pi.registerShortcut` | background-bash, prompt-history, tasks | Implemented |
| `pi.registerTool` | ask-user, background-bash, browser, codebase-memory, codex, felan-api, mcp, model-tools, prewalk, session-compaction, subagents, tasks, web-access | Implemented |
| `pi.runtime` | background-bash, browser, claude-code, codebase-memory, codex, context, insights, markitdown, mcp, memory, model-tools, output-style, powerline, prewalk, rtk-optimizer, session-compaction, session-title, subagents, tasks, web-access | Implemented |
| `pi.savings` | markitdown, output-style, prewalk, rtk-optimizer, subagents | Implemented |
| `pi.selectionAutomation` | prewalk | Implemented |
| `pi.sendMessage` | background-bash, fusion, memory, prewalk | Implemented |
| `pi.sendUserMessage` | prewalk | Implemented: `SessionAccess::send_user_message`. |
| `pi.services` | browser, claude-code, codebase-memory, codex, felan-api, fusion, insights, markitdown, mcp, memory, model-tools, powerline, prewalk, prompt-history, rtk-optimizer, session-title, subagents | Implemented |
| `pi.setActiveTools` | background-bash, codex, prewalk | Implemented |
| `pi.setModel` | prewalk | Implemented |
| `pi.setSessionName` | session-title | Implemented: `SessionAccess::set_session_name`. |
| `pi.setThinkingLevel` | prewalk | Implemented |
| `pi.turnClassification` | prewalk, subagents | Implemented |
| `pi.ui` | ask-user, background-bash, claude-code, codebase-memory, context-view, fusion, insights, markitdown, mcp, memory, powerline, prewalk, prompt-history, rtk-optimizer, tasks | Implemented |
| `pi.ui.canRequest` | insights, mcp | Session audience only. The daemon has no host or owner routing. |
| `pi.ui.notify` | background-bash, claude-code, codebase-memory, fusion, insights, markitdown, mcp, memory, rtk-optimizer | Implemented |
| `pi.ui.present` | background-bash, context-view, fusion, insights, memory, powerline, prompt-history, tasks | Implemented |
| `pi.ui.removeStatus` | insights, memory, powerline | Implemented |
| `pi.ui.request` | ask-user, fusion, insights, mcp, memory, prewalk | Session audience only. No host, owner or transient requests. |
| `pi.ui.request(host)` | insights, mcp, memory | Not implemented. These actions require a local console, not an attached session client. |
| `pi.ui.request(transient)` | mcp | Not implemented. The OAuth dialog needs a host-only request that never enters the store. |
| `pi.ui.status` | insights, memory, powerline | Implemented |
| `pi.updateConfig` | fusion | Implemented |
| `savings.report` | markitdown, output-style, prewalk, rtk-optimizer, subagents | Implemented |
| `selectionAutomation.acquire` | prewalk | Implemented |
| `selectionAutomation.isAutomated` | prewalk | Implemented |
| `selectionAutomation.onManualThinkingSelection` | prewalk | Implemented |
| `selectionAutomation.owner` | prewalk | Implemented |
| `serviceRequirements` | ask-user, browser, claude-code, codebase-memory, codex, felan-api, fusion, insights, markitdown, mcp, memory, model-tools, output-style, powerline, prewalk, prompt-history, rtk-optimizer, session-title, subagents | Implemented: `Extension::service_requirements`. |
| `services.get(BROWSER_AUTHORIZATION_SERVICE)` | browser | The package defines its `ServiceContract<T>`. The host binds the implementation. |
| `services.get(BROWSER_LIVE_VIEW_SERVICE)` | browser | The package defines its `ServiceContract<T>`. The host binds the implementation. |
| `services.get(FELAN_PLATFORM_SERVICE)` | felan-api | Typed contract `services::FELAN_PLATFORM_SERVICE`. The host supplies the provider. |
| `services.get(HOST_MAINTENANCE_SERVICE)` | memory | Typed contract `services::HOST_MAINTENANCE_SERVICE`. The host supplies the provider. |
| `services.get(HOST_MODELS_SERVICE)` | memory | Typed contract `services::HOST_MODELS_SERVICE`. The host supplies the provider. |
| `services.get(HOST_WORKERS_SERVICE)` | memory | Typed contract `services::HOST_WORKERS_SERVICE`. The host supplies the provider. |
| `services.get(MCP_OAUTH_CALLBACK_SERVICE)` | mcp | The package defines its `ServiceContract<T>`. The host binds the implementation. |
| `services.get(MODELS_SERVICE)` | codex, fusion, memory, model-tools, powerline, session-title | Implemented |
| `services.get(RUNTIME_DEPENDENCIES_SERVICE)` | claude-code, codebase-memory, markitdown, rtk-optimizer | Implemented |
| `services.get(RUNTIME_LIFETIME_SERVICE)` | codebase-memory, memory | Typed contract `services::RUNTIME_LIFETIME_SERVICE`. The host supplies the provider. |
| `services.get(SECRETS_SERVICE)` | mcp | Implemented |
| `services.get(SESSIONS_HISTORY_SERVICE)` | insights, prompt-history | Implemented |
| `services.get(SESSIONS_SERVICE)` | memory, powerline, prewalk, subagents | Implemented |
| `services.get(USAGE_SERVICE)` | powerline | Typed contract `services::USAGE_SERVICE`. The host supplies the provider. |
| `services.provide(MEMORY_SCHEDULER_SERVICE)` | memory | The package defines its `ServiceContract<T>`. The host binds the implementation. |
| `turnClassification.register` | prewalk, subagents | Implemented |
| `turnClassification.result` | prewalk, subagents | Implemented |

No first-party factory registers a Pi flag, message renderer, entry renderer, tool renderer, virtual model or MCP server. The MCP extension registers ordinary tools. No first-party factory calls `setLabel`. The two native provider registrations come from codex and discretestack. Claude Code uses the name and config overload.

The PDF request uses `felan:markitdown:pdf-convert:v1`. Its listener claims the request synchronously and returns an asynchronous conversion. Prewalk and codex receive `felan:run-hold` and may refuse synchronously.

## Runtime and service calls

Methods below are the calls on runtime and service objects, after the extension has obtained the binding above. Browser authorization, browser live view and the MCP OAuth callback are package-owned contracts. The package and its host must agree on their types.

| TypeScript member | Extensions | Rust coverage |
| --- | --- | --- |
| `AgentRuntime.classifier` | model-tools, prewalk, session-compaction, subagents | Implemented: `AgentRuntime::classifier`. |
| `AgentRuntime.cwd` | background-bash, browser, claude-code, codebase-memory, codex, markitdown, mcp, memory, rtk-optimizer | Implemented: `AgentRuntime::cwd`. |
| `AgentRuntime.exec` | background-bash, browser, claude-code, codebase-memory, insights, markitdown, memory, rtk-optimizer | Implemented: `AgentRuntime::exec`. |
| `AgentRuntime.files` | claude-code, memory | Implemented: `AgentRuntime::files`. |
| `AgentRuntime.getEnvironmentVariable` | mcp | Implemented: `AgentRuntime::get_environment_variable`. |
| `AgentRuntime.host` | powerline | Implemented: `AgentRuntime::host`. |
| `AgentRuntime.kind` | background-bash, browser, claude-code, codebase-memory, tasks | Implemented: `AgentRuntime::kind`. |
| `AgentRuntime.listFiles` | memory, subagents | Implemented: `AgentRuntime::list_files`. |
| `AgentRuntime.logger` | background-bash, browser, claude-code, memory, powerline, prewalk, session-compaction, session-title, subagents | Implemented: `AgentRuntime::logger`. |
| `AgentRuntime.mkdir` | codex, memory | Implemented: `AgentRuntime::mkdir`. |
| `AgentRuntime.passive` | background-bash | Implemented: `AgentRuntime::passive`. |
| `AgentRuntime.privateRuntime` | codebase-memory | Implemented: `AgentRuntime::private_runtime`. |
| `AgentRuntime.processes` | background-bash, codebase-memory | Implemented: `AgentRuntime::processes`. |
| `AgentRuntime.readAgentFile` | mcp | Implemented: `AgentRuntime::read_agent_file`. |
| `AgentRuntime.readFile` | browser, codex, context, markitdown, mcp, memory, model-tools, output-style, subagents | Implemented: `AgentRuntime::read_file`. |
| `AgentRuntime.remove` | codex, memory | Implemented: `AgentRuntime::remove`. |
| `AgentRuntime.shell` | background-bash, codebase-memory, web-access | Implemented: `AgentRuntime::shell`. |
| `AgentRuntime.storage` | background-bash, browser, claude-code, codebase-memory, insights, markitdown, memory, model-tools, rtk-optimizer, subagents, tasks | Implemented: `AgentRuntime::storage`. |
| `AgentRuntime.tasks` | tasks | Implemented: `AgentRuntime::tasks`. |
| `AgentRuntime.terminals` | background-bash | Implemented: `AgentRuntime::terminals`. |
| `AgentRuntime.userHome` | subagents | Implemented: `AgentRuntime::user_home`. |
| `AgentRuntime.writeFile` | codex, memory | Implemented: `AgentRuntime::write_file`. |
| `BrowserAuthorizationService.authorize` | browser | Package-owned method. The package defines it on its typed service. |
| `BrowserAuthorizationService.checkExecution` | browser | Package-owned method. The package defines it on its typed service. |
| `BrowserLiveViewService.report` | browser | Package-owned method. The package defines it on its typed service. |
| `BrowserLiveViewService.withdraw` | browser | Package-owned method. The package defines it on its typed service. |
| `FelanPlatformService.execute` | felan-api | Implemented: `FelanPlatform::execute`. |
| `FelanPlatformService.teamSlug` | felan-api | Implemented: `FelanPlatform::team_slug`. |
| `HostMaintenance.agentDir` | memory | Implemented: `HostMaintenance::agent_dir`. |
| `HostMaintenance.allowedModels` | memory | Implemented: `HostMaintenance::allowed_models`. |
| `HostMaintenance.modelRuntime` | memory | Implemented: `HostMaintenance::model_runtime`. |
| `HostMaintenance.openWorker` | memory | Implemented: `HostMaintenance::workers().open`. |
| `HostMaintenance.sessions` | memory | Implemented: `HostMaintenance::sessions`. |
| `HostMaintenance.signal` | memory | Implemented: `HostMaintenance::signal`. |
| `McpOAuthCallbackService.openAuthorizationUrl` | mcp | Package-owned method. The package defines it on its typed service. |
| `McpOAuthCallbackService.reserve` | mcp | Package-owned method. The package defines it on its typed service. |
| `ModelsService.classifier` | memory | Implemented: `ModelsService::classifier`. |
| `ModelsService.completeSimple` | fusion, session-title | Implemented: `ModelsService::complete_simple`. |
| `ModelsService.generateImages` | model-tools | Implemented: `ModelsService::generate_images`. |
| `ModelsService.getAvailable` | codex, fusion, memory, session-title | Implemented: `ModelsService::get_available`. |
| `ModelsService.getAvailableOfType` | model-tools | Implemented: `ModelsService::get_available_images`. |
| `ModelsService.getSubscriptionUsage` | powerline | Implemented: `ModelsService::subscription_usage`. |
| `RuntimeDependenciesService.install` | claude-code, codebase-memory, markitdown, rtk-optimizer | Implemented: `RuntimeDependenciesService::install`. |
| `RuntimeLifetime.register` | codebase-memory, memory | Implemented: `RuntimeLifetime::register`. |
| `SecretsService.read` | mcp | Implemented: `SecretsService::read`. |
| `SecretsService.remove` | mcp | Implemented: `SecretsService::remove`. |
| `SecretsService.write` | mcp | Implemented: `SecretsService::write`. |
| `SessionManager.appendCustomEntry` | memory | Implemented: `Transcript::append_custom_entry`. |
| `SessionManager.appendSessionInfo` | memory | Implemented: `Transcript::append_session_info`. |
| `SessionManager.inMemory` | memory | Implemented: `Transcript::in_memory`. |
| `SessionsHistory.checkpoint` | memory, prompt-history | Implemented: `SessionsHistory::checkpoint`. |
| `SessionsHistory.current` | memory, prewalk, subagents | Implemented: `SessionsHistory::current`. |
| `SessionsHistory.history` | insights, memory, prompt-history | Implemented: `SessionsHistory::history`. |
| `SessionsHistory.list` | insights, memory, prompt-history | Implemented: `SessionsHistory::list`. |
| `SessionsService.cancel` | subagents | Implemented: `SessionsService::cancel`. |
| `SessionsService.create` | subagents | Implemented: `SessionsService::create`. |
| `SessionsService.execution` | subagents | Implemented: `SessionsService::execution`. |
| `SessionsService.executions` | powerline, subagents | Implemented: `SessionsService::executions`. |
| `SessionsService.steer` | subagents | Implemented: `SessionsService::steer`. |
| `SessionsService.subscribe` | powerline, subagents | Implemented: `SessionsService::subscribe`. |
| `UsageService.querySavings` | powerline | Implemented: `UsageService::query_savings`. |
