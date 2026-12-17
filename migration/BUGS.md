# Defects found during the Rust port

This ledger covers the 349 commits in `6936aa85..2b7b0834`, as of 2026-12-06. Entries for later commits are added as they are fixed. It separates defects in the Rust port, bugs in the TypeScript original found during the port, and defects in the comparison tools, fixtures and recordings.

The coordinating session adds an entry in the commit that fixes the defect or the next commit. Use the fixing commit date and the discovery evidence in Found. Record the affected crate or tool, the symptom, the cause, the fix hashes, and the test or scenario that would catch it in Held by. Write `nothing` if no such check was found. Keep one entry per defect, even if the fix took more than one commit. A fix hash is evidence for its entry unless a more specific source is given. Source paths and line numbers refer to the tree at `2b7b0834`.

## Counts

| Group | Entries |
| --- | ---: |
| Defects of the Rust port | 183 |
| Bugs of the TypeScript original | 20 |
| Defects of comparison tools, fixtures and recordings | 96 |

Counts by crate or tool are below. The shared WAL readiness check appears under both tools, but counts once in the group total.

| Crate or tool | Rust port | TypeScript original | Tools, fixtures and recordings |
| --- | ---: | ---: | ---: |
| `acp-compare` | 0 | 0 | 3 |
| `cli-compare` | 0 | 0 | 6 |
| `client-perf` | 0 | 0 | 3 |
| `felan-auth` | 1 | 0 | 0 |
| `felan-catalog` | 2 | 0 | 1 |
| `felan-cli` | 0 | 1 | 1 |
| `felan-client` | 3 | 0 | 0 |
| `felan-daemon` | 73 | 4 | 2 |
| `felan-daemon-bin` | 6 | 1 | 1 |
| `felan-engine` | 12 | 0 | 1 |
| `felan-ext-background-bash` | 2 | 1 | 0 |
| `felan-ext-browser` | 1 | 0 | 0 |
| `felan-ext-claude-code` | 5 | 1 | 1 |
| `felan-ext-codebase-memory` | 1 | 0 | 0 |
| `felan-ext-codemode` | 4 | 0 | 0 |
| `felan-ext-discretestack` | 1 | 0 | 0 |
| `felan-ext-insights` | 2 | 0 | 0 |
| `felan-ext-mcp` | 2 | 0 | 0 |
| `felan-ext-memory` | 8 | 2 | 2 |
| `felan-ext-powerline` | 2 | 0 | 1 |
| `felan-ext-prewalk` | 1 | 0 | 0 |
| `felan-ext-tasks` | 1 | 0 | 0 |
| `felan-extension` | 2 | 0 | 0 |
| `felan-models` | 2 | 0 | 0 |
| `felan-models-anthropic` | 1 | 0 | 0 |
| `felan-models-google` | 0 | 0 | 1 |
| `felan-models-pi-messages` | 2 | 0 | 0 |
| `felan-models-responses` | 3 | 0 | 0 |
| `felan-remote` | 0 | 0 | 1 |
| `felan-runtime` | 1 | 0 | 0 |
| `felan-store` | 2 | 0 | 0 |
| `felan-tls` | 2 | 0 | 0 |
| `felan-tui` | 33 | 4 | 0 |
| `felan-tui-agents` | 0 | 2 | 0 |
| `felan-tui-dialogs` | 0 | 2 | 0 |
| `felan-tui-forms` | 0 | 2 | 0 |
| `felan-tui-markdown` | 3 | 0 | 0 |
| `felan-tui-screen` | 3 | 0 | 1 |
| `felan-tui-view` | 2 | 0 | 0 |
| `linux-check` | 0 | 0 | 4 |
| `packaging` | 0 | 0 | 3 |
| `perf-compare` | 0 | 0 | 7 |
| `session-compare` | 0 | 0 | 35 |
| `store-copy` | 0 | 0 | 3 |
| `tui-compare` | 0 | 0 | 18 |
| `verify` | 0 | 0 | 1 |
| `windows-check` | 0 | 0 | 1 |

## Defects of the Rust port

### R-001 Extension forms changed key order

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The fix adds a byte comparison against the recorded `s04` ask-user form. The commit does not name who first spotted it. |
| Where | `felan-extension` |
| Symptom | Interaction frames and stored interactions changed the order of the form's JSON keys. |
| Cause | Serializing just the typed form wrote its declaration order. The extension now keeps the validated wire value alongside the typed form. |
| Fix | `2acc3b1f` |
| Held by | `keeps_the_authors_key_order_and_exposes_typed_fields`. |

### R-002 The title request followed the agent request

| Field | Record |
| --- | --- |
| Found | 2026-12-02. First wave of extension comparisons, reported in `dd6a1184`. |
| Where | `felan-daemon` |
| Symptom | In a session with automatic titles, the first two provider requests could come in the wrong order. |
| Cause | Cause not recorded beyond the ordering of the foreground prompt and the background title request. |
| Fix | `dd6a1184` |
| Held by | `generated-title` on `k4-title`. |

### R-003 Late tools moved out of their package's place in the catalog

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The compaction checkpoint and I-016 record the order difference. The first failing case is not named. |
| Where | `felan-engine` |
| Symptom | A tool activated after startup appeared at the end rather than with the tools from its own package. |
| Cause | The catalog walked activation order instead of registry order. |
| Fix | `cc45a7b3` |
| Held by | nothing. |

### R-004 A title update erased a streaming reply

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The fix adds a projection test. The first failing comparison is not named. |
| Where | `felan-daemon` |
| Symptom | The TypeScript TUI lost the live text while the Rust daemon was still sending the reply. |
| Cause | Appending a title entry sent a branch update, which clears live text. The daemon now waits to send the title-only branch update until the reply ends, while still publishing the title. See I-014. |
| Fix | `ec8af611` |
| Held by | `title_update_preserves_live_text_until_message_end`. |

### R-005 The daemon did not expose settings for the registered compaction extension

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The compaction checkpoint in `cc45a7b3` and the config follow-up in `ec8af611`. No first failing case is named. |
| Where | `felan-daemon` |
| Symptom | A client could not configure the extension through the daemon like it could on the original. |
| Cause | The daemon registered the extension without its four configuration field definitions. The fix adds the definitions and checks that `minContextTokens` is a nonnegative finite integer. |
| Fix | `ec8af611` |
| Held by | nothing. |

### R-006 Agent logs were not flushed before restart closed clients

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The fixing commit names the failure but does not say where it first appeared. |
| Where | `felan-daemon` |
| Symptom | A restart could close clients without flushing the agent logs they would use to inspect the preceding run. |
| Cause | The restart path did not await closure of the agent log writer. |
| Fix | `ec8af611` |
| Held by | nothing. |

### R-007 Claude Code lost a held rate-limit response

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The Claude Code race recordings in `a4d3f024` compare the order of usage reports and stream events. |
| Where | `felan-ext-claude-code` |
| Symptom | The caller could miss a provider rate-limit update while a turn continued after a tool call. |
| Cause | The provider discarded the event with the previous turn's number instead of holding it until the continuation acknowledged the tool results. |
| Fix | `a4d3f024` |
| Held by | `original_provider_races`. |

### R-008 Claude Code could not resume after the helper died during a tool handoff

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The Claude Code race recordings in `a4d3f024` cover the failed handoff. |
| Where | `felan-ext-claude-code` |
| Symptom | A prompt could fail instead of rebuilding its query if the helper disappeared before taking the tool results. |
| Cause | The provider did not track whether the helper had acknowledged the tool results or discard the old resume state when that handoff failed. |
| Fix | `a4d3f024` |
| Held by | `original_provider_races`. |

### R-009 Subagent steering and completion messages were missing from the queue clients saw

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The sixteen-extension session comparison named in `61b56157`. |
| Where | `felan-daemon` |
| Symptom | Steering a subagent or sending a completion to its parent did not show the queued message in the client's session state. |
| Cause | Those paths delivered input without calling the projection's queue observer. |
| Fix | `61b56157` |
| Held by | `execution-steer` and `execution-child-tool` on `k4`. |

### R-010 Cancelling a child could wait on the run it was trying to stop

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The child execution and cancellation comparisons in `61b56157`. |
| Where | `felan-daemon` |
| Symptom | A request to cancel a child could get stuck behind the child's active turn. |
| Cause | The controller awaited the engine abort in the select branch for the run it was trying to stop. It now signals abort and lets the run finish. |
| Fix | `61b56157` |
| Held by | `execution-cancel` on `k4`. |

### R-011 Cancelling nested children left the wrong completion and queue state

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The nested cancellation comparison named in `714d1c86`. |
| Where | `felan-daemon` |
| Symptom | Cancelling a tree of subagents did not produce the original's completion state in the parent and child sessions. |
| Cause | The daemon did not finish nested cancellations in reverse tree order, clear the aborted child's queue or publish the completion at the abort boundary. |
| Fix | `714d1c86` |
| Held by | `execution-cancel-tree` on `k4`. |

### R-012 OAuth refresh could not read a credential with no headers

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The provider integration in `485c9617` exposed it. The fixing message does not name the failing case. |
| Where | `felan-auth` |
| Symptom | A model request could fail to use its OAuth credential even though the credential had the token it needed. |
| Cause | `RequestAuth` omitted an empty headers map on serialization but did not make the field optional on deserialization. The fix defaults the missing map to empty. |
| Fix | `485c9617` |
| Held by | `oauth_refreshes_before_the_first_turn_and_again_after_expiry`. |

### R-013 The OAuth callback showed plain text instead of the login result page

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The setup checkpoint named it as a known defect in `049ff9cd`. |
| Where | `felan-daemon` |
| Symptom | People who completed sign-in saw a plain text callback instead of Pi's browser page. |
| Cause | The Rust callback handler sent its own text response rather than rendering the recorded success or failure page. |
| Fix | `9539bba1` |
| Held by | `oauth_setup_through_daemon_ipc`. |

### R-014 Claude Code events exposed inconsistent views of the same assistant message

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The setup follow-up aligned the bridge output in `9539bba1`. The first failing check is not named. |
| Where | `felan-ext-claude-code` |
| Symptom | A subscriber to events for a complete assistant message saw earlier versions of that message, unlike the TypeScript bridge. |
| Cause | The bridge built the events as it read each block rather than giving them all the final message state. |
| Fix | `9539bba1` |
| Held by | nothing. |

### R-015 The provider header hook ran too late

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The setup follow-up names the adapter dispatch finding in `migration/MAP.md:408-413`. The first failing case is not named. |
| Where | `felan-engine` |
| Symptom | A header hook could see the adapter's authorization header or remove an adapter header. Codex could also change its connection key when unrelated headers changed. |
| Cause | The port called the hook inside each adapter after assembling transport headers. Pi calls it on the credential and caller headers before dispatch. |
| Fix | `a335d1ee` |
| Held by | nothing. |

### R-016 A parked Codex WebSocket missed the server's close

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The daemon-level Codex WebSocket comparison in `47ea45af`. |
| Where | `felan-models-responses` |
| Symptom | The next prompt could try to continue on a connection the server had closed while the session was idle. |
| Cause | The cached connection was not watched for a close while parked. |
| Fix | `47ea45af` |
| Held by | `codex-websocket-reconnect` on `k7`. |

### R-017 Cancelling setup did not stop the installer

| Field | Record |
| --- | --- |
| Found | 2026-12-03. A binary test cancels a MarkItDown install with a scripted worker. |
| Where | `felan-daemon` |
| Symptom | An installer command could keep running after the job was cancelled and report more status. |
| Cause | The installer got a runtime that did not attach the job's cancellation signal to exec and shell calls. |
| Fix | `78acebc0` |
| Held by | `cancelling_a_markitdown_install_stops_the_running_python`. |

### R-018 A shell-command key could run on every request

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The credential parity follow-up documented this in `migration/MAP.md:399`. |
| Where | `felan-daemon` |
| Symptom | A shell-command key could execute on every model request rather than once in the daemon process. |
| Cause | The daemon did not keep the ordinary result in a process-wide cache. The fix shares the result until the key is saved again. |
| Fix | `0d2e1a8a` |
| Held by | `saving_a_command_key_forgets_its_remembered_result` covers the cache and invalidation. `provider-shell-key` on `k7` exercises a command key through the daemon. |

### R-019 A stored DiscreteStack command key was not resolved

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The credential parity follow-up in `0d2e1a8a` and `migration/MAP.md:399`. |
| Where | `felan-daemon` |
| Symptom | The stored key could work as a direct value but not when specified as a command, as Pi allows. |
| Cause | The DiscreteStack credential path did not use the command resolver. It now shares the process cache for command keys. |
| Fix | `0d2e1a8a` |
| Held by | nothing specific to a DiscreteStack command key was confirmed. |

### R-020 Session stdio children were invisible to process tracking

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The stdio parity follow-up in `13518fd4` and `7a459aaa`. The first failing case is not named. |
| Where | `felan-daemon` |
| Symptom | A client could not see a session transport start or exit in the foreground process list. |
| Cause | `start_stdio` passed straight to the runtime without a process row or updates. The helper used only by the Rust Claude Code adapter remains unlisted. |
| Fix | `13518fd4` |
| Held by | `mcp-tools` on `k8` records process updates. |

### R-021 Tool output went to listeners before extension hooks edited it

| Field | Record |
| --- | --- |
| Found | 2026-12-03. An engine test checks a hook that rewrites a partial update and the final result. I-017 explains why foreground Bash does not show the partial update end to end. |
| Where | `felan-engine` |
| Symptom | Clients saw the raw tool output instead of the output the extension returned. |
| Cause | The engine serialized the update or result before running the hook. |
| Fix | `af13c41e` |
| Held by | `publishes_tool_output_after_mutating_hooks`. |

### R-022 MCP sign-in denial showed up as a failure

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The coordinating review in `migration/MAP.md:365`. |
| Where | `felan-ext-mcp` |
| Symptom | When a person denied authorization, MCP reported a failed request instead of a cancelled sign-in. |
| Cause | The callback reservation returned failure text but lost `access_denied`. |
| Fix | `b30e745f` |
| Held by | `mcp-oauth-denied` on `k8`. |

### R-023 Insights displayed negative zero totals

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The new insights scenarios found this, per `migration/MAP.md:352`. |
| Where | `felan-ext-insights` |
| Symptom | An empty range displayed `Messages: -0` and `Tokens: -0`. |
| Cause | Summing an empty floating-point iterator started at negative zero. The dashboard now adds from positive zero. |
| Fix | `d4ce7381` |
| Held by | `a_range_without_sessions_prints_zero_totals`. |

### R-024 An invalid Chrome lease upgrade hid a valid client

| Field | Record |
| --- | --- |
| Found | 2026-12-03. Review, recorded in `migration/MAP.md:339`. |
| Where | `felan-daemon-bin` |
| Symptom | A valid local client could connect but wait until the lease was cancelled. |
| Cause | The lease stopped waiting for the earlier client when a later invalid upgrade finished first. |
| Fix | `4f91047c` |
| Held by | `an_invalid_upgrade_does_not_hide_a_client_that_connected_before_it`. |

### R-025 Always-allow reported checking Chrome before acknowledging the answer

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The browser consent comparison, `migration/MAP.md:340`. |
| Where | `felan-daemon` |
| Symptom | The client received the `Checking Chrome` status before it got its consent answer reply. |
| Cause | The session config writer let the authorization code publish before the reply. The original waits on file I/O when saving the setting. |
| Fix | `4f91047c` |
| Held by | `browser-authorize-always` on `k8`. |

### R-026 A same-millisecond heartbeat invalidated a new memory lock

| Field | Record |
| --- | --- |
| Found | 2026-12-03. A paused-clock test reached it, per `6d42fad3` and `migration/MAP.md:311`. |
| Where | `felan-ext-memory` |
| Symptom | The holder could lose its writer lock on the first heartbeat. |
| Cause | On macOS the write could set the modification time before the birth time, which moved the birth time used in the lock identity. The heartbeat now writes the next whole millisecond. |
| Fix | `6d42fad3` |
| Held by | nothing. |

### R-027 A memory store read overlapping replacement reported malformed data

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The storage and processing tests in `6d42fad3`. |
| Where | `felan-ext-memory` |
| Symptom | Reading state or control while another task wrote it could fail with a malformed file even though both versions were valid. |
| Cause | Writers replace the file by rename. The reader did not retry its snapshot when the file changed during the read. |
| Fix | `6d42fad3` |
| Held by | `a_reader_never_fails_while_the_state_file_is_replaced`. |

### R-028 A memory worker journal did not match the original's entries

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The memory run scenario or test noted at `migration/MAP.md:306-307`. The exact first check is not named. |
| Where | `felan-daemon-bin` |
| Symptom | The retained journal used a different session ID version and lacked the model, thinking level and system message entries. |
| Cause | The worker used UUIDv4 and did not add those entries to the journal. It now uses UUIDv7 and adds them. |
| Fix | `1d6bcafa` |
| Held by | `memory-dream` on `k8` compares the retained journal. |

### R-029 The memory open form preceded the command reply

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The memory open scenario or test noted at `migration/MAP.md:306-309`. |
| Where | `felan-ext-memory` |
| Symptom | A client could receive the host form for `/memory open` before the command reply. |
| Cause | The Rust handler did not resolve the project again before asking. The original does that file I/O first. |
| Fix | `1d6bcafa` |
| Held by | `memory-open` and `memory-open-failed` on `k8`. |

### R-030 The memory scheduler read an old set of blocked checkpoints

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The memory scenario or test noted at `migration/MAP.md:306-313`. The exact first check is not named. |
| Where | `felan-ext-memory` |
| Symptom | A scheduling decision could use stale information about which checkpoints were blocked. |
| Cause | The scheduler copied the set before the store read and used the old copy afterward. |
| Fix | `1d6bcafa` |
| Held by | nothing. |

### R-031 A draining daemon waited on a memory worker that could not finish

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The memory stop comparison in `migration/MAP.md:304-308`. |
| Where | `felan-daemon` |
| Symptom | A `host.stop` with drain could hang while a dreaming worker waited for a provider reply that did not arrive. |
| Cause | The daemon did not interrupt the host worker at the start of drain. The paired fix records an interrupted prompt as cancelled even if the turn returns another result. |
| Fix | `1d6bcafa`, `75ea71f4` |
| Held by | `memory-stop` on `k8`. |

### R-032 The hello operation list did not retain the original's order

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The packaged-host catalog narrowed the comparison rule in `68e1ef2b`. The earlier rule ignored the full list, as described in C-001. |
| Where | `felan-daemon` |
| Symptom | Clients could see the implemented operations in another order. The three remote operations were also absent at that point because their implementation was pending, per I-004. |
| Cause | The Rust daemon used its own order. The packaged host work ordered the existing entries, and K9 filled the three remote slots and removed the exception. |
| Fix | `3ee06cf6`, `ab203c0b` |
| Held by | `packaged-catalog` and the session comparisons that check `hello`. |

### R-033 A newly attached client could miss an event

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The packaged tmux `session-fork` case, `migration/MAP.md:268`. |
| Where | `felan-daemon` |
| Symptom | The footer after a fork could stay on its loading line until the next prompt. |
| Cause | The daemon took a snapshot, then awaited a flush before adding the client to the attachment list. A frame published during that wait went only to existing clients. |
| Fix | `3045941e` |
| Held by | `session-fork` in tmux. |

### R-034 An unused remote connector delayed shutdown

| Field | Record |
| --- | --- |
| Found | 2026-12-04. K9 compared `host.stop` on a host without a remote credential, as reported in `ab203c0b`. |
| Where | `felan-daemon` |
| Symptom | The client could still get session frames after the stop reply where the original closed first. |
| Cause | Shutdown waited for a connector that had no credential, recorded session or request. See I-022 for the timing that still depends on disposal. |
| Fix | `ab203c0b` |
| Held by | nothing. |

### R-035 Prewalk sent the system prompt after the hidden memory message

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The coordinating live Codex check for M4, `migration/MAP.md:232`. |
| Where | `felan-ext-prewalk` |
| Symptom | Codex could receive the hidden memory message first, with system prompt sections sent afterward as updates. The scripted completions model had merged the messages and did not expose this. |
| Cause | Prewalk returned the same message handles. The engine only combined the system prompt sections and tool declarations when the hook returned new messages. |
| Fix | `e00107e7` |
| Held by | `codex-startup-memory`, `codex-startup-memory-tool` and `codex-startup-memory-continuation` on `k8`. |

### R-036 The host did not know DiscreteStack was available

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The live M4 comparison with DiscreteStack, `migration/MAP.md:243`. |
| Where | `felan-daemon` |
| Symptom | With only a DiscreteStack credential, `sessions.create` failed with `No model is available`. |
| Cause | Rust knew the provider only as a session extension. The binary now registers its models and credential reader in the host model runtime. |
| Fix | `fb2c4094` |
| Held by | `discretestack-credential` and `discretestack-disabled` on `packaged`. |

### R-037 An explicit unavailable model was not rejected by session creation

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The live M4 provider follow-up in `fb2c4094`. The first check is not named. |
| Where | `felan-daemon` |
| Symptom | An explicit model that the host could not use did not get the original's `not_found` response at creation. |
| Cause | Session creation lacked the explicit availability check. |
| Fix | `fb2c4094` |
| Held by | nothing. |

### R-038 Host status did not say what setup was missing

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The M4 provider follow-up, `migration/MAP.md:244-245`. |
| Where | `felan-daemon` |
| Symptom | A client asking for host status could not tell it still needed a model provider or that the remote connector had stopped. |
| Cause | `host.status` always returned an empty setup list. |
| Fix | `fb2c4094` |
| Held by | `host-status-no-provider` on `packaged` checks the missing provider. No check of the stopped connector was confirmed. |

### R-039 A new runtime directory got a trailing separator

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The ACP comparison exposed the rejected `hello`, per `dae1e34e`. |
| Where | `felan-client` |
| Symptom | Both daemons rejected the Rust client's first connection if its runtime directory did not yet exist. |
| Cause | Joining an empty path remainder appended a separator, and daemons compared the directory as text. |
| Fix | `dae1e34e` |
| Held by | `a_missing_last_component_gets_no_trailing_separator`. |

### R-040 Queued text deltas were not merged

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The daemon performance comparison and follow-up in `117a95f1` and `e2106ce0`. |
| Where | `felan-daemon` |
| Symptom | A fast 20,000-delta reply put 20,000 frames on the wire instead of merging deltas that were still waiting to go out, as the original did. |
| Cause | The Rust queue added another frame for each delta. The fix merges into the last eligible queued frame under the original's limits. |
| Fix | `117a95f1`, `e2106ce0` |
| Held by | nothing. The `stream.long` benchmark measures frame count but does not assert a budget. |

### R-041 An undisplayed custom message inserted a blank line

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The panels unit reported it in `b83c2207`. |
| Where | `felan-tui-view` |
| Symptom | The transcript showed extra blank lines for hidden custom messages. |
| Cause | The renderer inserted spacing before checking whether the message presentation accepted that message kind. |
| Fix | `b83c2207` |
| Held by | `transcript_recordings_match` replays transcript layouts. |

### R-042 The TUI omitted the empty footer row

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The first TUI comparison found a one-row difference on the startup ready screen (`f335dd3b`). |
| Where | `felan-tui` |
| Symptom | The editor and bottom area did not line up with the original when no footer text was available. |
| Cause | The TUI mounted the footer only when it had content, rather than reserving the row for a selected session. |
| Fix | `30512acb` |
| Held by | `startup` in tmux. |

### R-043 The TUI sent a prompt with the wrong identifier

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The default TUI scenario round in `30512acb`. The first failing case is not named. |
| Where | `felan-tui` |
| Symptom | A typed prompt could fail to reach the intended session. |
| Cause | The submit action used the attachment ID instead of the session ID. |
| Fix | `30512acb` |
| Held by | `greeting` and the prompt scenarios in tmux. |

### R-044 The settings menu did not use the original's groups

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The `settings` tmux comparison passed after the second TUI round in `30512acb`. |
| Where | `felan-tui` |
| Symptom | The settings screen did not show the same groups and choices as the TypeScript TUI. |
| Cause | The application did not use the grouped settings flow. The fix replaces that screen and routes its actions through the settings module. |
| Fix | `30512acb` |
| Held by | `settings` in tmux. |

### R-045 A process panel sent a stale UI revision

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The `process-control` tmux case in `30512acb` and its follow-up in `360e886b`. |
| Where | `felan-tui` |
| Symptom | A user trying to write to a process got a stale UI action rejection. |
| Cause | The panel kept the old presentation instead of adopting revisions of its live view. |
| Fix | `360e886b` |
| Held by | `process-control` in tmux. |

### R-046 An unchanged setup job poll closed the setup view

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The third TUI round in `360e886b`. The first failing case is not named. |
| Where | `felan-tui` |
| Symptom | A user could lose the setup view while the job was still running. |
| Cause | The application treated an unchanged job read as a reason to close the view. |
| Fix | `360e886b` |
| Held by | nothing. |

### R-047 The Linux PTY dropped child startup errors

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The Linux container test report, `migration/tools/linux-check/RESULTS.md:11-15`. |
| Where | `felan-runtime` |
| Symptom | A failed `chdir` or `execvp` gave no PTY output on Linux, where the original prints the OS error and exits with code 1. |
| Cause | Rust completed an empty process handle on both Linux and macOS. The fix writes the Linux startup error and preserves the silent macOS behavior. |
| Fix | `2810faf9` |
| Held by | `real_pty_io_unicode_ctrl_c_and_cwd_containment`. |

### R-048 The agent rail did not show a running child's activity until navigation

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The `k6-subagent-complete` and `k6-parent-cancel` tmux cases, per `67e493a9`. |
| Where | `felan-tui` |
| Symptom | A subagent could be active while the rail showed no live child activity. Opening the navigator made the activity visible. |
| Cause | The rail did not subscribe to the child's session. It now shares the navigator's child attachment. |
| Fix | `67e493a9` |
| Held by | `k6-subagent-complete` and `k6-parent-cancel` in tmux. |

### R-049 Model scopes did not follow minimatch

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The model list audit and recorded pattern pairs in `bf714268`. |
| Where | `felan-catalog` |
| Symptom | Enabled-model scopes could select the wrong models when a pattern used range steps, padding, nested groups, POSIX classes or special path components. |
| Cause | The Rust glob matcher did not implement the original's minimatch rules for those patterns. |
| Fix | `bf714268` |
| Held by | `minimatch_matrix` checks the recorded pattern and model pairs. The deliberate brace expansion limit remains in I-005. |

### R-050 An older Radius login did not retain its gateway models

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The model list audit in `bf714268`. |
| Where | `felan-catalog` |
| Symptom | A person who had signed in with an older build could lose the model list associated with an existing Radius gateway credential. |
| Cause | The model list did not read the gateway configuration from an older credential. |
| Fix | `bf714268` |
| Held by | `legacy_radius_models_and_cache_match_pi`. |

### R-051 A Radius alias refreshed the wrong credential slot

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The model list audit in `bf714268`. |
| Where | `felan-daemon` |
| Symptom | A Radius provider alias did not refresh its own saved OAuth token. |
| Cause | The alias used the base provider's storage key when refreshing. |
| Fix | `bf714268` |
| Held by | nothing. |

### R-052 Replacing a provider left its built-in image models visible

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The model list audit, `migration/prompts/K13.md:33`. |
| Where | `felan-extension` |
| Symptom | An extension could replace a provider and offer no image models, but the replaced provider's built-in image models still appeared. |
| Cause | The filtering logic did not hide the old image models unless the replacement also supplied images. |
| Fix | `bf714268` |
| Held by | nothing. |

### R-053 The working indicator did not follow the original

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The fifth terminal comparison round in `a13f0dc9`. |
| Where | `felan-tui` |
| Symptom | The waiting display did not show the same working frames and border as the original. |
| Cause | The screen was not drawing the original's working animation at its scheduled times. |
| Fix | `a13f0dc9` |
| Held by | nothing specific to the animation was confirmed. |

### R-054 The final TUI draw ran before detach

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The fifth terminal comparison round in `a13f0dc9`. |
| Where | `felan-tui` |
| Symptom | The last draw and the resume hint did not follow the original's exit sequence. |
| Cause | The client cleared or stopped the screen before detaching, rather than detaching before the final draw and writing the resume hint afterward. |
| Fix | `a13f0dc9` |
| Held by | nothing. |

### R-055 Transcript notes kept the old theme during preview

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The fifth terminal comparison round in `a13f0dc9`. |
| Where | `felan-tui-view` |
| Symptom | Notes in the transcript did not take the previewed theme's colors. |
| Cause | The note components retained their previous paint values when the transcript theme changed. |
| Fix | `a13f0dc9` |
| Held by | nothing specific to notes in the theme preview was confirmed. |

### R-056 The idle terminal client kept waking itself

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The isolated client benchmark in `43fb87ab` measured 5.8 CPU seconds in 30 idle seconds. |
| Where | `felan-tui-screen` |
| Symptom | The Rust client used CPU while the user and daemon sent nothing. |
| Cause | `async-io`'s `poll_readable` treated Tokio's cloned waker as another task and woke the client after empty terminal reads. The fix keeps one readiness future until it resolves. |
| Fix | `2163d79f` |
| Held by | nothing. The 30-second idle client benchmark measures CPU without asserting a budget. |

### R-057 The TUI redrew once per streamed frame

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The 20,000-delta workload in the client benchmark (`43fb87ab`). |
| Where | `felan-tui-screen` |
| Symptom | A fast reply on the Rust daemon drove about 721 KB of terminal writes rather than the original's 123 KB in that run. |
| Cause | Ordinary render requests were not merged. The screen now draws these at most every 16 ms, and input and forced renders can still draw at once. |
| Fix | `2163d79f` |
| Held by | `driver_merges_pending_frames_and_input_can_preempt_the_timer`. |

### R-058 Codex dispatch flushed the session projection too soon

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The Linux and delayed-response session comparisons in `7bdd90eb`. |
| Where | `felan-daemon` |
| Symptom | With a delayed Codex reply, clients got `branch.updated` before system and user message completions, where the original sent the completions first. A fast run masked the order difference. |
| Cause | Rust flushed on dispatch of the provider request. The original publishes at assistant start or at the normal projection flush. |
| Fix | `7bdd90eb` |
| Held by | The gated Codex cases on `k7`, including `codex-websocket-tool`. |

### R-059 The plain Markdown lexer missed a tab-indented code block

| Field | Record |
| --- | --- |
| Found | 2026-12-04. A new token recording for the Mermaid work, `6c8a17c7`. |
| Where | `felan-tui-markdown` |
| Symptom | A code block indented by a tab was not returned as a block to consumers of the plain lexer. The renderer expands tabs first and was unaffected. |
| Cause | The plain lexer did not treat the tab as code-block indentation. |
| Fix | `6c8a17c7` |
| Held by | `recorded_tokens_match_the_markdown_lexer`. |

### R-060 The TUI never enabled hyperlinks in Markdown views

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The terminal capability audit in `a946b378`. Prior recordings and tmux did not enable hyperlinks. |
| Where | `felan-tui` |
| Symptom | A terminal supporting OSC 8 showed the URL in parentheses instead of displaying the link text as a hyperlink. |
| Cause | The application did not pass detected capabilities into the mounted Markdown views. The views now read the terminal handle at render time. |
| Fix | `a946b378` |
| Held by | `markdown_link_recordings_match` and `terminal_startup_capabilities_match_pi`. |

### R-061 The Prewalk review showed up as a generic form

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The terminal mount inventory in `a946b378` and `d595bcb0`. |
| Where | `felan-tui` |
| Symptom | The Prewalk entry and review looked like a generic form instead of the original's selection and plan review views. |
| Cause | The application did not route those forms to their dedicated presenters. |
| Fix | `d595bcb0` |
| Held by | The approve, feedback and cancel `prewalk-review` tmux scenarios. |

### R-062 Tool result images were not drawn

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The terminal mount inventory in `a946b378` and `d595bcb0`. |
| Where | `felan-tui` |
| Symptom | A PNG from a tool result did not appear in the session, agent or memory transcript even when images were enabled and the terminal supported them. |
| Cause | The application did not give those transcripts an image context. The fix supplies one when the preference and terminal permit it. |
| Fix | `d595bcb0` |
| Held by | nothing for end-to-end rendering. The unit recordings check image width, not image delivery to a terminal. |

### R-063 The remote login command was listed but did nothing

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The terminal mount inventory in `d595bcb0`. |
| Where | `felan-tui` |
| Symptom | A user could find `/remote login` in the command list but could not pair from it. |
| Cause | The command had no application handler. The fix calls the daemon's pairing path and routes status to the full dialog. |
| Fix | `d595bcb0` |
| Held by | `original_remote_text` checks command handling and text. No end-to-end pairing check was recorded for tmux. |

### R-064 An edited keybinding did not apply at once

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The preferences audit in `d595bcb0`. |
| Where | `felan-tui` |
| Symptom | After changing a keybinding in settings, the user could still get the old action. |
| Cause | The running screen did not refresh its active bindings when a setting changed. |
| Fix | `d595bcb0` |
| Held by | nothing specific to applying a live edit was confirmed. |

### R-065 Saving settings dropped launch display overrides

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The preferences audit in `d595bcb0`. |
| Where | `felan-tui` |
| Symptom | A display override supplied when starting the TUI could stop applying after a settings save. |
| Cause | The save path did not reapply the display options inherited from launch. |
| Fix | `d595bcb0` |
| Held by | nothing. |

### R-066 An invalid ask-user shortcut was accepted

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The preferences audit in `d595bcb0`. |
| Where | `felan-tui` |
| Symptom | The settings editor could accept an invalid ask-user shortcut instead of rejecting it. |
| Cause | The ask-user edit went through without validating the shortcut. |
| Fix | `d595bcb0` |
| Held by | nothing specific to the settings rejection was confirmed. |

### R-067 The daemon ignored the agent directory's environment file

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The environment and settings audit in `84094add`. |
| Where | `felan-daemon-bin` |
| Symptom | A daemon did not see provider keys or settings kept in the agent directory's `.env`, even though the original loads it at startup. |
| Cause | The binary used only its inherited process environment. The fix merges Node-compatible file settings before starting the runtime. |
| Fix | `84094add` |
| Held by | `agent-environment` on `m1` and `k4`, and `matches_node_parse_env`. |

### R-068 The daemon did not apply the configured HTTP proxy

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The environment and settings audit in `84094add`, with the remote connector gap verified in `0e625717`. |
| Where | `felan-daemon` |
| Symptom | Setting `httpProxy` did not route model traffic or remote pairing and platform traffic through it. |
| Cause | There was no reader for the setting in the daemon's clients. The remote connector owned a separate client and got the setting in the follow-up. |
| Fix | `84094add`, `0e625717` |
| Held by | `http-proxy` on `m1` and `k4`, and `remote-proxy` on `k18`. |

### R-069 The Codex WebSocket connect timeout setting did nothing

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The environment and settings audit in `84094add`. |
| Where | `felan-daemon` |
| Symptom | A stalled WebSocket upgrade did not use the configured wait before fallback to SSE. |
| Cause | The adapter had the timeout field, but the host did not pass `websocketConnectTimeoutMs` to it. |
| Fix | `84094add` |
| Held by | `codex-websocket-connect-timeout` on `k7`. |

### R-070 The HTTP idle limit timed the whole request

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The environment and settings audit in `84094add`. |
| Where | `felan-daemon` |
| Symptom | The setting did not limit silence between chunks on a long streamed response as the original does. |
| Cause | `httpIdleTimeoutMs` timed the request, not the idle time between body chunks. |
| Fix | `84094add` |
| Held by | `http-idle-between-chunks` on `m1` and `k4`, and `idle_timeout_applies_after_the_first_stream_chunk`. |

### R-071 Listed screen shortcuts were ignored

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `2c8ef860` and a failing run with the previous binary. |
| Where | `felan-tui` |
| Symptom | The thinking and model cycles and the model picker did not react. The binds for new, tree, fork and resume also had no effect when configured. |
| Cause | The application listed the screen bindings without dispatching their commands. |
| Fix | `2c8ef860` |
| Held by | `shortcuts` in tmux exercises Shift+Tab, Ctrl+L and Ctrl+P. No end-to-end check was recorded for custom bindings to new, tree, fork or resume. |

### R-072 Anthropic selected federation then rejected it

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The credential and provider survey with loopback federation cases in `dcbcb399`. |
| Where | `felan-models-anthropic` |
| Symptom | A configured federated identity could make a model appear available, but the adapter would not use it to send a request. |
| Cause | The catalog recognized the configuration without a corresponding adapter credential exchange. The adapter now resolves it through `felan-auth` when no other credential is present. |
| Fix | `dcbcb399` |
| Held by | `pi_federation` loads the recorded federation cases. |

### R-073 DiscreteStack models ignored overlays

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The provider survey in `dcbcb399` and the daemon follow-up in `76506b84`. |
| Where | `felan-ext-discretestack` |
| Symptom | A configured provider setting or model override did not change the native DiscreteStack list. |
| Cause | The original applies the `models.json` overlays to native models before model overrides. Rust returned the native list unchanged until the library and daemon both applied the overlays. |
| Fix | `dcbcb399`, `76506b84` |
| Held by | `discretestack-overlay` on `k20`. The case checks the list. It sends no prompt. |

### R-074 An MCP connection lost server stream messages or interrupted results

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The original client comparison with five recorded Streamable HTTP cases in `e851e906`. |
| Where | `felan-ext-mcp` |
| Symptom | A registered server could send a tool result or ping over its GET stream that the Rust connection did not receive. An interrupted response stream was not resumed. |
| Cause | The transport handled the immediate response but did not open the server stream or reconnect with the last event ID and retry interval. |
| Fix | `e851e906` |
| Held by | `streamable_delivers_get_response_to_pending_call`, `streamable_resumes_interrupted_post` and `streamable_handles_server_messages_and_reconnects`. |

### R-075 Cache warming could be enabled without warming the cache

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The settings audit in `0e625717`. |
| Where | `felan-engine` |
| Symptom | Users could enable `cacheWarming` and see the setting saved, but its eligible requests were not replayed. |
| Cause | The setting was stored without an engine action. The fix schedules the eligible replay and records its usage. |
| Fix | `0e625717` |
| Held by | `cache-warming-idle` on `k18`. |

### R-076 The prompt image resize policy did not apply

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The settings audit in `0e625717`. |
| Where | `felan-engine` |
| Symptom | The port let users set `images.autoResize` without applying the model's attachment limits and omission hints. |
| Cause | The prompt path did not act on the parsed image policy. |
| Fix | `0e625717` |
| Held by | `prompt-image-resize-on` and `prompt-image-resize-off` on `k18`. |

### R-077 The configured subagent limits did not apply

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The settings audit in `0e625717`. |
| Where | `felan-daemon` |
| Symptom | A session could start work outside its configured subagent concurrency or depth limit. |
| Cause | The daemon did not apply the saved `felanSubagents` limits when it bound the root execution tree. |
| Fix | `0e625717` |
| Held by | `subagent-max-depth` on `k18` and `configured subagent concurrency starts the next child only after the running child cancels`. |

### R-078 Legacy Powerline preferences were not applied

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The settings audit in `0e625717`. |
| Where | `felan-daemon` |
| Symptom | Four supported legacy Powerline fields had no effect on the footer or the settings returned to the client. |
| Cause | The daemon did not lift the old fields into the effective configuration with the original's precedence. |
| Fix | `0e625717` |
| Held by | `legacy-powerline` on `k18`. |

### R-079 Configuration readback omitted a session-only Codex priority

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The settings audit in `0e625717`. |
| Where | `felan-daemon` |
| Symptom | `config.get` could omit a session's `codex.priority` if there was no global value. |
| Cause | The readback path did not include that session override when the global key was missing. |
| Fix | `0e625717` |
| Held by | `session-codex-priority` on `k18`. |

### R-080 An unattended deferrable form never reached its configured hold limit

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The settings audit in `0e625717`. |
| Where | `felan-daemon` |
| Symptom | A deferrable interaction could keep its original run blocked despite the configured hold expiry. |
| Cause | The broker did not use `policy.interactionHoldSeconds` to defer an unanswered form. |
| Fix | `0e625717` |
| Held by | `hold policy defers a session form and unblocks its original run`. |

### R-081 Alt+Up cleared the queued messages without restoring them

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3` and an old-binary reproduction. |
| Where | `felan-tui` |
| Symptom | Pressing Alt+Up removed queued steering and follow-up messages but did not put them into the editor. |
| Cause | The client read a field that `queue.clear` does not return. It now restores the messages ahead of the draft and holds submission while it does so. |
| Fix | `e11e85e3` |
| Held by | `v8-dequeue` in tmux. |

### R-082 Escape cancelled without restoring the queue

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3` and an old-binary reproduction. |
| Where | `felan-tui` |
| Symptom | A person pressing Esc to interrupt a run did not get their queued input back in the editor. |
| Cause | The cancel path did not await queue restoration before cancelling. |
| Fix | `e11e85e3` |
| Held by | `v8-interrupt-queue` in tmux. |

### R-083 The follow-up shortcut lost rejected input and did not add it to history

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3` and an old-binary reproduction. |
| Where | `felan-tui` |
| Symptom | A follow-up sent by shortcut was missing from prompt history. When rejected, it was not put back in the editor. |
| Cause | The shortcut path bypassed history and draft recovery. |
| Fix | `e11e85e3` |
| Held by | `v8-follow-up` in tmux. The commit does not claim that it injects a rejection. |

### R-084 A second submission during an in-flight submit disappeared

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3` and an old-binary reproduction. |
| Where | `felan-tui` |
| Symptom | A user could press Enter on a second message and never see it submitted. |
| Cause | The screen did not queue the second submit while the first was pending. |
| Fix | `e11e85e3` |
| Held by | `v8-queued-submit` in tmux. |

### R-085 The thinking toggle announced a tool-output change

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3` and an old-binary reproduction. |
| Where | `felan-tui` |
| Symptom | Toggling the thinking text showed an unrelated tool-output notice. |
| Cause | The thinking shortcut took the path that wrote the tool-output notice. |
| Fix | `e11e85e3` |
| Held by | `v8-thinking-toggle` in tmux. |

### R-086 The terminal title did not track the session name

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3`. |
| Where | `felan-tui` |
| Symptom | The terminal tab did not follow the current session title or fall back to the folder name. |
| Cause | The run loop did not write the title derived from the session or folder on change. |
| Fix | `e11e85e3` |
| Held by | `title_uses_folder_before_attach_and_only_writes_changes`. |

### R-087 Late terminal color replies were ignored

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3`. |
| Where | `felan-tui` |
| Symptom | The client could use fallback terminal colors even after learning the actual colors. |
| Cause | The application did not apply color replies that reached it after the startup deadline. |
| Fix | `e11e85e3` |
| Held by | `applies_colors_that_arrive_after_the_deadline`. |

### R-088 The TUI missed the warning for a different daemon build

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3`. |
| Where | `felan-tui` |
| Symptom | A client connected to another build without the original's restart hint. The incompatible case also lacked the restart confirmation path. |
| Cause | The application did not route the build mismatch and incompatibility notices through the screen's warning and confirmation paths. |
| Fix | `e11e85e3` |
| Held by | `incompatible_connection_warns_about_active_work_in_restart_dialog` checks wording. Incompatible-daemon restart was not proven end to end. |

### R-089 Herdr could report idle while a child still had work

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The screen audit in `e11e85e3`. |
| Where | `felan-tui` |
| Symptom | The terminal pane could appear idle while a descendant execution was queued, running or waiting for the parent to consume its completion. |
| Cause | The pane state did not include those execution states. |
| Fix | `e11e85e3` |
| Held by | `pane_stays_working_until_descendants_finish_and_direct_completions_are_consumed`. Socket delivery was not proven end to end. |

### R-090 The daemon ignored the dynamic thinking setting

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The turn settings audit and five classifier scenarios in `47156f23`. |
| Where | `felan-engine` |
| Symptom | A session without a manually chosen level and with an available classifier did not get the original's automatic per-turn choice. |
| Cause | The setting was parsed, but no per-turn classifier asked for a level before the first chat request. |
| Fix | `47156f23` |
| Held by | `raise`, `lower`, `classifier-failure`, `dynamic-disabled` and `requested-level` on `k19`. |

### R-091 The hostname configuration for Cloudflare chat was not applied

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The remaining daemon items audit and two `k20` recordings in `76506b84`. |
| Where | `felan-daemon` |
| Symptom | Workers AI and AI Gateway chat did not use the configured account and gateway endpoint and authorization the way the original did. |
| Cause | The Rust chat dispatch did not resolve those values and credentials or replace the default authorization headers on the gateway path. |
| Fix | `76506b84` |
| Held by | `cloudflare-workers-ai` and `cloudflare-ai-gateway` on `k20`. |

### R-092 An aborted Anthropic reply carried the wrong text

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The trial with a child session recorded in `47156f23` and the abort-text follow-up in `76506b84`. |
| Where | `felan-engine` |
| Symptom | The aborted message could say `This operation was aborted` instead of `Request aborted`. That finding is separate from the frame order on child close. |
| Cause | Anthropic messages were not passed through the same abort-text adjustment as completions messages. |
| Fix | `76506b84` |
| Held by | nothing. The draft `close-child-question` recording is not in the active catalog. |

### R-093 The DiscreteStack list was in the wrong place

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The `k20` `discretestack-overlay` mismatch in `76506b84`. |
| Where | `felan-daemon` |
| Symptom | DiscreteStack with an overlay came after the host catalog, where the original listed it first in that case. |
| Cause | Rust appended every extension provider after the host list instead of following Pi's built-in, native, configured and extension-only order. |
| Fix | `bfe4f088` |
| Held by | `discretestack-overlay` on `k20`. |

### R-094 A queued prompt lost an image before the selected model could accept it

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The model-switching scenario in `bfe4f088`. |
| Where | `felan-engine` |
| Symptom | The user could queue a prompt and switch to a model that could take its image, but the prompt arrived without the image. |
| Cause | The engine normalized attachments at enqueue time using the first model's limits. It now uses the model picked at delivery. |
| Fix | `bfe4f088` |
| Held by | `queued-image-switch` on `k20`. |

### R-095 Codemode described Bash without its output schema

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The open schema comparison recorded in `19f24190`. |
| Where | `felan-engine` |
| Symptom | The codemode tool description omitted the original's Bash output type. |
| Cause | The built-in Bash definition did not carry `outputSchema`. The fix adds it to the description while leaving the script's returned text unchanged. |
| Fix | `d83df174` |
| Held by | `codemode-nested-bash` on `k15`. |

### R-096 A prompt without hooks was acknowledged before publication of its run

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The TypeScript daemon showed the opposite order in five `k15` runs in `d83df174`. |
| Where | `felan-daemon` |
| Symptom | On the no-hook host, a client got the prompt response before agent start rather than after it. |
| Cause | The acknowledgement did not wait for agent start when no input, before-agent-start or dynamic-thinking hook intervened. The with-hook order is unchanged. |
| Fix | `d83df174` |
| Held by | `codemode-nested-read` on `k15`. |

### R-097 Codemode reported parent progress before starting the nested tool

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The Pi callback order comparison in `9c8adbdb`. |
| Where | `felan-ext-codemode` |
| Symptom | A client could see progress for a nested call before seeing that call start. |
| Cause | The Rust implementation forwarded the update before dispatching the nested tool start. |
| Fix | `9c8adbdb` |
| Held by | `nested_start_precedes_parent_progress`. |

### R-098 A child's status frame preceded the reply to its answered question

| Field | Record |
| --- | --- |
| Found | 2026-12-05. An early `k18/subagent-max-depth` variant exposed it in Linux. The dedicated macOS comparison reproduced it in 20 of 20 Rust runs, `migration/tools/linux-check/RESULTS.md:148,173-179` and `631426a5`. |
| Where | `felan-daemon` |
| Symptom | Answering a live child question could send `executions.changed` to the tree before the reply to `interaction.answer`. The TypeScript daemon replied first. |
| Cause | The broker woke the child and yielded once before queuing the reply. The child could get through its turn and publish during that yield. This path now delivers the answer after queuing the reply. |
| Fix | `631426a5` |
| Held by | `child-question-answer` on `k18`. |

### R-099 A child session's process was stored under the child as its root

| Field | Record |
| --- | --- |
| Found | 2026-12-06. A new test for the eviction rules of main's `b644dff8` started a process in a child session and read the stored row. |
| Where | `felan-daemon` |
| Symptom | A process or stdio transport started by a child session, such as a subagent's MCP server, was recorded with the child's id in the place of the id of the root of its tree. A listing by root did not contain it, a root did not count it as work in its tree, and the store could refuse the launch as a root mismatch. |
| Cause | The process runtime of a session used the session's own id as the root when it built the row. It now carries the root of the tree. |
| Fix | The commit that adds this entry. |
| Held by | `a_childs_stdio_transport_does_not_block_eviction` in `crates/felan-daemon/tests/executions/residency.rs`. |

### R-100 A reply that was only a byte order mark counted as text

| Field | Record |
| --- | --- |
| Found | 2026-12-06. Recording the Completions adapter again at Pi 1.8.0 added cases around empty replies, and one differed in the Rust replay. |
| Where | `felan-models` |
| Symptom | A provider reply that consisted of a byte order mark alone was treated as visible output. The original treats it as empty, because JavaScript's `trim` removes the mark. |
| Cause | The Rust check for visible text used a trim that keeps U+FEFF. |
| Fix | `b304c9f1` |
| Held by | The recorded cases of `crates/felan-models`, named in `crates/felan-models/recording-changes.md`. |

### R-101 The key order of a reasoning signature differed after a key was set to nothing

| Field | Record |
| --- | --- |
| Found | 2026-12-06. Recording the Completions adapter again at Pi 1.8.0 for signature-only reasoning deltas. |
| Where | `felan-models` |
| Symptom | A stored reasoning signature had its keys in another order than the original's when a delta first assigned `undefined` to a key and a later delta gave it a value. The stored message differed byte for byte. |
| Cause | In JavaScript an assignment of `undefined` creates the key and fixes its place. The Rust code skipped the absent value and placed the key at the later write. |
| Fix | `b304c9f1` |
| Held by | The recorded cases of `crates/felan-models`, named in `crates/felan-models/recording-changes.md`. |

### R-102 Selecting a branch without a recorded tool set switched a tool back on

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The new session case `live-history` on host k4, recorded from the merged TypeScript build for main's history paging, differed for the Rust daemon at `server-frames.jsonl:21:35`: a `catalog.updated` frame came before the reply to `session.branch.select`. |
| Where | `felan-engine` |
| Symptom | After a client selected a branch that has no recorded set of active tools, the Rust daemon activated `apply_patch` again and published an extra `catalog.updated`. The original keeps the tools that are active. A session that had that tool switched off got it back by navigating the tree. |
| Cause | Tree navigation restored the default tool set where the branch records none. Pi keeps the current set in that case. |
| Fix | The commit that adds this entry. |
| Held by | `live-history` and `session-tree-destination` on hosts m1 and k4, and `tree_hooks_observe_the_resolved_destination` in `crates/felan-engine`. |

### R-103 A worker session on a Claude Code model failed before its first request

| Field | Record |
| --- | --- |
| Found | 2026-12-06. Wiring Antigravity's worker hooks for main's `109abfbe` showed that the original gives worker sessions two worker extensions and the Rust binary had none for Claude Code. A source review (`migration/research/claude-code-worker-hooks.md`) and then a run with the managed SDK fixture confirmed it. The gap is older than the merge of main. |
| Where | `felan-daemon-bin` |
| Symptom | A memory dream that ran on a Claude Code model in a session's worker failed with `prompt-capture: no capture for this 9828-char system prompt, and it embeds none of the 2 known.` The original completes the same run. Memory dreaming is the one feature that starts such a worker. |
| Cause | A worker reaches the parent's Claude Code provider through the parent's registry, and the provider needs the worker's instructions, which the worker hooks capture. The crate had the hooks, and the binary did not attach them. They are attached now, before Antigravity's, with the runtime that activated the provider. |
| Fix | The commit that adds this entry. |
| Held by | The cases `activated` and `unactivated` under `migration/session-cases/scenarios-packaged/claude-code-worker`, recorded from the merged TypeScript build with a fake SDK. |

### R-104 A restart from the Rust client could stop the daemon and not start the replacement

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The final verification after the sync with main: the terminal client's relaunch case failed once on the TypeScript daemon. In a loop the release client of `e924dfd6` failed 3 of 10 runs there, partly beside a build. It passed on the Rust daemon, and the TypeScript client passed 6 of 6. |
| Where | `felan-client` |
| Symptom | After a restart from the command line or the terminal client, the old daemon held the run, drained and exited, and the client reported `A daemon-owned path was replaced or removed. Stop this instance before recovery.` No replacement daemon was started, so the held run did not continue until a client started a daemon again. |
| Cause | While it waits for the old daemon to stop, the client connects to the socket and then checks the paths it has pinned. The daemon can remove its socket between the connect and that check. The client read the missing socket as lost ownership and gave up. A trace shows the socket gone 3 ms and the daemon gone 29 ms after the daemon released ownership, with no `stopped` reply in between. The wait now treats a socket that is gone as a stopped daemon when the pinned directories are intact, and requires the endpoint to be gone or to refuse even after a `stopped` reply. By reading the code, the original's wait has the same window after `stopped`; it did not fail in six runs. |
| Fix | The commit that adds this entry. |
| Held by | Three tests in `crates/felan-client/src/control.rs`, module `stop`: a listener that is still alive after `stopped`, a socket removed during the probe, and a replaced runtime directory, which must still fail. The case `relaunch` passed 30 of 30 on the TypeScript daemon under load. |

### R-105 `@` in the editor never listed a file

| Field | Record |
| --- | --- |
| Found | 2026-12-09. The user, in the trial installation: typing `@` and a name in the editor showed no suggestions. |
| Where | `felan-tui`, `felan-tui-editor` |
| Symptom | The fuzzy file search behind `@` returned nothing for every query, on every machine. Direct paths such as `./src/` and slash commands completed as before. |
| Cause | The original asks Pi's tools manager for the path of `fd` and gives it to the completion provider. The Rust client built the provider with no path (`crates/felan-tui/src/screen.rs`), and the provider answers an `@` search with nothing when it has none. No comparison showed it: no tmux scenario types `@`, and the recorded editor cases give the provider a stand-in for `fd`. |
| Fix | The commit that adds this entry. The client does not look for `fd`. The provider asks for a file search, and `RealAutocompleteIo` answers it by walking the tree with the `ignore` crate, the library `fd` is built on (ADR-042, I-032). |
| Held by | `crates/felan-tui-editor/tests/file_search.rs`: the listing with ignore files, hidden files, symbolic links, the pattern's case rule, the limit of 100 and cancellation. Its test `lists_what_fd_lists` compares nine searches with a real `fd` and runs only with `FELAN_TEST_FD` set. No tmux scenario types `@`. |

### R-106 The copy key of /tree always answered that the clipboard is unavailable

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Audit A5 (`migration/research/tui-untested-surface.md`), by reading the composition root after the user met R-105. |
| Where | `felan-tui` |
| Symptom | In `/tree`, the copy key (Ctrl+X) reported `Clipboard unavailable.` on every machine and copied nothing. |
| Cause | `crates/felan-tui/src/commands.rs` built the tree navigator with a copy callback that always reported failure. The original passes the clipboard helper of Pi. The component's tests supply a stand-in clipboard, and no tmux scenario pressed the key. |
| Fix | `725096fb`. Pi's helper is ported as `crates/felan-tui/src/clipboard.rs` and wired. The original tries a native pasteboard module before the command; the port starts with the command (I-028). |
| Held by | `clipboard_matches_recorded_pi_commands_and_osc52` (21 cases recorded from the original) and the tmux scenario `v12a-tree-copy`, which runs only with the fixture its file describes. |

### R-107 Label times in /tree never appeared

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Audit A5, by reading the composition root. |
| Where | `felan-tui` |
| Symptom | Shift+T in `/tree` toggled the flag and no label showed its time. |
| Cause | `crates/felan-tui/src/commands.rs` passed a date conversion that always returned nothing. The component's tests supply dates. |
| Fix | `725096fb`. The conversion uses the system time zone. |
| Held by | `label_dates_match_javascript_across_dst_and_date_boundaries` (six cases recorded from the original) and the tmux scenario `v12a-tree-label-time`. |

### R-108 /tasks, /processes and /savings lost their place when the panel was drawn again

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Audit A5, by reading the composition root. |
| Where | `felan-tui` |
| Symptom | After a refresh the selection of `/tasks` and `/processes` jumped to the first row, also after returning from a process's output. `/savings` returned to its first tab and default period after a refresh. |
| Cause | `crates/felan-tui/src/panels.rs` mounted the panels with default navigation and with no saved state. The original saves the state per presentation id and restores it on the next mount. The panels could restore a state; nothing kept one. The existing scenarios opened the panels and did not move in them. |
| Fix | `1b8cc200`. `/fusion-models` has the same defect and is left as it is: the user deferred fusion on 2026-12-09. |
| Held by | The tmux scenarios `v12b-task-navigation`, `v12b-process-navigation` and `v12b-savings-navigation`, and nine recordings of the original's panels under `crates/felan-tui-panels/tests/navigation`. |

### R-109 A message given at launch was not in editor history when startup deferred

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Audit A5, by reading the composition root. |
| Where | `felan-tui` |
| Symptom | Started with a message while no model was available, the client showed the message as a draft and the notice "Your input is retained in the editor/history". After Ctrl+C, Up recalled nothing. |
| Cause | `crates/felan-tui/src/run.rs` set the draft and did not add the draft and the message to the editor's history, as `apps/felan/src/tui/run.ts` does. No scenario started a client without a model, because the catalog runner waits for an attachment. |
| Fix | `afd9424e` |
| Held by | The case `v12c-launch-history` of the runner `migration/tools/tui-compare/scenarios/logs/run.mjs`, which the `extra` stage of the verification runs on both daemons. |

### R-110 The terminal client wrote no client log

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Audit A5, by reading the composition root. |
| Where | `felan-tui` |
| Symptom | The Rust terminal client left no `client.jsonl` in its log directory. An attach, a failed connection or a restart of the daemon could not be read back afterwards. |
| Cause | The diagnostic stream and its writer existed in `felan-client`, and neither `crates/felan-cli/src/tui.rs` nor `crates/felan-tui/src/run.rs` connected them, as `apps/felan/src/client-application.ts` does. The writer's test builds the writer directly. |
| Fix | `afd9424e` |
| Held by | The cases `client-log` and `client-log-unwritable` of the same runner: the records after a clean exit, their order, and the modes of the file and the directory. |

### R-111 PI_TUI_WRITE_LOG was not read

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Audit A5, by reading the composition root. |
| Where | `felan-tui-screen` |
| Symptom | With `PI_TUI_WRITE_LOG` set, the original appends what it writes to the terminal to that file or into that directory. The Rust client drew the screens and wrote no file. |
| Cause | The variable was not ported with the terminal driver. |
| Fix | `afd9424e`, and `e4485e8c` for the file name in a directory, which the port first took from `/bin/date`. |
| Held by | `write_log_matches_original` in `crates/felan-tui-screen/src/terminal/unix.rs`, against 23 bytes recorded from pi-tui. |

### R-112 A production target dropped the row of a session whose store root is gone

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check (`migration/tools/store-copy`) on a copy of the user's store: after a start and a stop the original had 2,590 session rows and the Rust daemon 2,589. |
| Where | `felan-daemon` |
| Symptom | The user's `daemon-store-roots.json` names a root outside the agent directory that no longer exists, and one session has its file there. The Rust daemon deleted that session's row from the control database at start. The original keeps it. |
| Cause | `allowed` in `crates/felan-daemon/src/ownership.rs` accepted a remembered root only inside the target's directory. That is the original's rule for an isolated target. For a production target the original accepts any root outside the runtime and the coordinator. The production target exists in the port only since `0dd4ba43`, behind a build feature, so no shipped build had the defect. |
| Fix | `ce162b5f` |
| Held by | The cases `production-known` and `production-unknown` of `migration/session-cases/store-reopen`, and the test `production_loads_a_missing_known_root_outside_the_agent_directory`, which runs with the feature `production-target`. |

### R-113 Reopening a closed session wrote the store once

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check, first on its synthetic store: the four closed sessions had a revision one lower in the Rust daemon. |
| Where | `felan-daemon` |
| Symptom | A client that lists sessions saw one change where the original sends two, and the session's revision was one lower afterwards. A reopening that failed was never visible, where the original shows the session open and then closed again. |
| Cause | `restore_from` in `crates/felan-daemon/src/session_lifecycle.rs` wrote `open` and `warm` in one update after the load. The original writes `open` before the load and `warm` after it (`apps/daemon/src/daemon/registry.ts` near line 609). |
| Fix | `ce162b5f` |
| Held by | The cases `reopen` and `reopen-failed-no-preview` of `migration/session-cases/store-reopen`. |

### R-114 The codemode tool was ninth in the tool catalog

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check on a copy of the user's store: every one of 150 sessions listed the same 31 tools in both daemons in another order. |
| Where | `felan-daemon` |
| Symptom | With codemode on in the packaged host the Rust daemon listed `codemode` after `ls`, the original last. In a provider request it was 25th of 30, so the prompt cache prefix differed from the original's. |
| Cause | The session's own extension was loaded before the configured extensions. The original loads it after them (`packages/agent-core/src/session.ts`). The scenarios of host `k15` have few extensions and did not show it. |
| Fix | `b713bbe5` |
| Held by | The cases `packaged-codemode-on` and `packaged-codemode-only` of `migration/session-cases/k33`. |

### R-115 The output of a process of an earlier daemon was not found

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check on a copy of the user's store: for two roots `processes.read` answered `not_found` for resources that `processes.list` names. |
| Where | `felan-daemon` |
| Symptom | After a restart the process panel listed a finished background job of a child session and could not show its output. |
| Cause | `detached_info` in `crates/felan-daemon/src/processes.rs` looked for the runtime of the session that started the job. A child session is not loaded after a restart. The log is in the root's storage, and the original reads it through the root. |
| Fix | `63077f52` |
| Held by | The case `restored-processes` of `migration/session-cases/restored-reads`. It still fails on the Rust daemon for another reason: a job that is still running is `interrupted` there (unit K36b). |

### R-116 The Powerline view of a restored session came after the attach reply

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check on a copy of the user's store: in 149 of 150 sessions the notifications after the attachment differed. |
| Where | `felan-ext-powerline`, `felan-daemon` |
| Symptom | A client that attached to a stored session got a snapshot without the Powerline view and the view as the first notification after it. The original has the view in the snapshot. The eight status values were the same. |
| Cause | The extension published its first view from its worker task, after activation had returned. The original publishes it while the session starts. The size of the transcript does not matter: a restored child of five entries shows it. No recorded scenario attached to a session that an earlier daemon had left, with Powerline on. |
| Fix | `07638c6d` |
| Held by | The cases `restored-child` and `restored-root` of `migration/session-cases/restored-powerline`, and the two shutdown tests of `crates/felan-ext-powerline/tests/parity.rs`, which a first version of the fix broke. |

### R-117 A child run on hold when the daemon died never settled

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check: the two sessions that were active when the copy was taken ended with other entries in the two daemons. The unit's first recorded crash case then timed out on the Rust daemon. |
| Where | `felan-daemon` |
| Symptom | After a crash and a restart a subagent that had been held mid-run was resumed, and its parent never received its result. |
| Cause | `run_hold.rs` resumed a held child through the settlement of a root run, which left the child's execution row unfinished. The original resumes it as an execution (`apps/daemon/src/daemon/executions.ts`). |
| Fix | `a417aced` |
| Held by | The test `restoring_parent_starts_the_owed_completion_without_a_prompt` and the case `held-work-resumes` of `migration/session-cases/k37`, as far as the notices and the child's result go. The case still fails on the root's revision (unit K37b). |

### R-118 Completion delivery was bound after a restored session was activated

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The case `held-work-resumes`: the Rust daemon delivered the notice of a background process before the notice of a finished child. |
| Where | `felan-daemon` |
| Symptom | After a restart the notices a root receives came in another order than in the original, and the turn they start saw them in that order. |
| Cause | `session_lifecycle.rs` activated the engine before it bound execution events, so the background process extension could start its recovery turn first. The original binds delivery before activation (`apps/felan/src/providers/execution-services.ts`). |
| Fix | `07638c6d` |
| Held by | The case `held-work-resumes` of `migration/session-cases/k37`, in the order of its notices. |

### R-119 A job still running after a restart was shown as interrupted

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The case `restored-processes`, recorded for R-115. |
| Where | `felan-daemon` |
| Symptom | A background job that outlived its daemon was `interrupted` and not controllable in the process panel of the new daemon. In the original it is `running` and can be stopped. |
| Cause | A restored root did not look for the detached processes of its tree again. The original does before it refreshes the projection (`apps/daemon/src/daemon/registry.ts` near line 1491). |
| Fix | `07638c6d` |
| Held by | The case `restored-processes` of `migration/session-cases/restored-reads`, which now matches on both daemons. |

### R-120 A stored allow-list of tools was not applied to a restored session

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check on a copy of the user's store: 157 child sessions restricted to five file tools had 28 active tools in the Rust daemon's attachment snapshot. |
| Where | `felan-daemon` |
| Symptom | A session whose stored profile allows `read`, `ls`, `grep`, `edit`, `write` and a memory tool came back from a restart with the shell, subagents, the browser and the web tools. A safety matter: the restriction that the session was created with was gone. |
| Cause | `session_lifecycle.rs` passed `profile.allowedTools` on and nothing installed it. The original restricts the active tools when it reopens a session (`apps/daemon/src/daemon/session-lifecycle.ts` near line 218). No recorded scenario restored a session with a stored allow-list. |
| Fix | `9a9ff208` |
| Held by | The cases `allowed-openai` and `allowed-edit-write` of `migration/session-cases/k40`, in the catalog and in the tools of a provider request. |

### R-121 A restored session started with the last tool set of its transcript

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check: 170 child sessions had nine active tools in the Rust daemon where the original has 28. |
| Where | `felan-engine` |
| Symptom | A subagent session that was reopened after it had finished had almost no tools: only those that extensions activate at start. |
| Cause | `AgentSession` took its starting tools from the transcript's last recorded set. An execution clears its tools for its last turn. The original does not replay the transcript's tools at start (`packages/agent-core/src/session.ts` near line 226). |
| Fix | `9a9ff208` |
| Held by | The cases `reviewer-finished-after-tool` and `general-finished-after-tool` of `migration/session-cases/k40`. |

### R-122 The three recorded cases of a crash and of a failed reopening

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The cases that the units K32 and K37 recorded from the original and left failing. |
| Where | `felan-daemon` |
| Symptom | After a crash the root's revision advanced by 31 where the original's advances by 35. With the provider unreachable after the restart a held child never resumed. After a failed reopening the listing had no preview of the session. |
| Cause | A background completion was not observed as queued input, so two queue updates and a run update were left out. Cleanup of held runs stopped at the first conflict. The listing read the transcript again instead of keeping the preview it had. |
| Fix | `eb8881f0` |
| Held by | `held-work-resumes` and `held-work-provider-unreachable` of `migration/session-cases/k37`, `reopen-failed` of `migration/session-cases/store-reopen`. |

### R-123 The tree left with "Daemon is not connected" after a label was saved

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The gate of another unit: the tmux scenario `v13-session-tree-views` failed, and then three times in eight on the commit before it. |
| Where | `felan-tui` |
| Symptom | After a label was saved in `/tree` the Rust terminal client showed `Rejected: Daemon is not connected` and the tree was gone. |
| Cause | Saving a label makes the daemon close the attached connections after its reply, in both daemons. `commands.rs` read the tree again at once and returned the error of the closed connection. The scenario had passed every gate since `4a409cc4`, each of which ran it once. |
| Fix | `b4eba289` |
| Held by | The test `label_refresh_waits_for_reattach_without_resending`, and the scenario, which a gate now runs eight times. |

### R-124 The memory scheduler found no session when the daemon started

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K42, while looking for why three memory runs of the user's copy had a session row in the original only. |
| Where | `felan-daemon-bin`, cause in the host reader of `felan-daemon` |
| Symptom | After a start the Rust memory scheduler recovered no checkpoint of an existing project until a client attached to a session of it. |
| Cause | The scheduler lists sessions through the host's maintenance reader with the scope of a project. The Rust reader compared each session's directory with an empty project path and returned none. The original answers every scope of that reader as visible (`createHostSessionsHistory`, `apps/daemon/src/daemon/session-services.ts` near line 79). |
| Fix | `2a68b960`, as a wrapper in the memory provider. Unit K42b moves it into the host reader. |
| Held by | The case `host-startup` of `migration/session-cases/k42`. |

### R-125 Completions that were owed when the daemon stopped were not delivered to a child that is a parent

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check on a copy of the user's store: after a start the original had resumed a child with two running children of its own, and the Rust daemon left it interrupted with `completionPending` set on both grandchildren. |
| Where | `felan-daemon` |
| Symptom | A subagent that had subagents of its own never heard that the restart had cancelled them, and did not continue. |
| Cause | `executions.rs` did not deliver a completion of an execution whose outcome was `cancelled` unless the run had been aborted by a client. An execution that the host's shutdown cancelled has that outcome too, and the original delivers it. |
| Fix | `3ae09e15` |
| Held by | The cases `interrupted-tree` and `interrupted-tree-unreachable` of `migration/session-cases/k45`. |

### R-126 A restored child got the instructions of its execution at every reopening

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K45, in the provider requests of its recorded cases. |
| Where | `felan-daemon` |
| Symptom | A child session that a client attached to after a restart sent the system instructions of its finished execution with the next request. |
| Cause | `session_lifecycle.rs` added `request.appendSystemPrompt` whenever a stored session had an execution. The original adds it only when the execution itself continues: a retained execution that is steered, or a held one that resumes. |
| Fix | `3ae09e15` |
| Held by | The provider requests in the cases of `migration/session-cases/k45`. |

### R-127 `executions.changed` for a turn of a session without an execution

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check: a child that both daemons resumed after a restart got `executions.changed` twice from the Rust daemon and never from the original. |
| Where | `felan-daemon` |
| Symptom | A client was told that the executions had changed when a turn ended in a session that is no execution. |
| Cause | `executions.rs` published the notification after every settled turn. The original publishes it for the turn of an execution. |
| Fix | `3ae09e15` |
| Held by | The notification order in the cases of `migration/session-cases/k45`. |

### R-128 The background jobs extension waited for the write of a finish notice in two hooks

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K45: its two tree cases failed on the order of two notifications. |
| Where | `felan-ext-background-bash` |
| Symptom | The Rust daemon published the `process.updated` that clears a job's notice before `run.updated` reported the run idle. The original publishes it after. |
| Cause | The hooks for the start of a message and the end of a run awaited the write. The original starts it there and tracks it (`packages/ext-background-bash/src/index.ts` near line 581). |
| Fix | `cbff9238` |
| Held by | The two tree cases of `migration/session-cases/k45`, and the test `notice_hooks_start_writes_and_shutdown_drains_them`. |

### R-129 The daemon was killed for memory when a client opened many sessions quickly

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check on a copy of the user's store: the kernel killed the Rust daemon at session 141 of 3,167, and at session 160 after two changes that made a session smaller. The original read all of them. |
| Where | `felan-daemon` |
| Symptom | Resident memory grew by about 18 MiB for each session opened, to 3.3 GiB within two minutes. |
| Cause | A session without a client stays loaded for 60 s, as in the original. The Rust daemon opens 1.6 sessions a second where the original opens one in 0.4 s to several seconds, so about 100 were loaded at once. The first two attempts (`beca04b6`, `89133186`) measured small synthetic sessions and addressed the size of one session. |
| Fix | `ef4c21f9`: at most eight sessions stay loaded without a client (ADR-043, I-037). Peak on 400 synthetic sessions of the real size: 1,603 to 321 MiB on macOS, 2,612 to 246 MiB on Linux. On the copy, without a pause: all 3,167 sessions, peak 1,681 MiB, where the original peaked at 3,276 MiB. |
| Held by | The test `more_than_eight_detached_sessions_evict_the_longest_detached_at_once`, and the sweep of `migration/tools/perf-compare/memory`, which is run on request. |

### R-130 With codemode on, a starting session published one catalog update fewer

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check on a copy of the user's store: the snapshot revision of every one of 3,072 sessions was one lower in the Rust daemon, and the snapshots were equal otherwise. The synthetic store, with default settings, did not show it. |
| Where | `felan-daemon` |
| Symptom | A client that compares revisions saw the Rust daemon one update behind the original at every attachment. Of 38,943 compared views about 12,000 differed in that number and nowhere else. |
| Cause | Activating codemode changes the active tools while the session starts. The original publishes the catalog before that change and again after it (`apps/felan/src/providers/codemode.ts` near line 11, `projection.ts` near line 273). The Rust daemon published the final catalog only. The user's settings have `codemode.mode: "on"`. |
| Fix | `9e73d9b9` |
| Held by | The cases `codemode-root`, `codemode-child` and `codemode-legacy` of `migration/session-cases/k44`. |

### R-131 The snapshot of a legacy session file held all eight Powerline statuses

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check: for about 550 session files without a row the Rust daemon's snapshot had eight status items and a revision six higher, and the original's had one item. |
| Where | `felan-daemon` |
| Symptom | The first screen of a legacy session got the whole footer in the snapshot where the original sends seven of its values as notifications after it. |
| Cause | Since K34 the statuses of a restored session pass before the snapshot, which is right for a stored session. For a session file without a row the original holds the statuses of the Powerline view back (`packages/ext-powerline/src/generic.ts` near line 93). |
| Fix | `9e73d9b9` |
| Held by | The cases `default-legacy` and `codemode-legacy` of `migration/session-cases/k44`. |

### R-132 A startup notice stood before the Powerline view

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check: 378 snapshots of roots and legacy files had a warning notice and the Powerline view in the other order. |
| Where | `felan-daemon` |
| Symptom | The presentation items of a snapshot were in another order than the original's. |
| Cause | In the original a notice that an extension raises right after its status is queued behind that status, so the next view is published first (`ui-vocabulary.ts` near line 100). The Rust daemon published in the order of the calls. |
| Fix | `9e73d9b9` |
| Held by | The cases `warning-root` and `warning-legacy` of `migration/session-cases/k44`. The original did not reproduce its own order in two recordings of `warning-legacy` until the memory extension had finished its recovery, so the recorder waits for that. |

### R-133 The session of a memory run had no row in the control store

| Field | Record |
| --- | --- |
| Found | 2026-12-10. The store check: after the sweep of the user's copy the original had three session rows more, closed children with a title and six allowed tools. |
| Where | `felan-daemon` |
| Symptom | A memory run did not appear in `sessions.list` or among the children of its root, and nothing in the control store named its session file. |
| Cause | `workers.rs` built the engine of a worker without a registry entry. The original opens a worker that a session starts through the registry, as a child without an execution, and closes it through the registry (`worker.ts` near line 43, `registry.ts` near line 442). |
| Fix | `65d1eca4` |
| Held by | The cases `provider-reachable` of `migration/session-cases/k42` and the four cases of its `lifecycle.mjs`. `provider-unreachable` still fails on the text of a refused connection. |

### R-134 A refused connection was reported in the HTTP library's words

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The recorded case `provider-unreachable` of `migration/session-cases/k42`. |
| Where | `felan-models-responses` |
| Symptom | With no provider reachable a session recorded `fetch failed: error sending request` where the original records `fetch failed: connect ECONNREFUSED 127.0.0.1:<port>`. The text is shown to the user and stored in the transcript. |
| Cause | The adapter formatted the outer error of the HTTP library and did not look at its cause. The original appends the cause of Node's fetch. |
| Fix | `719ea2d9`. A refused connection to a literal address, a reset before the headers and a header timeout have the original's text, for the three adapters. A DNS failure and a TCP connect timeout keep the library's words. |
| Held by | Nine expected values recorded from Pi 1.8.0 (`crates/felan-models-responses/tests/connection-errors.json`), and the case `provider-unreachable`. |

### R-135 Memory recovery reported pending work before it scheduled it

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The recorded cases `provider-reachable` and `provider-unreachable` of `migration/session-cases/k42`. |
| Where | `felan-ext-memory` |
| Symptom | One notification `Memory: 5 pending` more than the original at the start of a daemon that has memory work to recover. |
| Cause | Recovery published its status and then scheduled the pending work. The original schedules first (`packages/ext-memory/src/local/coordinator.ts`), and work that is already due starts without a timer. |
| Fix | `719ea2d9` |
| Held by | The seven cases of `migration/session-cases/k42`, which all match on both daemons. |

### R-136 A crashed session that the limit on loaded sessions evicted kept `interrupted` through a drain

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The synthetic store of the store check, with two shapes more: after a sweep and a stop two roots ended with run `idle` in the original and `interrupted` in the Rust daemon. |
| Where | `felan-daemon` |
| Symptom | The stored run state of a session differed after a stop that followed its detach within a minute. |
| Cause | The original settles the interrupted run of every session that is loaded at a drain. Since ADR-043 the Rust daemon evicts the session detached longest ago when more than eight are loaded without a client, so its drain no longer visited these sessions. |
| Fix | `f75047cd`. The eviction by the limit keeps `interrupted`, as the eviction after 60 s does. The registry remembers the sessions the limit evicted, and the end of a drain settles their stored rows if less than 60 s passed since the detach. A first fix settled the run at the eviction; it was rejected, because a client that attached again would then have seen `idle` where the original shows `interrupted`. |
| Held by | Four cases of `migration/session-cases/k45` (`restored-interrupted-*`) and the test `drain_settles_only_unexpired_early_evictions_that_stay_evicted`. Not equal: the original looks for expired sessions every 15 s, so a drain between the 60 s and that pass can differ. |

### R-137 A daemon whose runtime directory was removed in more than one step never stopped

| Field | Record |
| --- | --- |
| Found | 2026-12-11. One failure of the test `remove_fixture_and_coordinator_idle` in a gate under a load of 15, and two more in a unit's runs. |
| Where | `felan-daemon` |
| Symptom | An isolated daemon stayed running for good, fenced and silent, after its directory was deleted. A removal in one go stopped it at once. Reproduced by deleting the files of the directory, waiting 3 s and deleting the directory. |
| Cause | Since `0fd92fa7` (T-015 and C-047, the leaked test daemons) a daemon retires when its runtime directory is gone. `ownership.rs` decided that once, when a pinned file first failed its check, which is within 25 ms. A recursive removal deletes the lock file before the directory. |
| Fix | `62ef9d8a`. After the loss the ownership thread keeps looking for the directory to disappear, and the lifecycle monitor retires the daemon when it does. |
| Held by | The test `remove_runtime_in_two_steps_idle` in `crates/felan-daemon-bin/tests/shutdown.rs`. |

### R-138 The journal of a memory run had identifiers of its own

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K42b, reading the journal beside the worker's session. No recorded case compared the two. |
| Where | `felan-ext-memory`, with the worker interface of `felan-extension` |
| Symptom | A journal entry and the session entry it stands for had different `id` and `parentId`, so nothing could follow one into the other. |
| Cause | The worker interface gave the extension the bodies of the messages, and the journal made new identifiers. The original flushes the entries of the worker's own session. |
| Fix | `5ddad04a` |
| Held by | The case `journal-identity` of `migration/session-cases/k42`, which the build before the fix fails at `$.journal[5].id`. |

### R-139 No savings receipt was written for a finished explore child

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check on a copy of the user's store: the original wrote 29 files `savings/explore-routing/<id>.json` during the sweep, the Rust daemon none. |
| Where | `felan-daemon` |
| Symptom | The savings of explore routing were not recorded, so the savings views undercount. |
| Cause | The tracker exists in `felan-ext-subagents`, but the daemon bound no savings reporter to an extension, so the tracker never registered. |
| Fix | `a76ebfa6`, and `1c77a880` for a child that is attached before its root (R-143). |
| Held by | The cases `explore-receipt` and `explore-receipt-no-rtk` of `migration/session-cases/k46`. |

### R-140 The savings store kept the directory of a writer it had emptied

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check on the copy: the original removed ten directories `savings/v1/writers/<id>` that the Rust daemon kept. |
| Where | `felan-daemon` |
| Symptom | Empty directories accumulate in the savings store. |
| Cause | The compaction after a savings query archived an inactive writer and removed its generations, and stopped there. |
| Fix | `a76ebfa6`. The directory is removed only if it is empty, with a removal that fails otherwise. |
| Held by | The case `writer-compaction` of `migration/session-cases/k46` and the test `removing_writer_directory_keeps_a_new_generation`. |

### R-141 The cache of legacy session summaries was never read or written

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check on the copy: the original rewrote `legacy-session-summaries.json`, the Rust daemon left it. |
| Where | `felan-daemon` |
| Symptom | The listing of legacy session files read every file again at each start, and stale hints stayed in the cache. |
| Cause | The startup hook `warm_legacy` did nothing, and `legacy.rs` had no cache. |
| Fix | `a76ebfa6`. The cache and its warm-up are ported. The warm-up starts after the listener and does not delay readiness: 56.2 ms before and 53.7 ms after with 500 legacy files, two builds alternating, ten runs each. |
| Held by | Nine cases `legacy-cache*` of `migration/session-cases/k46`, one for each reason the original rejects a hint. |

### R-142 A session without a transport setting did not continue on its WebSocket

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K42d saw a memory run fall back from the Codex WebSocket to HTTP in the Rust daemon only; unit K42e found why. |
| Where | `felan-engine` |
| Symptom | After its first turn a worker sent the whole conversation again where the original sends only the new tool result with `previous_response_id`. Against a real provider every later turn would have paid for the whole context again. The recorded provider refused the frame, and the daemon fell back to HTTP with a diagnostic and no notice. |
| Cause | Pi's settings manager gives every session the transport `auto` when the settings name none. The Rust engine passed no transport, and a worker's settings name none, so the adapter opened a socket and did not keep the response for the next request. |
| Fix | `75e6c77a`. The engine applies the default. The unit's first fix put it into the adapter, which would also have changed calls that are not a session's. |
| Held by | The case `journal-identity-websocket` of `migration/session-cases/k42`, and two recorded turns in `crates/felan-models-responses/tests/websocket-worker.json`. |

### R-143 A child that was attached before its root left the root evicted

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K46b, with a case it added to see what its own assumption was worth: `explore-receipt-child-first`. |
| Where | `felan-daemon` |
| Symptom | A client that attached to a child whose root was not loaded got a child bound to services of its own: its savings were written nowhere, and its execution limits and pricing came from the child's settings. A client that attached to the root afterwards was sent 16 notifications where the original sends none, because the original's root was already loaded and had its updates in the snapshot. |
| Cause | The original restores the root when it binds a child's execution services. The Rust daemon looked for a loaded root and went on without one. |
| Fix | `1c77a880`. The root is restored first, under the opening lock of the child's restore. |
| Held by | `explore-receipt-child-first` of `migration/session-cases/k46`, and the three `*-root-after-child` cases of `migration/session-cases/k44`. The root's stored revision after that was one lower than the original's, which is R-145. |

### R-144 A detached memory attachment stayed in the coordinator's list

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit PF5e, counting the entries of every per-session collection in a diagnostic build after a sweep. |
| Where | `felan-ext-memory` |
| Symptom | Each session that was opened and closed left a dead weak reference and an allocation of 432 bytes behind, for as long as the memory state did not change: 1,992 after 2,000 sessions, 0.82 MiB. |
| Cause | The detach removed the attachment from its projects and not from the coordinator's own list, which was only cleaned when the memory state changed. The original deletes it in the detach. |
| Fix | `72ebd815` |
| Held by | nothing but the counts of the diagnostic patch (`migration/tools/perf-compare/memory/retention.patch`): the list is private, and no test can see it without a test-only accessor. |

### R-145 The stored revision of a root with a saved title was one lower

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The case `child-first-listing` of `migration/session-cases/k46`, recorded by unit K46c. |
| Where | `felan-daemon` |
| Symptom | After a root whose control row has no title was restored, the control store held revision 4099 where the original holds 4100. The next daemon starts from that number, so the two then numbered the session's updates differently. |
| Cause | When an extension subscribes to a session, the original refreshes the projection, which stores the transcript's title as one durable update before the first transient revision is reserved. The Rust daemon did not refresh at a subscription. |
| Fix | `4978f794` |
| Held by | `child-first-listing`. The same order holds for a direct attachment to such a root, which was captured once and matched and is not recorded as a case. |

### R-146 A restored process whose row was already right cost a revision

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K46d read it from the code; unit K46e recorded it. |
| Where | `felan-daemon` |
| Symptom | After a restart, a session with a background job whose file and stored row agreed was at revision 8 at the attachment where the original is at 7, and every later notification was one higher. |
| Cause | The Rust daemon compared a process's new view with its cached view only, and with no cached view took the process for new. The original takes the default view of the stored resource as the previous one, so an update that changes nothing publishes nothing. |
| Fix | `5e930555` |
| Held by | The case `restored-job-revisions` of `migration/session-cases/k46e`. |

### R-147 An extension was not told when a session's history changed

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K46d, reading the sessions service against the original. |
| Where | `felan-daemon` |
| Symptom | None today: Powerline and the explore savings of the subagents are the only subscribers, and both ignore the notification in both daemons. An extension that acted on it would never have run. |
| Cause | The subscription of the sessions service registered the execution listener only. The original also registers a listener on the session and reports `history` for every update the session publishes. |
| Fix | `5e930555`. That commit made one call for a burst of updates and declared it as a difference; a measurement showed no gain (`migration/tools/perf-compare/README.md`), so the commit after it calls the extension for every update, as the original does. |
| Held by | The test `sessions_subscription_notifies_only_its_session_after_commit` of the daemon. |

### R-148 The port ignored `NODE_EXTRA_CA_CERTS`

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit L1d, asked what the port does with the variable before the TLS library changed on Linux. |
| Where | Every crate that builds an HTTP client or opens a WebSocket, now `felan-tls` |
| Symptom | A user behind a proxy that re-signs TLS sets `NODE_EXTRA_CA_CERTS` to the proxy's certificate authority, and the original then reaches its providers. The Rust build did not read the variable, so every provider call failed with a certificate error unless the authority was also in the system's store. |
| Cause | Node adds the certificates of that file to its trust at start. The port built its clients with the trust of native-tls alone, and no code named the variable. |
| Fix | In the commit of the unit L1d. `felan_tls::http_client_builder()` and `felan_tls::connect_websocket()` add the certificates of the file to the system's, on both TLS libraries. |
| Held by | The probe `packaging/tls.sh`, which starts an HTTPS and a WebSocket server with an authority made for the run: rejected by default and accepted with the variable set, 4 checks on native-tls and 8 on rustls, against Node 22 as the reference. |

### R-149 A frame published directly overtook the frames a session's projection had queued

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The repaired stress tool (unit PF3s): 20 rounds of 32 roots, each with a subagent. The first attachment to every one of 640 child sessions received revision 21 before revisions 14 to 20, with one thread as with eight. The original sent none out of order. |
| Where | `crates/felan-daemon/src/registry.rs`, and the callers in `executions.rs`, `commands.rs`, `configuration.rs`, `run_hold.rs`, `broker.rs` and `processes.rs` |
| Symptom | A client attached to a subagent's session got a `run.updated` with a higher revision ahead of frames with lower ones. A client that applies frames in the order of arrival shows a state the session never had, and one that checks revisions must resynchronize. |
| Cause | A session's projection queues its frames, and a pump task sends them to the attachments later. Seven places published a frame with a revision straight to the attachments, past that queue: the update of an execution, the commit of a command, a configuration change during a run, an interrupted held run, a continuation, and two process updates. Their revision was taken from the store after those of the queued frames. The original has no queue, its projection publishes at once. A second defect in the same code: the callback for native events drained the queue itself and dropped a queued projection error without fencing the daemon. |
| Fix | In the commit of the unit PF3f. `Registry::publish_revisioned` sends what the projection has queued and then the direct frame, under the queue's lock, which the pump now keeps through delivery, so no older frame can be in flight. A queued error fences the daemon wherever the queue is drained. |
| Held by | `execution_update_does_not_overtake_queued_projection_frames` in `crates/felan-daemon/tests/executions/residency.rs`, which holds the pump: it got revision 4 where it expected 2 before the fix. The stress run of 20 rounds: no revision out of order in 2,560 attachments, with one thread and with eight. |

### R-150 The Linux daemon did not start on a system without a certificate bundle

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The last stage of `migration/tools/linux-check/tls.sh`, which starts the release daemon in `debian:bookworm-slim`: `Felan daemon could not start`, and `Error: builder error` in the runtime's `stderr.log`. The image has no `libssl3`, which the stage is about, and no certificate bundle either. |
| Where | `crates/felan-tls/src/lib.rs`, `crates/felan-tls/src/websocket.rs` |
| Symptom | With rustls on Linux the daemon refused to start in an image without the package `ca-certificates`, also for a user with a local provider over plain HTTP. `node:22-slim` is such an image. The original starts there. |
| Cause | Without certificates of its own to give, the builder left the trust to reqwest, whose verifier for the platform reads the system's bundle when a client is built and fails when it finds none. The daemon builds a client at its start. The same verifier read the bundle again for every client, and the WebSocket library read it again for every connection. |
| Fix | In the commit of this entry. `felan-tls` reads the system's certificates once for the process and gives them to every HTTP client and every WebSocket connection. An empty list builds a client whose HTTPS requests fail on the certificate (I-038). |
| Held by | The same stage of `tls.sh`, which now refuses a smoke image that has a bundle, and the probe's new case with an empty certificate file for HTTPS and for `wss`: 10 checks on rustls. |

### R-151 A memory run started on the thread of the session that submitted evidence

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3g1, a test with two runtimes on two threads that attach to one project. Only with several session threads (ADR-045). |
| Where | `crates/felan-ext-memory/src/local/coordinator.rs`, `src/local/coordinator/processing.rs` |
| Symptom | With two roots of one project on two threads, the run that processes evidence, and the recovery at start, ran on the thread of whichever session called the coordinator, and from there called the history and worker services of the session chosen as the driver, in parallel with that session's own code. |
| Cause | The coordinator started the work with `tokio::spawn`, which takes the runtime of the caller. With one runtime the caller's runtime is the driver's. |
| Fix | `8cf23f15` (unit PF3g1). An attachment keeps the handle of the runtime it was made on, and processing and recovery are spawned there. With one runtime nothing changes. |
| Held by | `concurrent_project_attachments_use_the_selected_drivers_runtime` in `crates/felan-ext-memory/tests/coordinator.rs`, which failed before the fix. |

### R-152 The Codebase Memory client hung after the thread that opened its frontend stopped

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3g1, a test that uses the cached client from a second runtime after the first has stopped: it ran into its limit of 30 s. Only with several session threads. |
| Where | `crates/felan-ext-codebase-memory/src/client.rs` |
| Symptom | A call through the shared client never returned once the runtime that had opened the frontend process was gone, and every later call waited behind it. |
| Cause | The task that reads and writes the frontend's pipes belongs to the runtime that opened it. When that runtime stopped, the task was dropped without marking the frontend as stopped, so the client kept it as usable and its pending calls were never answered. |
| Fix | `8cf23f15` (unit PF3g1). Dropping the task fails the pending calls with `Codebase Memory frontend runtime stopped` and marks the frontend, and the next call opens a new one on a live runtime. The recovery monitor starts again with it. |
| Held by | `cached_client_survives_frontend_runtime_shutdown` in `crates/felan-ext-codebase-memory/tests/client/stdio.rs`. |

### R-153 A subscriber of the task store saw updates of another thread before its first state

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3g1, a test that holds a subscriber's first callback while another runtime writes twice: it observed the revisions 1, 2, 0, 3, the first two on the writer's thread. Only with several session threads. |
| Where | `crates/felan-ext-tasks/src/store.rs` |
| Symptom | Two sessions that share a task list on two threads: the one that subscribes could be called with newer states before the state its subscription starts with, and on the thread of the other session. |
| Cause | A subscription installs its callback under the cache's lock and sends the first state after unlocking, and an update calls every listener inline in the task that updates. |
| Fix | `8cf23f15` (unit PF3g1). A listener remembers the runtime it subscribed on. An update from another runtime goes through one ordered mailbox on the subscriber's runtime; an update from the same runtime is delivered inline as before, unless earlier ones are still queued. |
| Held by | `subscription_delivers_initial_and_foreign_updates_in_order_on_its_runtime` in `crates/felan-ext-tasks/tests/lifecycle.rs`. |

### R-154 A second launch of a background job on the same path cleared the first one's pending state

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3g2, a test in which a second launch with the same job path ends on another runtime while the first is still starting. |
| Where | `crates/felan-ext-background-bash/src/launches.rs` |
| Symptom | A waiter for the first launch was released and the job no longer counted as pending, although its process had not started. It needs two launches that collide on one path, which the generated job ids make rare. |
| Cause | The map of launches for the process kept one watch for each path. A second launch replaced it, and whichever guard was dropped first removed the path. |
| Fix | `6f8518d4` (unit PF3g2). One counted slot for each path, released when the last guard is dropped. |
| Held by | `colliding_launch_cannot_clear_another_runtimes_pending_job` in the same file, which failed before the fix. |

### R-155 A browser attachment ran on the thread of another session

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3g2, a test that polls the attachment callback from a second runtime and reads the runtime id inside it. Only with several session threads. |
| Where | `crates/felan-ext-browser/src/attachment.rs` |
| Symptom | When the host called the attachment callback from another worker, the setup of the browser CLI and the watcher of the lease ran on that worker, in parallel with the session that had asked for the browser. |
| Cause | The callback ran wherever it was polled. |
| Fix | `6f8518d4` (unit PF3g2). The callback keeps the handle of the runtime that requested the attachment and runs there when it is polled from another one. If that runtime is gone it denies the attachment and closes the lease. On the same runtime it runs inline as before. |
| Held by | `foreign_runtime_attachment_runs_on_the_requesting_session_runtime` and `foreign_runtime_attachment_releases_a_lease_after_the_owner_runtime_stops` in `crates/felan-ext-browser/src/races.rs`. |

### R-156 Eviction ran a session's shutdown hooks on the main thread

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3h, a test that blocks a session's worker at a gate and then evicts the session: the extension's shutdown hook ran while its owner was blocked. Only with several session threads (ADR-045). |
| Where | `crates/felan-daemon/src/eviction.rs`, `src/registry.rs`, `src/server.rs` |
| Symptom | The idle pass, the bound of eight sessions without a client and the stop of the daemon closed a session from the main thread while the session's own thread could be in the middle of its code: extension hooks and the engine's close ran in parallel with the session they belong to. |
| Cause | `eviction.rs` and the stop did not name the session threads at all. They read the candidate's state and closed it wherever they ran. |
| Fix | `f06cb4cb` (unit PF3h). The main thread still chooses. The check of a candidate, the mark that closes it and its disposal run on the root's worker, and the main thread waits for the answer without a lock. The drain settles and disposes each session on its worker in the same way. |
| Held by | `eviction_and_stop_dispose_sessions_on_their_owners` in `crates/felan-daemon/tests/executions/worker_affinity.rs`, which failed before the fix. |

### R-157 A restore during a reload returned the entry that was being shut down

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit PF3h, a test that holds a reload inside an extension's shutdown hook and restores the same session from another task. Only with several session threads. |
| Where | `crates/felan-daemon/src/registry.rs` (`close_for_reload`) |
| Symptom | A session that was being closed to be loaded again, after a configuration change, could be handed to a concurrent restore as it was, half shut down. |
| Cause | The reload did not hold the lock that serializes the opening of sessions, so a restore found the old entry still registered. With one thread the reload does not yield at that point. |
| Fix | `f06cb4cb` (unit PF3h). With several threads the reload holds the opening lock until the old entry is removed. |
| Held by | `restore_waits_until_reload_has_removed_the_old_entry` in the same test file, which failed before the fix. |

### R-158 A subagent's result was marked as delivered as soon as its notice was written

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The stress run with one root (`stress.mjs --roots 1`): a root session got 31 revisions where the original sends 30, a child 15 where the original sends 13, four times of four. Unit K48 recorded the flow from the original and found the cause. No recording had the flow. |
| Where | `crates/felan-daemon/src/executions.rs` |
| Symptom | When a subagent finished, the Rust daemon sent one `run.updated` more to the clients of the subagent's session and one `executions.changed` more to those of both sessions, and it did so before a client that closes the parent at once could do it. The stored revision of both sessions was one higher than the original's. A revision more or fewer is the most frequent difference the check on a copy of the user's store found. |
| Cause | The original queues the completion notice for the parent and clears `completionPending` on a later delivery attempt, which a timer of 100 ms starts while the parent stays open (`apps/daemon/src/daemon/executions.ts`, `deliver`). The port cleared the flag in the event that wrote the notice into the transcript. |
| Fix | In the commit of the unit K48. The notice is acknowledged by the next delivery attempt, with the same retry of 100 ms, and not at all when the parent is closed first. |
| Held by | `migration/session-cases/k48`: `root-and-child` (the client closes the parent at once: 30 and 13 revisions) and `root-and-child-acknowledged` (the parent stays open: 31 and 15), both recorded twice from the original. |

### R-159 A subagent's last messages were sent before its outcome

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit K48, the same recorded flow: in the first attachment to the child the original sends `run.updated`, `run.updated`, `executions.changed` and then the three last `message.completed`, the Rust daemon the messages first. |
| Where | `crates/felan-daemon/src/executions.rs` (`run_execution`) |
| Symptom | A client attached to a subagent saw its final messages, tool status and cursor before the update that says the execution is complete, where the original sends the outcome first. The revisions of those frames differed accordingly. |
| Cause | The original saves the outcome after the run settles and refreshes the projection after that (`apps/daemon/src/daemon/executions.ts:303-333`). The port refreshed the projection inside `run_execution` before it wrote the outcome. |
| Fix | In the commit of the unit K48. The outcome is recorded first, then the projection is refreshed, then the completion is delivered to the parent. |
| Held by | Both cases of `migration/session-cases/k48`, which compare every frame of both attachments. |

### R-160 A notice that displaced a held run did not record the interruption

| Field | Record |
| --- | --- |
| Found | 2026-12-12. Unit K48: with R-158 fixed, the recorded case `held-work-resumes` of `migration/session-cases/k37` was one revision short, and a trace of the original's frames showed a `run.updated` with the state `interrupted` that the port did not send. The early acknowledgement of R-158 had made up for the missing revision. |
| Where | `crates/felan-daemon/src/run_hold.rs` |
| Symptom | After a restart, when a subagent's completion notice reached a parent whose held run was about to continue, the held run vanished without the update that says it was interrupted. |
| Cause | The original commits an interruption when a notice has changed the transcript before recovery continues the held run (`apps/daemon/src/daemon/registry.ts:514-534`). The port returned without writing anything. |
| Fix | In the commit of the unit K48. Recovery interrupts the held run through the path it already has for a failed restore. |
| Held by | `held-work-resumes` in `migration/session-cases/k37`, which matches on both daemons. |

### R-161 A commit of the control store cost as much as the store was large

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The stress run in the gate of K48 ran into its limit: a round of 32 root sessions took 3.9 s in a new daemon and 24.6 s sixteen rounds later, where the original takes 12 to 16 s in every round. A profile of the daemon's main thread showed the control store. Every build since the store was ported had it. |
| Where | `crates/felan-store/src/store.rs`, `src/rows.rs`, and callers in `crates/felan-daemon` that copied a whole table for one event |
| Symptom | Each change of a session, so each revision, got slower with the number of sessions in the store. In a store of the size of the user's (3,000 sessions, 35,000 projection rows) an update of one session took 2.0 ms and an admitted request 5.7 ms, on the daemon's one thread. The daemon started three times faster than the original and fell behind it at about 800 sessions. The trial did not show it, because its store is small. |
| Cause | After every commit the store checked each reserved revision ceiling against the sessions with a linear search that indexed the JSON of every row, which is sessions times ceilings. Every commit also cloned the whole state, visited every row of every table to plan the writes, allocated each row's id twice, and rechecked the references of every row. Lookups by id were linear searches. The original visits every row too, but a visit there is one identity comparison. |
| Fix | In the commit of the unit PF7 (ADR-046). The store keeps its rows in ordered indexes with reverse references and expiry indexes, a commit edits in place with an undo log, and the plan of writes and the reference checks cover what the commit touched and what refers to it. A ceiling is removed where its session's row is deleted. The daemon asks for the children, the tree, the root's rows or the interactions of one session instead of copying a table. |
| Held by | `indexed_commits_match_full_persist` in `crates/felan-store/tests/control`, which keeps the old planner and reference checks as a test-only reference and compares writes, refusals, state and ceilings over 3,000 random sequences. `control_commit_benchmark` (ignored by default) measures the common commits in a small and a large store; the numbers are in `migration/research/pf7`. The stress run over 20 rounds. |

### R-162 The store's memory of what it wrote kept an index nobody read, and an update copied the row it replaced

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the unit PF7b, which looked for the reason why the sweep of 400 sessions ended at 323 MiB of resident memory after PF7 where it had ended at 247 MiB. Present since PF7 (`c10e0f9a`), the same day. |
| Where | `crates/felan-store/src/rows.rs`, `src/indexed.rs`, `src/mutations.rs` |
| Symptom | None that a client sees. For each projection row the store's record of what the database holds kept an entry in an ordering index that is never walked, a second copy of the row's key in its session's list of keys, an unused field, and the spare capacity of the serialized text. An update of a session's metadata copied the whole old row, with all of its projections, only to overwrite it. |
| Cause | PF7 used the same indexed table for the projection rows as for the tables whose order matters, and edited a row in place through a copy-on-write handle where it replaced the row. |
| Fix | In the commit of this entry. One hash entry for each projection with the exact text, a key shared with the session's list, and a replacement that installs the new row and keeps the old one only for the undo log. 4.75 MiB less live memory over 400 opened sessions. |
| Held by | `control_store_live_bytes` in `crates/felan-store/tests/control/memory_bench.rs` (ignored by default) counts live bytes by table and for each opened session; the differential test `indexed_commits_match_full_persist` holds the writes. |

The larger part of the sweep's rise was not the store: with the driver slowed to the pace of the build before PF7, the build with PF7 ends at 246 MiB. The daemon answers faster, so more of the allocator's pages are in use at one moment.

### R-163 With several threads the remote connector read a session's snapshot and history from another thread

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the unit PF3i, with a test that holds the session's owner at a gate while the connector reads. Present since sessions run on several threads (PF3d); the daemon runs one thread unless `FELAN_DAEMON_THREADS` is set. |
| Where | `crates/felan-daemon/src/remote.rs`, `src/registry.rs` |
| Symptom | With several threads the snapshot and the history page that the remote connector sends to the platform were read from the connector's thread while the session's own thread could be changing the projection: the read returned while the owner was held. A view could be taken between two steps of one change. |
| Cause | PF3h routed the connector's commands to the session's owner and left its two reads, which took the projection directly. |
| Fix | In the commit of this entry. The connector asks the main runtime, which reserves the owner of a session that is loaded, and the owner reads. A session that is not loaded is not loaded for the read. With one thread the read stays inline. |
| Held by | `connector_snapshot_and_history_wait_for_the_resident_owner` in `crates/felan-daemon/tests/executions/worker_affinity.rs`. |

### R-164 A streamed Markdown document lexed every block again on every delta

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the unit U11, with a benchmark it wrote before porting Pi 1.10.0's change: a document of 400 blocks with a changing tail, rendered 500 times. Present since the crate was ported. |
| Where | `crates/felan-tui-markdown/src/lexer.rs`, `src/lexer/block.rs`, `src/markdown.rs` |
| Symptom | A long reply got slower to draw as it grew: each delta lexed the inline text of every block of the document, 3.6 s for the benchmark. The streaming component skipped settled blocks, but a document with display math, which is parsed whole, did not (3.8 s). |
| Cause | The crate cached rendered blocks and highlighting, not inline tokens. Pi 1.8.0 had the same cost; Pi 1.10.0 reuses the inline tokens of an unchanged complete block. |
| Fix | In `d9f3801c`: the reuse of Pi 1.10.0, with its limits (no reference definitions, no open link or raw tag, never the last block). 0.90 s for both paths. |
| Held by | `reuses_stable_nested_blocks_across_tail_edits` and three tests of when reuse is not allowed; the benchmark in the crate; 224 new recordings of edits on a reused component. |

### R-165 Display math could start beyond a blank line

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the unit U11, from Pi 1.10.0's diff. Present in Pi 1.8.0 and so in the port. |
| Where | `crates/felan-tui-markdown/src/lexer/math.rs` |
| Symptom | The search for the opening delimiter of a display formula went on past a blank line, so text in a later paragraph could be taken into a formula. |
| Cause | The index of delimiter starts was built once for the whole pass without the paragraph boundary. |
| Fix | In `d9f3801c`: the search stops at the first blank line, as Pi 1.10.0 does. |
| Held by | The Markdown recordings with both delimiters around a blank line that holds only spaces. |

### R-166 A rejected steer under Claude Code lost its tool result, and a quota error did not say when it resets

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the unit C9b, with cases recorded from the original against a fake `claude`. Introduced by the first part of the same port (`fed58696`), the same day, and never shipped. |
| Where | `crates/felan-ext-claude-code/src/provider.rs`, `src/query.rs`, `src/rate_limit.rs` |
| Symptom | A steer that the CLI rejected went to the retry path before the tool result it carried was delivered, so Claude did not get the result. A quota error and its notice lacked the reset time that the original shows. |
| Cause | The first part ported the accepted path of a steer and the error text without the reset. |
| Fix | In `76a29ee5`. |
| Held by | The provider's recorded cases for a rejected steer and for a rate limit. |

### R-167 Powerline published a finished lookup twice when it finished during a publication

| Field | Record |
| --- | --- |
| Found | 2026-12-12, on the copy of the user's store: after a client attached, about 700 of 800 stored root sessions got 25 notifications from the Rust daemon and 16 from the original. The views of the two showed the subscription segment once more in the Rust daemon, with an error and `loading` still set. Present since the Powerline port. No synthetic store had shown it, because the usage lookup has to fail while the first block is still being published, which happens without a network. |
| Where | `crates/felan-ext-powerline/src/lib.rs` (the worker loop) |
| Symptom | One block of nine presentation updates more for each attachment of a root: the view and eight statuses, with the same values apart from the `loading` flag. A client redraws its footer once more. |
| Cause | The original's publisher runs one publication at a time and keeps only the latest waiting state, so a result that arrives while it is busy is shown once, in its last state. The Rust worker took finished jobs after its publication, and for a subscription result published the committed state and then, with `loading` cleared, again. |
| Fix | In the commit before the one of this entry: a job that was finished when a publication ended is applied together with the clearing of `loading`. A result that arrives while the worker waits is still published in both states, as the original does. |
| Held by | `subscription_completion_during_publication_skips_the_intermediate_state` and `subscription_completion_while_idle_publishes_both_states`, which hold the lookup at a gate, and the two recorded cases of `migration/session-cases/k49`. |

### R-168 A queued codemode script read the branch's store before its turn

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the unit X21, in a review of its own port against Pi 1.10.0. Present since codemode was ported. |
| Where | `crates/felan-ext-codemode/src/execute.rs` |
| Symptom | A script that waited for a free worker ran with the branch storage as it was when the script was queued. What a script before it had written to the same branch was not visible to it. |
| Cause | The snapshot of the store was taken before the admission to a worker, where the original reads it when the script starts. |
| Fix | In `381e1f2d`: the snapshot is read after admission. |
| Held by | `queued_script_reads_store_after_worker_admission`. |

### R-169 A request to a Radius model and its stored failure differed from the original in three places

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the two Radius cases of the host `k12`, which the session comparison could record for the first time on 2026-12-12 (unit S15). Present since the `pi-messages` adapter was ported; its own recorded cases did not hold a system message of added tools followed by history. |
| Where | `crates/felan-models-pi-messages/src/request.rs`, `crates/felan-engine/src/events.rs`, `crates/felan-daemon/src/session_lifecycle.rs` |
| Symptom | The request lacked the time of the system message that lists added tools and wrote earlier assistant and tool result messages in another field order. A failed request was stored with its timestamp before the error text, where the original writes `errorMessage` first. After the failure the daemon sent `message.completed` where the original sends `branch.updated` first. |
| Cause | The adapter built those messages from typed values with its own order; the engine wrote the error after the common fields; the daemon flushed its projection early for this API. |
| Fix | In `81467eba`. |
| Held by | The recorded cases `k12-radius-error` and `k12-radius-text-tool`, and a new case of the adapter's matrix with a system patch followed by assistant and tool result history. |

### R-170 With codemode on, the reply to a prompt came before the worker's run update

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the three codemode cases of the host `k15`, recorded again from the merged original (unit X21). |
| Where | `crates/felan-daemon/src/commands.rs` |
| Symptom | A client got the accepted reply to its prompt and then `run.updated`. The original sends `run.updated` first when the preflight of the run completes at once, and the reply first when a hook holds it. |
| Cause | The daemon always answered before it polled the preflight. |
| Fix | In `81467eba`: the preflight is polled once before the reply, and a reply never waits for a hook that suspends. |
| Held by | `codemode_prompt_reply_order_matches_pi`, which holds the hook at a gate for the second order, with both orders recorded from the original; the three cases of `k15`. |

### R-171 Claude Code's configured path was read under another key

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the unit K53, when its recorder for the setup rows used the key the Rust code read and the original did not answer to it. Introduced with the setup row of the installed CLI (`2096a4f9`), 2026-12-12, never shipped. |
| Where | `crates/felan-daemon-bin/src/setup_dependencies.rs` |
| Symptom | A path to `claude` that the user configured was ignored by the setup row, which then reported the program found on `PATH` or none. |
| Cause | The lookup used the configuration identifier `claudeCode`; the original's is `claude-code`. |
| Fix | In `81467eba`. |
| Held by | `dependency_sources_match_original_probes`, six rows recorded from the original. |

### R-172 A nested tool call that was cancelled in flight never reported its end

| Field | Record |
| --- | --- |
| Found | 2026-12-13, seen in a review by the unit X21 and shown by the unit K53 with a test that holds the call at a gate. Present since codemode was ported. |
| Where | `crates/felan-ext-codemode/src/execute.rs` |
| Symptom | When a script was cancelled while one of its tool calls ran, the call's future was dropped and no completion event followed its start. A client that shows running tool calls kept one open. |
| Cause | The cancellation dropped every in-flight call. Pi aborts the call's signal and lets the invocation finish. |
| Fix | In `81467eba`. |
| Held by | The gated test of the cancellation, with the order recorded from Pi 1.10.0 (`tests/cancellation.json`). |

### R-173 The answer to a codemode timeout waited for the sandbox to exit

| Field | Record |
| --- | --- |
| Found | 2026-12-13, as R-172. Present since codemode was ported. |
| Where | `crates/felan-ext-codemode/src/vm.rs` |
| Symptom | A script that ran into its time limit was answered only when its sandbox worker had exited, which a busy script can delay. |
| Cause | The timeout path awaited the worker. Pi asks the worker to end and answers at once. |
| Fix | In `81467eba`: the answer keeps the output already produced and does not wait; the worker holds its place in the limit of workers until it has exited. |
| Held by | A test that holds the worker's exit at a gate. |

### R-174 The title of a tool call in the session tree did not follow JavaScript's coercion

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the store check on a copy of the user's store: 34 views of `session.tree` differed in the title of a `read` call. Present since the tree was ported. |
| Where | `crates/felan-daemon/src/session_tree.rs` |
| Symptom | A `read` call with `offset` 126 and `limit` null was titled `README.md:126`, where the original shows `README.md:126-125`. Any argument that is not an integer or a string of the expected kind could differ. |
| Cause | The Rust formatter read the arguments as integers and strings. The original computes with whatever the model sent, so `null` counts as 0, a string of digits as a number, and a missing path is whatever is truthy. |
| Fix | `f22a477d`: the formatter follows the coercions of the original's function for truthiness, text and number. |
| Held by | The test `recorded_tool_titles`, which replays 208 rows of arguments recorded from the original (`crates/felan-daemon/tests/fixtures/tool-titles.json`), and the same table on both daemons in `migration/session-cases/k57`. |

### R-175 A failed name lookup lost its cause

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the store check: 12 views held `fetch failed: error sending request` where the original stored `fetch failed: getaddrinfo EAI_AGAIN chatgpt.com`. It is what a user sees offline. The unit K42c had done the refused connection and the reset. |
| Where | `crates/felan-models-responses/src/http.rs`, `crates/felan-models/src/json_request.rs` |
| Symptom | A request whose host name could not be resolved reported the HTTP library's general sentence. |
| Cause | The text was taken from the top of the error. The resolver's failure is further down its chain of causes. |
| Fix | `f22a477d`: the cause is read from the chain and written as Node writes it, with the code and the host. A cause that cannot be told keeps the library's words. |
| Held by | The tests `json_dns_errors_match_node` and `responses_dns_errors_match_node`, with 16 cases recorded from Node through a resolver that fails without a query to the network. Not held: a lookup that fails for a proxy names the host of the request, because the HTTP library does not keep the name that was looked up. |

### R-176 A stored Pi Messages failure took its time before the error message was built

| Field | Record |
| --- | --- |
| Found | 2026-12-16, in the Linux check: `k12/k12-radius-error` differed once on the Rust daemon at `transcripts/1.jsonl:6:941`, and matched in five passes of 2026-12-13. Present since the adapter was ported. |
| Where | `crates/felan-models-pi-messages/src/http.rs`, `response.rs`, `lib.rs` |
| Symptom | The time in a stored failure (`details.timestampMs`) could be later than the time of the assistant message that holds it. The comparison's rule for that time needs the original's order and then left the number in place. |
| Cause | The Rust adapter read the clock for the diagnostic first and built the error message after. The original builds the message, which takes its own time, and stamps the diagnostic last. The two reads usually fall into one millisecond, so the order showed only under load. |
| Fix | `b7f5f5bb`: the order of the three clock reads is the original's. |
| Held by | The test `response_failure_clocks_follow_error_message_construction`, with a clock that advances at every read. |

### R-177 The Claude Code provider offered a model that the original had dropped

| Field | Record |
| --- | --- |
| Found | 2026-12-16, when the recordings of the crate were made again: the original's list has 14 models and the product catalog had 15. Present since the second sync with main. |
| Where | `crates/felan-ext-claude-code/src/catalog.json` |
| Symptom | `claude-sonnet-4-5` was offered under the Claude Code provider. |
| Cause | The catalog is a copy of the original's list, and the second sync did not copy it again. The crate's test compared the catalog with a recording that was just as old (C-080), and the session comparison has no host with a usable `claude`. |
| Fix | `b7f5f5bb`: the catalog is made again from the original. |
| Held by | `crates/felan-ext-claude-code/tests/provider-record.mjs --check-catalog`, which fails when the product catalog differs from the original's list, and the test `offered_models_and_plan_policy` on the new recording. |

### R-178 `/voice` was the first built-in command of the terminal client

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the full verification of the round: the tmux scenarios `slash-list`, `k4-slash-list`, `v13-slash-completion` and `m3-editor-clear` differed on both daemon modes. Present for some hours, since the command was added (`20e6b810`). |
| Where | `crates/felan-tui/src/commands.rs` |
| Symptom | The first row of the command menu was `voice` where the original shows `settings`, and the help page listed the commands one row off. |
| Cause | The unit put the new command at the head of the list. The original has it last, after `remote`. Its own scenario typed `/voice`, which filters the list, so the order was not seen. |
| Fix | `31933563`: the command is the last built-in. |
| Held by | The four tmux scenarios named above, in all three catalogs. |

### R-179 With session threads a single stream was 15 percent slower

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the thread comparison of the gate G6: one burst stream took 190 ms with one thread and 218 to 223 ms with two, four or eight. The cause was found on 2026-12-17. Present since sessions run on threads of their own (PF3d). |
| Where | `crates/felan-daemon/src/supervisor/unix.rs`, where every runtime of the daemon is built |
| Symptom | The reply of 20,000 deltas of one session took 21 to 27 ms longer with any number of session threads above one, on both measured hosts, with the same CPU time. The default therefore stayed at one thread. |
| Cause | A busy tokio runtime looks for I/O and timers once in 61 polls, and on macOS that look takes 12 µs when nothing is pending and under 0.2 µs when something is (the system call `kevent` with a zero timeout; `kevent64` does not have it). With one thread the look always found the client socket's report that it can be written. With session threads that report goes to the main thread, and each of the session thread's 1,696 looks found nothing. `migration/research/pf3j.md` has the measurements. |
| Fix | In the commit of this entry: the runtimes look once in 509 polls (ADR-052). One stream takes 172 ms with one thread and with four on the first host, and a daemon with one thread is faster too. |
| Held by | The test `a_busy_runtime_wakes_a_yielded_task_after_the_event_interval`, which fails with tokio's interval, and the thread comparison of `migration/tools/perf-compare` (`--rust-baseline` with `--baseline-matrix`). |

### R-180 A stop of the daemon could end with `Socket is not connected`

| Field | Record |
| --- | --- |
| Found | 2026-12-17, by the whole verification with four session threads as the default: four tmux scenarios whose screens all matched ended with `daemon stop: Socket is not connected (os error 57)`, about one run in thirty. The unit PF3l found the place, the unit PF3n fixed it. Present since the client verifies the peer of a connection. |
| Where | `crates/felan-client/src/transport.rs`, `control.rs` |
| Symptom | The daemon stopped, and the client reported a failure of the stop. |
| Cause | After a stop the client opens a connection to see whether the daemon is gone. On macOS the query for the peer's credentials fails with `ENOTCONN` when the peer closed the accepted connection already, and the client passed that on as an I/O error. With one thread the daemon closes late enough for the query to succeed. |
| Fix | In the commit of this entry: that one error of the query is a lost transport, and the probe of a stop takes a lost transport as a closed endpoint, as it takes a missing socket. Every other error of the query stays an error, a peer of another user is still refused, and no caller gets a connection whose peer was not verified. |
| Held by | Four tests of `felan-client`, one with a listener that accepts and closes at once; all three that concern the fix fail without it. `shell` ten times with the Rust client on its own daemon with four threads. |

### R-181 With session threads a forced restart answered a held question as if the user had cancelled it

| Field | Record |
| --- | --- |
| Found | 2026-12-17, by the whole verification with four session threads as the default: the tmux scenario `restart-question` differed on all three hosts. Fixed by the unit PF3l. Present since sessions run on threads of their own (PF3d). |
| Where | `crates/felan-daemon/src/broker.rs`, `server.rs`, `lifecycle/service.rs` |
| Symptom | After a forced restart the tool call of the question showed `Question sent` where the original shows `Cancelled`, the wait for `Answer received.` ran out, and the model got a request that the original does not make. |
| Cause | A forced shutdown defers the open questions and aborts the runs. With one thread the two happen in that order. With session threads the main thread deferred the question while the session's thread aborted its tool, and the order between them was open: the tool could see its question resolved before it was aborted, and go on. |
| Fix | In the commit of this entry: at a forced shutdown the questions of a session are deferred on the session's own thread, in the same step that aborts its run. `drain_broker` takes whether the shutdown is forced. |
| Held by | `shutdown_questions.rs` in the tests of `felan-daemon`, which names four threads and fails without the fix: the tool result is the cancellation, the question stays deferred and answerable, and the model gets no further request. `restart-question` five times with four threads and twice with one on each of the three hosts, by the unit. |

### R-182 With session threads the reply to an Insights action could precede the form or the notice that the action opens

| Field | Record |
| --- | --- |
| Found | 2026-12-17, by the whole verification with four session threads as the default: the session cases `insights-open` and `insights-no-console` of the host `k8` differed, in the Linux container too. Fixed by the units PF3m and PF3o. |
| Where | `crates/felan-ext-insights/src/view.rs`, `open_report.rs`; `crates/felan-extension/src/ui.rs`; `crates/felan-daemon/src/ui_vocabulary.rs`, `broker.rs`, `context_ui.rs` |
| Symptom | A client got `{"outcome":"accepted"}` for the action that opens a report before the confirmation form, or before the notice that no console is there. The original sends the form or the notice first. |
| Cause | The action started the confirmation in a task that nothing waited for and returned its acceptance. With one thread the task ran to its first wait before the reply was written. With session threads the reply is written by another thread, and nothing ordered the two. An extension had no way to open a form and learn that it is published without waiting for the answer. |
| Fix | In the commit of this entry: `ExtensionUi::start_request` publishes a request and returns, once it is published, a future of the answer; `request` is built on it in the daemon. Insights waits for the publication of the form, or of the notice, before it accepts the action. The other extensions that open forms wait for their requests already. |
| Held by | `pf3m_insights.rs` in the tests of `felan-daemon-bin`, with one thread and with four, which fails when the form is started detached again, and two tests of the UI vocabulary for a late answer, validation, cancellation, the time limit and a reload. The three Insights cases five times with four threads and twice with one, and the host `k8` 40 of 40 with four threads, by the unit. |

### R-183 A cancellation aborted the tool of an open question before the question was settled

| Field | Record |
| --- | --- |
| Found | 2026-12-17, in a run of the whole verification with four session threads at a load of 10: the ACP case `cancel-while-form-open` got an update of the tool call where the reference has the cancellation of the client's request. The unit PF3q reproduced it in 2 of 20 runs with four threads and eight busy processes, in none of 20 with one thread and in none of 20 on the original. |
| Where | `crates/felan-daemon/src/commands.rs`, the handler of `cancel` |
| Symptom | A client that cancels while a form of Ask User is open could see the tool call complete before the question was resolved: the tool's completion at revision 20 and its update at 23, then `interaction.resolved` at 25. The original resolves the question first. An ACP client then gets `tool_call_update` before `$/cancel_request`. |
| Cause | The original settles the open interactions of a session and then aborts its run (`registry.ts`). The Rust handler aborted the run and left the question to be settled by the tool's own end. With one thread the two fell in the original's order; with session threads the tool's end could be published first. |
| Fix | In the commit of this entry: the handler cancels the session's questions, asks the engine to abort, releases the waiting tool and then waits for the run to be idle. |
| Held by | A second test in `shutdown_questions.rs` that names four threads and fails without the fix: the question is stored as cancelled when the tool receives the abort, and its resolution precedes the tool's completion. The two ACP cases 20 of 20 under the same load with four threads, 5 of 5 with one, 3 of 3 on the original, by the unit. |

## Bugs of the TypeScript original found while porting

### T-001 The original memory worker could read through a symlink outside staging

| Field | Record |
| --- | --- |
| Found | 2026-12-02. A worker test followed a link outside the allowed staging directory, per I-013. |
| Where | `felan-ext-memory` |
| Symptom | The TypeScript worker followed the link even though its target lay outside the work directory. Rust rejects paths through symlinks under I-013 and ADR-021. It was not reported upstream as far as the records show. |
| Cause | The original checked the lexical path rather than rejecting a symlink in the path. |
| Fix | `0a861c94` rejects the path. `ef0ba512` records and checks the difference. |
| Held by | `scripted_dream_requests_match_typescript_and_publish` compares the recorded symlink outcome with the Rust rejection. |

### T-002 A discarded Claude Code query could still emit into the replacement stream

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The `rewrite-late-result` comparison in `90660a16` and `crates/felan-ext-claude-code/README.md:40`. |
| Where | `felan-ext-claude-code` |
| Symptom | The TypeScript recording contains extra text from the discarded query. Rust rejects that text and matches the control recording instead, per I-017. It was not reported upstream as far as the records show. |
| Cause | An old query could still deliver a result after the replacement stream began. The recording identifies the stale result; it does not name a narrower cause in TypeScript. |
| Fix | `90660a16` |
| Held by | `original_provider_races`, including `rewrite-late-result`. |

### T-003 Concurrent memory writers could strand a fresh lock

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The storage and processing tests found it. `6d42fad3` and I-017 record that the TypeScript lock has the same race. |
| Where | `felan-ext-memory` |
| Symptom | Two tasks in the same process could leave the store locked with no owner, and memory work paused until the lock went stale. Rust serializes takeovers within one process, per I-017. It was not reported upstream as far as the records show. |
| Cause | Two tasks taking over a released directory could move each other's replacement lock aside and back. The fix does not change the protocol between processes. |
| Fix | `6d42fad3` |
| Held by | `tasks_of_one_process_take_a_released_lock_over_in_turn`. |

### T-004 Resuming headless with a session option exited without sending the prompt

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The `config-resumed-session` CLI recording, documented in I-027 and `migration/tools/cli-compare/README.md:28`. |
| Where | `felan-cli` |
| Symptom | The TypeScript client sent `config.set`, then exited with code 13 and Node's unsettled top-level await warning. Rust sets the option and sends the prompt under I-027. It was not reported upstream as far as the records show. |
| Cause | Cause not recorded beyond the unsettled await. The recording ends before a prompt request. |
| Fix | `fe41e5bc` |
| Held by | `config-resumed-session` preserves the TypeScript failure. The runner skips it for a client executable. No Rust regression check was confirmed. |

### T-005 A streamed assistant reply could overwrite a completed one in the navigator

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The agent navigator replay in `ba3a3a01`, later recorded in I-028. |
| Where | `felan-tui-agents` |
| Symptom | On a synthetic collision the TypeScript view replaced the earlier reply with the streamed reply. Rust retains both under I-028. It was not reported upstream as far as the records show. |
| Cause | The original keys the displayed component by timestamp, provider and model, which are identical in the fixture. |
| Fix | `ba3a3a01` |
| Held by | `scroll-and-follow-shared-timestamp` documents the difference. The distinct-timestamp control is `scroll-and-follow`. |

### T-006 Command help threw on a binding to the plus key

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The terminal dialog port and I-028. The first failing check is not named. |
| Where | `felan-tui-dialogs` |
| Symptom | The original threw instead of showing help. Rust shows the binding under I-028. It was not reported upstream as far as the records show. |
| Cause | The formatter splits on `+` and uppercases the first character of each component, even if the split leaves an empty component (`apps/felan/src/tui/command-help.ts:5-7`). |
| Fix | `8d4b5c30` |
| Held by | nothing specific to rendering the plus binding was confirmed. |

### T-007 A cycle in session tree parents could trap navigation

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The terminal dialog port and I-028. The records describe the case but do not name a reproduced hang. |
| Where | `felan-tui-dialogs` |
| Symptom | The original could get stuck looking for a visible ancestor in a cyclic tree. Rust bounds the traversal by the number of entries under I-028. It was not reported upstream as far as the records show. |
| Cause | The original follows parents until it finds a visible row or runs out of parents, without a cycle bound (`apps/felan/src/tui/tree-navigator.ts:120`). |
| Fix | `8d4b5c30` |
| Held by | nothing. |

### T-008 Codemode settings showed on while the unset mode was off

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The codemode comparison and completion note in `migration/MAP.md:190` and `d8d9e4e5`. There is no fixing commit for this behavior in the range. |
| Where | `felan-tui` |
| Symptom | Both settings screens showed `on` for an unset mode, but both daemons treated it as `off`. Rust copies the original. I-030 records that the tool is off by default. It was not reported upstream as far as the records show. |
| Cause | The settings fallback and the daemon default disagree. The Rust settings fallback is at `crates/felan-tui/src/settings.rs:257` and the retained behavior is recorded in `d8d9e4e5`. |
| Fix | Not fixed. `30512acb` introduced the Rust settings fallback and `19f24190` added the daemon mode. |
| Held by | nothing. |

### T-009 Page keys did not page the text of a generic form

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The user reported that the browser consent dialog of the Rust client did not look like the original's. The new tmux scenarios for that form showed both clients drawing the same two screens, and showed that Page Up and Page Down do not move the text in either. |
| Where | `felan-tui-forms`, original `apps/felan/src/tui/generic-ui.ts` |
| Symptom | Under the text of a form without its own renderer the hint offers `PgUp/PgDn page`. On the alternate screen those keys scrolled the transcript behind the text. With a long text, such as a consent form with a long reason, the last lines could be reached only with the arrow keys. |
| Cause | The reader component does not claim the keys that the alternate screen gives to the transcript. The Rust port had copied that. The Rust reader now claims them (I-031). It was not reported upstream as far as the records show. |
| Fix | The commit that adds this entry, for the Rust client. The original is unchanged. |
| Held by | `generic_reader_pages_on_the_alternate_screen` in `crates/felan-tui-forms/tests/parity.rs`. |

### T-010 The terminal client did not reconnect after an in-place restart that holds a run

| Field | Record |
| --- | --- |
| Found | 2026-12-06. Recording the restart cases of main's `b4f8b0a3` for the terminal client. Seen in the comparison fixture only, three times, and not confirmed on a real installation. |
| Where | `felan-tui`, original `apps/felan/src/client` |
| Symptom | With a run in progress, `/daemon restart` in the TypeScript terminal client is accepted, the daemon holds the run and drains, the client shows `Daemon restarted` and then stays on `Reconnecting…`. The fixture sees no hello to the replacement daemon and no second provider request. The Rust terminal client on the same TypeScript daemon connects to the replacement and the run finishes. `felan daemon restart` from the command line works in both. |
| Cause | Not established. The unit that recorded the cases suspects the shortcut for a client that is already ready at `apps/felan/src/client/client.ts:218`. |
| Fix | None in the original. The Rust client has no reference to match for this case, so it is not in the catalog. It was not reported upstream as far as the records show. |
| Held by | nothing. |

### T-011 The terminal client repeated the request for a child's older history

| Field | Record |
| --- | --- |
| Found | 2026-12-06. A tmux fixture that holds the older-page request of a child's transcript, built for main's history paging, counted the requests of the TypeScript client. Seen in the fixture only. |
| Where | `felan-tui`, original `apps/felan/src/tui` |
| Symptom | While a child session's transcript loaded an older page, the TypeScript terminal client sent the same `session.history` request 64 times. |
| Cause | As read from the fixture run and the source: the notification that the view is loading is delivered at once and re-enters the view update before the flag that marks the load as in progress is set, so every re-entry starts the same request. Not confirmed on a real installation. |
| Fix | None in the original. The Rust client sends one request, which the root case checks. It was not reported upstream as far as the records show. |
| Held by | nothing for the child's transcript. The count is checked for `/history` of a root session in `migration/tools/tui-compare/scenarios/history`. |

### T-012 `@` lists files only on a machine that already has `fd`

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Read from the source while fixing R-105, and seen on the user's machine: no `fd` on `PATH`, and `~/.felan/bin/fd` dated March 2026. |
| Where | `felan-tui`, original `apps/felan/src/tui/commands.ts` |
| Symptom | In the TypeScript terminal client `@` shows no suggestions unless `fd` or `fdfind` is on `PATH` or a binary is at `<agent directory>/bin/fd`. Nothing tells the user why. |
| Cause | `createCommandAutocomplete` calls `getToolPath('fd')` of Pi's tools manager, which only looks for the binary. Pi's own terminal client and its `find` tool download `fd` with `ensureTool`; Felan uses neither, so nothing in Felan installs it. A binary in `<agent directory>/bin` is there from an earlier version or from Pi. |
| Fix | None in the original. The Rust client searches without `fd` (R-105). It was not reported upstream as far as the records show. |
| Held by | nothing |

### T-013 Chrome was not found on a busy machine, and the tool result hid the reason

| Field | Record |
| --- | --- |
| Found | 2026-12-09. The user, in daily use of the original, who fixed it there. The fix was not committed on main yet when it was ported. |
| Where | `felan-daemon-bin`, `felan-ext-browser`, original `apps/felan/src/providers/browser/chrome-devtools.ts` and `packages/ext-browser/src/attachment.ts` |
| Symptom | `browser_authorize` answered that Chrome authorization did not complete a verified attachment, on a machine where Chrome was running and set up. The result gave no reason, also when the host knew one, such as "Your regular Chrome is not running." |
| Cause | The host listed every process of the user with `ps -u`. With many processes the list is longer than the 65,536 bytes the inspection may read, the command counts as interrupted, and discovery fails. And the extension replaced every reason of the host with one generic sentence. The Rust port copied both. |
| Fix | In the original by the user, copied into this worktree as `d6ab6f46`. In the Rust port by `39d8e9ad`: `pgrep` finds the processes named Google Chrome and `ps` reads those ids only, and the host's reason reaches the tool result after control and format characters are removed, when it has 1 to 500 UTF-16 units. |
| Held by | `finds_chrome_without_exceeding_the_process_output_limit` and `no_matching_chrome_stops_after_pgrep` in `crates/felan-daemon-bin/src/browser_authorization/chrome_devtools/tests.rs`; eight recorded cases named `host reason ...` in `crates/felan-ext-browser/tests/cases.jsonl`; the session case `browser-authorize-always` of host k8, recorded again. |

### T-014 The browser consent was a page of text followed by a separate list

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The user, in the trial of the Rust client: the request to authorize Chrome is "only text". Both clients drew the same (unit V10), so it was not a defect of the port. On 2026-12-09 the user confirmed that the original looks the same and should not, and changed the original. |
| Where | `felan-tui-forms`, `felan-client`, original `apps/felan/src/client/ui.ts` and `apps/felan/src/tui/generic-ui.ts` |
| Symptom | A form that no extension draws itself, such as "Authorize existing Chrome?", opened as a scrollable page of text with the hint `Enter continue`. Its actions came on a second screen titled `Choose an action`, numbered. Other questions of the client are one dialog with a title, a text and a list. |
| Cause | The generic driver had one path for every form: the reader, then the list. |
| Fix | In the original by the user (`d6ab6f46`): a form with no fields, no markdown, at most 1,000 characters and 16 lines is asked in one selector. In the Rust port by `4edf090a`. Longer forms keep the reader. |
| Held by | 16 recorded cases in `crates/felan-client/recordings/helpers.json` (which path a form takes), `crates/felan-tui-forms/cases/decisions.jsonl` (the selector, with the Chrome consent of the original), and the tmux scenarios `v10-browser-deny`, `-dismiss`, `-cancel-action` and `-scroll`. |

### T-015 A daemon whose runtime directory was removed never exits and refuses SIGTERM

| Field | Record |
| --- | --- |
| Found | 2026-12-09. Fifty-seven Rust daemons of test runs were still running, the oldest four days old, and none stopped on SIGTERM. The port had copied the behavior: a recording of the original on 2026-12-10 (`crates/felan-daemon-bin/tests/shutdown/original.json`) shows the same in the cases `remove_runtime_idle` and `term_after_runtime_removal`. |
| Where | `felan-daemon`, original `apps/daemon/src/daemon/lifecycle.ts` and `ownership.ts` |
| Symptom | After its runtime directory is removed an idle daemon keeps running. No client can reach it, because the socket is gone. SIGTERM writes "Daemon shutdown is blocked." and the daemon stays. Only SIGKILL ends it. |
| Cause | Losing ownership blocks the daemon, and a blocked daemon refuses the drain that SIGTERM asks for, so that it never writes to a store it may no longer own. That holds for a replaced directory. For a removed one the claims it keeps are locks on unlinked files, which protect nothing. |
| Fix | Not fixed in the original. The Rust daemon of an isolated or trial target exits in that case since `0fd92fa7` (I-033). |
| Held by | The tests `remove_runtime_idle`, `term_after_runtime_removal` and `remove_fixture_and_coordinator_idle` of `crates/felan-daemon-bin/tests/shutdown.rs`. |

### T-016 A finished subagent has the tools it was denied when it is prompted again

| Field | Record |
| --- | --- |
| Found | 2026-12-10. Unit K40, while recording what the original does with a restored child session. |
| Where | `felan-daemon`, original `apps/daemon/src/daemon/executions.ts` |
| Symptom | A reviewer subagent runs without the tools its type excludes, 23 of 27 in the recorded case. After its execution has finished, a prompt sent to its session, at once or after a restart, has all 27, with the shell and the patch tool. |
| Cause | The original applies the exclusions when the execution starts (near line 280) and restores the previous set when it ends (near line 325). Nothing keeps them for the session afterwards. `allowChildren: false` is checked when a child is spawned and removes no tool. |
| Fix | Not fixed in the original. The Rust daemon does the same since `9a9ff208`, so that the two agree. |
| Held by | The case `reviewer-finished-after-tool` of `migration/session-cases/k40` records it: 23 tools on the first request, 27 after reopening. |

### T-017 The tree shows a range that ends before it starts for a `read` with a null limit

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The store check on a copy of the user's store: the titles of 33 tool results in the tree of 14 sessions differ between the daemons. |
| Where | `felan-daemon`, original `apps/daemon/src/daemon/tree.ts` near lines 109 to 115 |
| Symptom | A `read` call with `offset: 14` and `limit: null` has the title `read: <file>:14-13`. One with the offset as the string `"200"` and a limit of 560 has `read: <file>:200-200559`. |
| Cause | The title is built with `start + limit - 1` on the arguments as the model sent them, with no check of their type. `14 + null - 1` is 13, and `"200" + 560 - 1` is 200559. |
| Fix | Not fixed in the original. The Rust daemon takes an offset or limit that is no integer as absent and shows `read: <file>:14` and `read: <file>:1` (I-036). |
| Held by | nothing. |

### T-018 A background job's record is rewritten in place and can be read empty

| Field | Record |
| --- | --- |
| Found | 2026-12-11. A recorded case timed out once in a gate and once in sixteen runs on both daemons. At the failure the job's `info.json` had 0 bytes. |
| Where | `felan-ext-background-bash` and the process adapter, original `packages/ext-background-bash` and `apps/felan/src/providers/process-adapter.ts` |
| Symptom | When the daemon is killed while it rewrites a job's record, the record is left empty. After the restart the job cannot be read (`Invalid background job record.`), its finish notice is never delivered and stays owed, and the session's run stays interrupted. A read that overlaps a write sees the same for a moment. |
| Cause | The record is truncated and written again in the same file. Nothing writes a new file and renames it over the old one. |
| Fix | Not fixed in the original. In the Rust port in two parts. `604dd7be` (unit K47): the shell that launches a job and the job's runner publish `completion.json`, the heartbeat and the first `info.json` by writing a new file beside the target and renaming it. `b857bb21` (unit K47b): the daemon's own rewrites of `info.json` and `completion.json` go through a new write of the runtime's storage, `replace_file`, which renames a whole new file over the old one. A store the Rust daemon wrote is read by the original, with both records equal byte for byte. |
| Held by | A test in `crates/felan-ext-background-bash/src/foreground.rs` that rewrites a record 3,000 times beside a reader, and `crates/felan-runtime/tests/storage_replace.rs`. The recorder of `migration/session-cases/k45` still waits for the record (C-049), because the original needs it. |

### T-019 Removing an emptied savings writer can delete a generation written in between

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K46b, porting the cleanup of the savings store. |
| Where | Original `apps/felan/src/providers/savings.ts`, in the Rust port `crates/felan-daemon/src/provider/usage.rs` |
| Symptom | A savings record of a writer that becomes active again during a compaction can be lost. Not observed; read from the code. |
| Cause | The original lists the writer's directory and, if the listing is empty, removes the directory recursively. A generation written between the two steps goes with it. |
| Fix | Not fixed in the original. The Rust port removes the directory with a removal that fails on a directory that is not empty (`a76ebfa6`). |
| Held by | The test `removing_writer_directory_keeps_a_new_generation`. |

### T-020 After an accepted steer the agent navigator shows `Session unavailable (running).`

| Field | Record |
| --- | --- |
| Found | 2026-12-16, in a parallel full run, as a difference of the tmux scenario `k6-subagent-steer` (C-070). Read from the code and confirmed with a probe of the built original on 2026-12-17 by the unit V18. |
| Where | Original `apps/felan/src/client/agent-host.ts:93`, shown by `apps/felan/src/subagents/agent-navigator.ts:513` and `:537`. In the Rust port `crates/felan-tui-agents/src/navigator.rs`. |
| Symptom | A user steers a running subagent in the navigator. Under `Message sent to general.` the child's transcript is replaced by `Session unavailable (running).` until the child's next update arrives. With a child that has not sent its first request yet, that can last. The message was delivered. |
| Cause | `steer` stores the record that the daemon returned in place of the one the client held, without the client's own fields (the activity and the projection of the child's session), and then redraws. Stopping a child, the line above it, reconciles first. |
| Fix | Not fixed in the original. The smallest change there: update the views after the record is stored (`this.updateViews()` in place of `this.emit()`), or pass the record held before as the second argument of `viewRecord`. The Rust client keeps the record it holds and changes only the status line, so it does not show the line (I-048). |
| Held by | Nothing. A scenario needs a way to hold a child before its first request, which the comparison's provider does not have: it counts a request before it applies a gate. |

## Defects of comparison tools, fixtures and recordings

False matches come first. The other entries follow by date.

### C-001 False match: the entire hello operation list was ignored

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The packaged-host catalog narrowed the rule in `68e1ef2b`. |
| Where | `session-compare` |
| Symptom | Earlier matches with the `advertised-operations` rule did not establish equality of any operation names or their order. The packaged-host checks repeated the comparison with only three remote names excluded, and K9 reran the comparison with no exclusion (`migration/MAP.md:253-254,288-290`). |
| Cause | The rule replaced the full list even though only `session.remote`, `remote.status` and `remote.configure` were known omissions. |
| Fix | `68e1ef2b`, `8d1e042e` |
| Held by | `declared differences hide only the declared values` and `packaged-catalog`. |

### C-002 False match: the live PTY smoke passed on TypeScript because it ran slower

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The coordinating session reran the failing live process check, `migration/tools/linux-check/RESULTS.md:112-114`. |
| Where | `session-compare` |
| Symptom | The old TypeScript passes, 3 of 3 in the repeated check, did not establish that the tool waited for the child to print. Rust failed 6 of 6 for the same unchecked wait. Only that live test was affected, not the 168 recordings. The corrected live tests passed 3 of 3 Rust rounds and 2 of 2 TypeScript rounds (`eecf5357`). |
| Cause | A list request established registration, not output readiness. The test read the process immediately. It now waits for a marker from the scripted child before reading. |
| Fix | `eecf5357` |
| Held by | `list, read, write and stop the same live background PTY`. |

### C-003 False match: the Linux check reused a daemon built from older sources

| Field | Record |
| --- | --- |
| Found | 2026-12-05. A later compile picked up an old sibling crate, per `4599dae9` and `migration/HANDOFF.md:74`. |
| Where | `linux-check` |
| Symptom | The Rust and Linux pair columns of the first and second 198-case worktree runs did not establish parity for the source under test, including the second run's 198 of 198. The standalone TypeScript column was not invalidated. The corrected third run rebuilt all crates and matched 199 of 199 on both daemons and between them (`migration/tools/linux-check/RESULTS.md:150-177`). |
| Cause | A clean clone built into the shared cache. The snapshot copy preserved older source file times in the worktree, so Cargo reused `felan-engine` and `felan-daemon`. The fix timestamps copied content when the cache first sees it. |
| Fix | `4599dae9` |
| Held by | The third full Linux comparison in `migration/tools/linux-check/RESULTS.md:175-179` repeated the affected check. No automatic check for stale cache entries was found. |

### C-004 Powerline frame recordings depended on background refresh timing

| Field | Record |
| --- | --- |
| Found | 2026-12-02. The multi-extension comparison in `dd6a1184` and `d232a199`. See also `migration/MAP.md:440-444` and I-015. |
| Where | `session-compare` |
| Symptom | The same screen could yield a different sequence of footer frames, so the frame comparison could fail without a visible difference. |
| Cause | Background Powerline refreshes ran at different times relative to attach and flush. The fixes separated stable frame comparisons from the footer screen comparisons. |
| Fix | `dd6a1184`, `d232a199` |
| Held by | The Powerline footer is checked in tmux, including `ask-user`. No frame-level footer comparison is expected under I-015. |

### C-005 The setup recording used the machine's installed commands

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The setup checkpoint in `049ff9cd` recorded the environment dependency. |
| Where | `session-compare` |
| Symptom | The same setup could show a different dependency result than the `setup-api-key` recording on another machine. |
| Cause | The scenario inherited the recording machine's `PATH` instead of supplying the commands consistently. |
| Fix | `9539bba1` |
| Held by | `setup-api-key` on `k7b` and `fixture tools replace the inherited PATH`. |

### C-006 The loopback Responses fixture lost a title request

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The 18-extension tmux comparison passed 43 of 44. The loopback provider closed the connection for either daemon (`migration/MAP.md:422`). |
| Where | `session-compare` |
| Symptom | The comparison failed before it could compare the model reply on either side. |
| Cause | The scripted Responses provider's title-request handling was incomplete. The fixture checked `messages` and `instructions` for its title prefix, but not the system message in Responses `input`. |
| Fix | `9539bba1` |
| Held by | nothing specific to the title request on the loopback Responses route was confirmed. |

### C-007 The child row and the parent message row did not have a fixed write order

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The TypeScript daemon failed its own `execution-child-tool` recording in `9dae3b55`. See `migration/MAP.md:389` for the intermittent observation. |
| Where | `session-compare` |
| Symptom | A control store could fail comparison even though it held the same two rows. |
| Cause | The tool call wrote the child row while the 25 ms projection timer could write the parent row first. ADR-028 allows only this particular adjacent swap. |
| Fix | `9dae3b55` |
| Held by | `a child session row and the row of its parent's streamed message compare in either write order`. |

### C-008 Memory coordinator tests read the outcome before publication completed

| Field | Record |
| --- | --- |
| Found | 2026-12-03. `coordinator_retries_external_writer_lease_like_typescript` failed in 5 of 12 runs. A related Linux oracle later found `null` where the recording expected `success` (`migration/tools/linux-check/RESULTS.md:58-60`). |
| Where | `felan-ext-memory` tests |
| Symptom | The retry, coordinator or scheduler check could report an unsuccessful run before the outcome was written. |
| Cause | The tests waited for the state file or pending checkpoints, not the outcome written afterward. The fixes retain the assertions and wait for both facts. |
| Fix | `c0507dfa`, `2810faf9` |
| Held by | `coordinator_retries_external_writer_lease_like_typescript` and `recorded_coordinator_cases_match_live_typescript`. |

### C-009 Memory made idle and the final flush arrive in either order

| Field | Record |
| --- | --- |
| Found | 2026-12-03. TypeScript failed two of 32 `k8` recordings in one pass (`72da7b74`). |
| Where | `session-compare` |
| Symptom | A run with the memory extension could fail its own reference because two final frames changed order. |
| Cause | Checkpoint recording before the idle frame can take about as long as the projection timer. ADR-029 allows that order on hosts with memory. |
| Fix | `72da7b74` |
| Held by | `with memory loaded, a run's idle frame and its last flush compare in either order`. |

### C-010 The OAuth callback test released a port before using it

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The fixing commit `3ee06cf6` describes the race but does not name a failed run. |
| Where | `felan-daemon` tests |
| Symptom | A test could fail to start its callback listener if another process took the port first. |
| Cause | The test found a port and released it before the callback registry bound it. It now passes the registry an already bound listener. |
| Fix | `3ee06cf6` |
| Held by | `oauth_setup_through_daemon_ipc` uses the reserved listener. |

### C-011 The tmux driver sent keys before the client attached

| Field | Record |
| --- | --- |
| Found | 2026-12-03. The packaged-host runs in `c8030003` and `migration/MAP.md:270-271`. |
| Where | `tui-compare` |
| Symptom | The TypeScript client could show built-in commands only, or the daemon could report work with no attachment, when the comparison sent its input. |
| Cause | The readiness check used a session row and a settled screen. The row exists before attach. It now asks the daemon about attachments and work, and avoids treating the loading footer as settled. |
| Fix | `c8030003` |
| Held by | `slash-list` in tmux exercises the startup timing. |

### C-012 Pending-tool checkpoints sampled different footer refreshes

| Field | Record |
| --- | --- |
| Found | 2026-12-04. A `restart-question` run in five showed another context count, as `ask-user` had. `prewalk-review` later showed the same class of failure (`migration/MAP.md:272-293`, `fbe9a092`). |
| Where | `tui-compare` |
| Symptom | Two equivalent screens could differ at the checkpoint by having `ctx 15` on one and `ctx 11k` on the other. |
| Cause | The git or savings work could update the footer before or after a quick tool call. The ask and restart scenarios delayed their replies. The Prewalk review waits for the estimate and savings result before releasing the call. |
| Fix | `68e1ef2b`, `912d592c`, `fbe9a092` |
| Held by | `ask-user`, `restart-question` and the three `prewalk-review` tmux scenarios. |

### C-013 The platform comparison treated the machine's hostname as fixed

| Field | Record |
| --- | --- |
| Found | 2026-12-04. Both daemons failed six of seven `k9` cases after the same machine's hostname changed (`cc9e4b61`). |
| Where | `session-compare` |
| Symptom | Pairing, token or registration requests failed comparison with otherwise equal fixture data. |
| Cause | The recordings had kept the machine's hostname as a literal field. The normalizer now tokens only that hostname field. |
| Fix | `cc9e4b61` |
| Held by | The `k9` platform scenarios, including `remote-configure`. |

### C-014 Native ACP capture relied on the client to report its own frames

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The Rust ACP port in `dae1e34e` replaced this path. No earlier false Rust-client match is identified. |
| Where | `acp-compare` |
| Symptom | A native-daemon comparison could observe client-side output rather than the frames actually received by the daemon. A Rust client without the reporting hook did not produce the artifact. |
| Cause | The old path used an outgoing TypeScript hook or expected `FELAN_ACP_COMPARE_FRAMES` from a Rust client. The daemon-side tap now records the input independently of the client. |
| Fix | `dae1e34e` |
| Held by | The ACP client comparisons on the native daemon and `native capture reassembles frames by connection and refuses incomplete records` in the shared tap's CLI suite. |

### C-015 The Linux comparison image used a different or missing ripgrep

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The first container parity run, `migration/tools/linux-check/RESULTS.md:18`. |
| Where | `linux-check` |
| Symptom | The tool fixture returned `spawn rg ENOENT`, and the first attempt at adding ripgrep still returned a differently formatted invalid-regex result. |
| Cause | The image did not include `rg`, and the Debian version was different from the recording version. The final image uses ripgrep 14.1.1 with PCRE2. |
| Fix | `96009d7c` |
| Held by | `pi_fixture_matrix` in `felan-tools`. |

### C-016 The amd64 smoke image lacked the runtime TLS library

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The amd64 cross-build smoke check, `migration/tools/linux-check/RESULTS.md:50-54`. |
| Where | `linux-check` |
| Symptom | The binary could not run in the smoke image despite a successful cross-build. |
| Cause | The Debian slim smoke image lacked `libssl3`. The fixed image supplies it. |
| Fix | `96009d7c` |
| Held by | The amd64 smoke step checks the expected refusal and that no runtime or coordinator directory is created. |

### C-017 Google adapter recordings hardcoded the recording platform in the user agent

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The arm64 Linux container first found the operating system mismatch in 517 cases. The Linux x64 workflow caught the architecture in 517 cases the next day (`migration/tools/linux-check/RESULTS.md:16`, `6651754e`). |
| Where | `felan-models-google` tests |
| Symptom | The same request failed comparison on Linux because the header expected `darwin`, then failed on x64 because it still expected `arm64`. |
| Cause | The replay assumed the recording machine's OS and architecture. The two fixes derive those parts from the running platform and still compare the rest of the header. |
| Fix | `2810faf9`, `6651754e` |
| Held by | `matrix::replay` in `felan-models-google`. |

### C-018 The memory processing oracle started the next run too soon

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The first Linux container run read `processing` where `control-active` expected `idle` (`migration/tools/linux-check/RESULTS.md:17`). |
| Where | `felan-ext-memory` tests |
| Symptom | The TypeScript oracle could disagree with its own recording before comparing Rust. |
| Cause | The second run could become active before the first run's final status was read. The fixture takes that status before it allows the next run to start. |
| Fix | `2810faf9` |
| Held by | `recorded_processing_cases_match_live_typescript`. |

### C-019 The ACP comparison expected an exact count of login polls

| Field | Record |
| --- | --- |
| Found | 2026-12-04. Three rounds of TypeScript recording under load and the `login-cancel-api-key` difference in `e04b257f` and `88ff3c73`. |
| Where | `acp-compare` |
| Symptom | An exchange failed because one build sent a different number of consecutive reads of the setup job. |
| Cause | A client polls every 500 ms, and the number that fit before an answer varies. The Rust daemon also reports cancellation without waiting for a worker process. ADR-036 checks that a run of reads occurs where expected, not its length. |
| Fix | `88ff3c73` |
| Held by | `login-cancel-api-key` and the terminal login exchange cases. |

### C-020 The readiness probe could lock the control store before the daemon was ready

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The packaged tmux `m3-task-detail` failure and two client benchmark failures in about 440 observations (`a13f0dc9`, `9114f26f`). |
| Where | `tui-compare` and `client-perf` |
| Symptom | Either daemon could fail to start with `Control state could not be read (ERR_SQLITE_ERROR)` while the comparison waited for readiness. |
| Cause | The readiness probe opened SQLite before the daemon switched the new store to WAL. It now waits for the WAL marker in the file header without taking a database lock. |
| Fix | `6c203815`, `9114f26f` |
| Held by | `m3-task-detail` in tmux and the 40-workload benchmark smoke repetition. No focused race test was found. |

### C-021 The CLI comparison ran an unsupported JavaScript extension case on a native daemon

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The native CLI run reached 151 of 152 because of `tui-extension-local` (`f806f8af`, `055de0fd`). |
| Where | `cli-compare` |
| Symptom | Either client could fail that case with the native daemon. This could not distinguish the clients or test a product behavior covered by the native port. |
| Cause | The scenario required user-loaded JavaScript, an intentional omission in I-002. The tool now reports it as skipped on the native daemon. |
| Fix | `055de0fd` |
| Held by | `tui-extension-local` and its explicitly reported native-daemon skip. |

### C-022 Session recordings treated machine-derived values as protocol differences

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The first Linux check differed from macOS in 145 of 147 cases on both daemons (`96009d7c` and `migration/tools/linux-check/RESULTS.md:36`). |
| Where | `session-compare` |
| Symptom | Equivalent runs disagreed on paths, the user ID and values derived from the fixture, including digests, request sizes and attach context estimates. A llama.cpp source path also failed when TypeScript ran in a different checkout. |
| Cause | The comparator required recording-machine values. It now verifies the captured input and its derived value before replacing paths, IDs and dependent values. The last context estimate and stalled Codex fallback size cases are documented in `migration/tools/linux-check/RESULTS.md:138-142`. |
| Fix | `7d9d00a8`, `e41768f8` |
| Held by | `only the fixture principal and path-derived namespace get identity tokens`, `only the verified Codex fallback request size follows the portable provider body`, `Powerline path-dependent context requires the exact startup transcript and all five raw values`, and `the llama rule compares only the built-in command source in snapshot and update catalogs`. |

### C-023 Session fixture steps crossed the projection flush without waiting for events

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The Linux and load comparisons in `7bdd90eb` and `eecf5357`. Later load runs and the reorganization found more cases (`5d198233`, `migration/tools/linux-check/RESULTS.md:140,146,148`). |
| Where | `session-compare` |
| Symptom | The two daemons could fail a recording or their own reference when the same tool result, reply or authorization appeared in a different batch. |
| Cause | The fixtures released scripted events, advanced client steps or cancelled work before the relevant frame arrived. They now wait for the relevant frame or held request. Early Codex gates also held content but not the headers that start the assistant event. |
| Fix | `1d00fec5`, `97b5c92b`, `7bdd90eb`, `eecf5357`, `5d198233`, `e41768f8` |
| Held by | The re-recorded cases, including `codex-websocket-tool`, `codex-startup-memory`, `web-search`, `mcp-oauth-denied`, `compact-threshold` and `subagent-max-depth`. |

### C-024 The client benchmark reported the PTY helper exit status as the client's

| Field | Record |
| --- | --- |
| Found | 2026-12-04. Two apparent clean exits during the benchmark were traced to the readiness race in `9114f26f`. |
| Where | `client-perf` |
| Symptom | A client that ended early with status 1 looked like it had quit successfully with status 0. |
| Cause | The report used the PTY helper's exit status. It now reports the child's status or signal separately. |
| Fix | `9114f26f` |
| Held by | `a client that ends early is reported with its own status, not the helper's`. |

### C-025 Linux Chrome warnings were compared against macOS wording

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The container follow-up in `eecf5357`. |
| Where | `session-compare` |
| Symptom | The same browser ownership check failed comparison because each OS used its own warning sentence. |
| Cause | The normalizer treated the recorded platform's warning as literal text. It now checks the message exact to each capture platform before using a token. |
| Fix | `eecf5357` |
| Held by | `Chrome ownership warnings only compare equal for the capture platform and warning field`. |

### C-026 An interrupted session comparison left the fixture shell running

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The coordinating session found an `s03` shell still looping about half an hour after interruption (`migration/tools/linux-check/RESULTS.md:114`). |
| Where | `session-compare` |
| Symptom | A scripted tool command stayed alive after its comparison had ended. |
| Cause | Cleanup did not close a detached command still waiting for the fixture's release file. |
| Fix | `eecf5357` |
| Held by | `cleanup ends a detached command that still waits under the fixture`. |

### C-027 The daemon OAuth test depended on the public catalog being reachable

| Field | Record |
| --- | --- |
| Found | 2026-12-04. The Linux container reproduced the setup warning, then macOS reproduced it with outbound internet blocked (`ed5b2345`). |
| Where | `felan-daemon` tests |
| Symptom | A scripted Anthropic login could fail its expected status on an offline machine even though the authentication steps worked. |
| Cause | The new post-login catalog refresh reached the public model catalog. The test now sets `PI_OFFLINE`, with separate refresh checks using loopback. |
| Fix | `ed5b2345` |
| Held by | `oauth_setup_through_daemon_ipc` and the separate `catalog-refresh-failure` case. |

### C-028 The paced stream benchmark mostly measured its scripted provider's timers

| Field | Record |
| --- | --- |
| Found | 2026-12-04. PF1 and the quiet-machine comparison in `e2106ce0` and `7b0cf099`. |
| Where | `perf-compare` |
| Symptom | A lower daemon CPU load could look like slower stream throughput in wall time, even when provider-to-wire latency was unchanged. |
| Cause | The fixture slept 1 ms every 64 deltas. Those timers took longer in the more idle Node process. The comparison added an unpaced benchmark without removing the paced measurements. |
| Fix | `7b0cf099` |
| Held by | `stream.long` and `stream.burst` measure the reply with and without fixture pacing. |

### C-029 The child-close recording required one frame order the original did not always reproduce

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The TypeScript daemon missed its own recording in 1 of 10 runs (`bfe4f088`). |
| Where | `session-compare` |
| Symptom | The draft `close-child-question` case reported a frame-order difference, although its transcripts matched and TypeScript could show the same order. |
| Cause | The root can publish a branch change while it waits on child shutdown. The recorder removed the unstable case from the active list and kept the draft. This does not resolve other child-close differences. |
| Fix | `bfe4f088` |
| Held by | nothing. The draft is not an active check. |

### C-030 The agent rail checkpoint raced the memory status update

| Field | Record |
| --- | --- |
| Found | 2026-12-05. `k6-subagent-complete` failed once in 26 rounds under a build on each daemon configuration (`56ff14b4`). |
| Where | `tui-compare` |
| Symptom | The rail compared against a working indicator or an empty row instead of a border on one side. |
| Cause | The checkpoint could be taken before `Memory: 1 pending` moved the editor's top border, or before the work indicator cleared. It now waits for both. |
| Fix | `56ff14b4` |
| Held by | `k6-subagent-complete` in tmux. |

### C-031 The live process tests selected the idle wait by step number

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The three tests timed out on both daemons after `5d198233` moved the steps (`77601e74`). |
| Where | `session-compare` |
| Symptom | All three live process checks waited for a tool message a second time instead of waiting for idle. |
| Cause | They assumed the sixth step of `s02` was the idle wait. They now find it by the event it matches. |
| Fix | `77601e74` |
| Held by | The three checks in `migration/tools/session-compare/live-process.test.mjs`. |

### C-032 The CLI dependency case terminated the client before attach

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The trial verification missed one CLI case on the native daemon (`60d8afe8`, `3414e89c`). |
| Where | `cli-compare` |
| Symptom | Otherwise equivalent runs captured a different set of attach and detach frames. |
| Cause | The case sent `SIGTERM` when it saw the greeting, which either client can draw before attach. It now waits for the verbose notice after the attach reply. |
| Fix | `3414e89c` |
| Held by | `tui-dependency-defer`, re-recorded twice with the same seven frames. |

### C-033 CLI cleanup treated a group of already exited members as still running

| Field | Record |
| --- | --- |
| Found | 2026-12-05. `9539ff50` reproduced `EPERM` on macOS with an exited child its parent had not yet reaped. |
| Where | `cli-compare` |
| Symptom | Fixture cleanup could report `kill EPERM` although all remaining members of the group had already exited. |
| Cause | macOS returns `EPERM`, not `ESRCH`, in that case. The tool now verifies that only exited members remain before accepting the result. |
| Fix | `9539ff50` |
| Held by | nothing specific to an all-exited group was confirmed. The separate repeated-signal defect is recorded below. |

### C-034 The codemode comparator left some elapsed times literal

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The `k15` comparison follow-up in `d83df174`. |
| Where | `session-compare` |
| Symptom | Two otherwise equivalent runs could compare differently on elapsed fields or tool result timing text. |
| Cause | The normalizer recognized integer `durationMs` values only and did not recognize the tool's wall-time sentence. The fix treats the nonnegative fractional duration the same and normalizes only the relevant result text. |
| Fix | `d83df174` |
| Held by | `durationMs normalizes nonnegative integers and fractions to the same token` and `only codemode result text gets a wall time token across artifacts`. |

### C-035 CLI cleanup signalled the same group more than once

| Field | Record |
| --- | --- |
| Found | 2026-12-05. A failed full run listed two members as exiting (`fa93d754`). |
| Where | `cli-compare` |
| Symptom | The comparison could end with `kill EPERM` and mark a product case failed after it had already run. |
| Cause | The wrapper and daemon could share one group, but the tool signalled once per member. macOS could refuse the second signal while the first was ending the group. |
| Fix | `fa93d754` |
| Held by | `fixture cleanup signals each group once, even when the process list repeats it`. |

### C-036 Setup recordings sampled before the login worker was ready

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The Linux TypeScript comparison did not save `catalog-refresh-agent-offline` (`migration/tools/linux-check/RESULTS.md:134`). |
| Where | `session-compare` |
| Symptom | The expected authentication prompt was not there when the case sampled the setup job. |
| Cause | The job still reported `running`. TypeScript only publishes the prompt state in a `host.setup.read` response, so the case now samples until it reaches the expected nonpending state. |
| Fix | `e41768f8` |
| Held by | `catalog-refresh-agent-offline`, `catalog-refresh-login`, `catalog-refresh-failure` and `catalog-refresh-offline` on `k7b`. |

### C-037 The shell fixture assumed two clock reads always landed apart

| Field | Record |
| --- | --- |
| Found | 2026-12-05. The `m1/process-control` difference on Linux (`migration/tools/linux-check/RESULTS.md:101,136`). |
| Where | `session-compare` |
| Symptom | The same shell launch could fail comparison because its pending and started times fell in one millisecond. |
| Cause | The clock rule assumed different timestamps. It now allows the Linux timestamps to coincide for the same verified launch and still checks the later values. |
| Fix | `e41768f8` |
| Held by | `Linux foreground shell launch times allow a same-millisecond pending and started phase`. |

### C-038 The llama.cpp capture ended before the updated catalog could arrive

| Field | Record |
| --- | --- |
| Found | 2026-12-05. Three `k16` cases ended on `run.updated` in Linux, `migration/tools/linux-check/RESULTS.md:144`. |
| Where | `session-compare` |
| Symptom | A successful or failed management command seemed to leave the catalog unchanged on one side of the comparison. |
| Cause | The driver closed after idle. The daemon could still have a catalog projection queued. The cases now wait for `catalog.updated`. |
| Fix | `e41768f8` |
| Held by | `llama-management-refused`, `llama-management-success` and `llama-refresh-failure` on `k16`. |

### C-039 Codemode scenarios depended on script engine startup time

| Field | Record |
| --- | --- |
| Found | 2026-12-05. `codemode-nested-read` differed in three of three native runs in `d83df174`; I-030 records why. |
| Where | `session-compare` |
| Symptom | An equivalent nested call could land in another projection batch, which changed frame order or whether progress merged into the first frame. |
| Cause | The Rust engine started within 25 ms, while the original took about 90 ms. The fixtures now hold capacity until the assistant branch update and release the last nested call separately. |
| Fix | `9c8adbdb` |
| Held by | `codemode-nested-read`, `codemode-nested-bash` and `codemode-only` on `k15`. |

### C-040 One daemon that exited at startup failed every later case of a session comparison

| Field | Record |
| --- | --- |
| Found | 2026-12-06. After main was merged, the Rust daemon refused the default host, which names an extension it did not have yet. The comparison of host `packaged` reported `kill EPERM` for the first case and `EEXIST: file already exists, mkdir '/private/tmp/felan-session-compare-m1'` for the ten others. |
| Where | `session-compare` |
| Symptom | A false failure for every case after the first, and no word on why the first failed. The same defect had been fixed in the command-line comparison as X13. |
| Cause | The cleanup signals the daemon's process group. A daemon that exited by itself and is not reaped yet leaves a group of zombies, which macOS refuses to signal with `EPERM`. The cleanup treated only `ESRCH` as gone, threw, and left the fixture directory behind. |
| Fix | The commit that adds this entry. A group whose members are all zombies counts as gone, and any other refusal names the members of the group. |
| Held by | nothing. Checked by hand: the three cases now each report `Daemon closed before readiness.` |

### C-041 The rename scenario typed in front of a name that is now behind the cursor

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The tmux catalogs k4 and packaged after the merge of main: `session-rename` timed out for both clients, while its three screens still matched between them. |
| Where | `tui-compare` |
| Symptom | A false failure. On hosts with the session title extension the name input starts with the generated title. The scenario typed the new name and waited for `Session name set: Renamed note`. |
| Cause | Pi 1.8.0 puts the cursor behind a prefilled value, where 1.7.0 left it in front, so the typed text was appended to the old title. Both clients follow that. The scenario now removes the old name first. |
| Fix | The commit that adds this entry. |
| Held by | `session-rename` itself, on the three catalogs and both daemons. |

### C-042 The session create workload timed the first run of a new fixture script

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The unit that was to make session start faster measured where the time went before it changed anything. |
| Where | `perf-compare` |
| Symptom | A wrong measurement, for both builds. Session create on the packaged host was reported as 185 ms for the Rust daemon and 238 ms for the TypeScript daemon. The audit of what compatibility costs called it the largest cost left, and the user approved an incompatibility to remove it. |
| Cause | Each trial creates a new `git` stub script. On macOS the first run of a new script under the sandbox takes 123 to 144 ms, and the memory extension runs `git` when a session starts. An installation with git installed does not pay that. With the stub run once first, the same binaries take 42 ms and 96 ms. |
| Fix | The commit that adds this entry. The tool runs the stub once before it starts a daemon. Earlier reports keep their numbers and are superseded by the next run (ADR-041). |
| Held by | nothing. `migration/tools/perf-compare/startup.mjs` measures both ways. |

### C-043 The live Powerline oracle broke with main and one gate did not notice

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The final verification ran the whole workspace with the migration feature for the first time after the merge of main. |
| Where | `felan-ext-powerline` tests |
| Symptom | `tests::live_node_oracle` failed: the original's extension threw `Cannot read properties of undefined (reading 'id')`. The test runs the original under Node and compares it with the recording. |
| Cause | Main's `b644dff8` made the extension read the lineage of the current session from the sessions service, and the oracle's stand-in for that service had none. The unit that ported the change updated the Rust stand-in and ran the tests without the migration feature, where this test is ignored. The coordinating session's gate for that unit ran the feature in a copy of the tree and counted the failure among the known failures of that copy. |
| Fix | The commit that adds this entry. The stand-in reports a root session, and the recording matches again. The verification script now runs lint and tests with the migration feature. |
| Held by | `live_node_oracle`, in every run of `migration/tools/verify/run.sh`. A recorded case for a child session is still missing: the child rule is held by a Rust test only. |

### C-044 The packaging smoke test compared against the version of the earlier build

| Field | Record |
| --- | --- |
| Found | 2026-12-06. The package stage of the final verification after the merge of main. |
| Where | `packaging` |
| Symptom | A false failure: the installed Rust package printed 0.42.2 and the recorded reference had 0.41.1. |
| Cause | `packaging/reference.json` is a recording of the original's command line, and it was not recorded again with the other references. The verification script also packed with a fixed version. |
| Fix | The commit that adds this entry. The reference is recorded from the merged build, and the script takes the version from the original's manifest. |
| Held by | The package stage of `migration/tools/verify/run.sh`. |

### C-045 Recording again put the home directory and the host name back into the references

| Field | Record |
| --- | --- |
| Found | 2026-12-09. A check of what a push would publish, before pushing the commits of the sync with main. |
| Where | `session-compare` |
| Symptom | 210 `fixture.json` files held the absolute path of the checkout, and seven recordings of platform requests held the machine's host name. Both had been taken out of the tree before the first push on 2026-12-05. Thirty unit prompts named the worktree by its absolute path. |
| Cause | The recorder wrote the checkout into every `fixture.json`, a field added for the Linux check after the first cleanup, and stored platform requests as the daemon sent them. The cleanup of 2026-12-05 had changed the files and not the recorder, so recording every reference again for the sync brought both back. The script that builds unit prompts wrote the path in place of the template's placeholder. |
| Fix | `b5b02a11`. The recorder leaves the checkout out when it is the legacy one, which the comparator assumes, and stores the neutral host name `felan-host.test`. The files were changed to match. |
| Held by | The `tools` stage of `migration/tools/verify/run.sh` prints how many tracked files name the home directory or the machine; ten are known and listed in its README. |

### C-046 Two new scenarios waited for rows that only the original host has

| Field | Record |
| --- | --- |
| Found | 2026-12-09. The full verification on `8a63903e`, the first run of the scenarios of unit V13 on the K4 host and the packaged host. |
| Where | `tui-compare` |
| Symptom | `v13-session-tree-views` and `v13-mouse-input` failed on the two larger hosts, in both clients alike: every checkpoint matched and the scenarios' own waits timed out. |
| Cause | The two scenarios wait for text at fixed rows and send mouse events to fixed cells. The larger hosts add entries to the tree and lines to the footer. The unit ran its scenarios on the original host only, and its file put them into the list of every host. |
| Fix | `9ab5ebf2`. The catalog has a list for the original host, and the two scenarios are in it. |
| Held by | The catalog test of `migration/tools/tui-compare/compare.test.mjs` and the three catalogs of the verification. |

### C-047 Tests left the daemons they started running

| Field | Record |
| --- | --- |
| Found | 2026-12-09. A tmux run stalled, and `ps` showed 57 daemons with `--internal-daemon` and directories `/private/tmp/t1-*`, the prefix of `crates/felan-cli/tests/trial.rs`. They held 310 MiB together. |
| Where | `felan-cli`, `felan-client` (tests) |
| Symptom | Every run of the trial tests left its detached daemons behind, and their directories were removed under them (T-015), so they could not be stopped with SIGTERM either. |
| Cause | The cleanup of a test ran a `stop --force` command from `Drop` and ignored its result. Some of these commands lacked the environment of the test and addressed no daemon. Two tests of `felan-client` stopped their daemon only on the path without a failure. |
| Fix | `0fd92fa7`. A guard (`crates/felan-cli/tests/daemon_guard`) finds the daemon by the test's executable, launch arguments and exact directory, sends SIGTERM, waits, sends SIGKILL to what is left, and fails the test when a process remains. |
| Held by | The guard itself: six tests use it, and a test whose daemon survives fails. Checked once with a test made to panic. |

### C-048 The store check compared two runs that started ten hours apart

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The Rust run on the copy removed 49 rows of finished processes at start where the same build had removed 26 a day earlier, and the original 18. |
| Where | `migration/tools/store-copy` |
| Symptom | The report counted rows that one daemon removed and the other kept as a difference of the daemons (unit K43), and with them the process lists of 258 attachment snapshots, the message identifiers of six sessions and about 100 projection rows on each side. |
| Cause | Both daemons remove finished process rows and message rows seven days after their last update, when they start. With `--take` the tool compares a new run with a kept one, here ten hours older, and the rows that turned seven days old in between are gone in the later run only. Every one of the 31 rows was between six and seven days old. |
| Fix | In the commit after `cef5fcd4`: each run records when it started, and the report says so when two compared runs started more than half an hour apart. The rows that expired in between are not listed one by one; the two daemons are started back to back for figures that count. |
| Held by | A test of the report in `migration/tools/store-copy/store-copy.test.mjs`. |

### C-049 The recorder of the K45 cases killed the daemon while it wrote a job's record

| Field | Record |
| --- | --- |
| Found | 2026-12-11. The combined gate of two units: `finish-notice-unreachable` timed out once. Alone it passed 40 of 40. |
| Where | `migration/session-cases/k45/record.mjs` |
| Symptom | The two cases with a finished background job failed about once in sixteen runs when they ran one after the other, on the original as on the Rust daemon. The message named a timeout and held no diagnostics. |
| Cause | The recorder killed the first daemon as soon as the control store showed the job as exited, which can fall into the rewrite of the job's record (T-018). And it built the text of a timeout before it waited, so the daemon's output in it was always empty. |
| Fix | `c67986d8`. The recorder waits until every job record is valid and has stopped changing, and builds the message when the time is up, with the runs, the process rows and the state of each job file. |
| Held by | 96 runs after the change without a timeout. |

### C-050 The comparison of two memory sweeps accepted a scan that was cut short

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit PF5c, while adding the sweep of many sessions to the memory tool. |
| Where | `migration/tools/perf-compare/memory/compare.mjs` |
| Symptom | A sweep that stopped early compared as equal to a complete one when the sessions it had read matched. |
| Cause | The comparison walked the shorter list. |
| Fix | In the commit that adds the sweep. A test covers a scan that is cut short and a listing in another order. |
| Held by | `migration/tools/perf-compare/memory/fixture.test.mjs`. |

### C-051 The recorder of the file cases took a missing field for a difference

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit K46b, comparing the legacy cache cases. |
| Where | `migration/session-cases/k46/record.mjs` |
| Symptom | A comparison failed on `preview` although both sides had no preview. |
| Cause | The value in memory had `preview: undefined`, and the recording, read back from JSON, had no such key. The comparison was by keys. |
| Fix | `a76ebfa6`. The recorder also waits up to 20 minutes for other comparisons, where it gave up after 60 s. |
| Held by | The thirteen cases of the directory, which match on the original. |

### C-052 The memory sweep asked for the newest history page a second time

| Field | Record |
| --- | --- |
| Found | 2026-12-11. Unit PF5e: the original stopped a sweep at session 711 with `resync_required`. |
| Where | `migration/tools/perf-compare/memory/run.mjs` |
| Symptom | A sweep of many sessions failed on the original, at a session whose revision advanced right after the attachment. |
| Cause | The driver threw away the history page of the attach snapshot and requested it again without a cursor, at the revision of the attachment. Both daemons reject that when the revision has moved. |
| Fix | In the commit that adds the mixed sweep: the driver uses the page of the snapshot and follows its older cursors. |
| Held by | A test of the attach history in `migration/tools/perf-compare/memory/fixture.test.mjs`. |

### C-053 The stress run counted a reopened session's revisions as going back

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The coordinating session, reading the result of the prototype's stress run: 320 backward revisions in 10 rounds, with one thread exactly as with eight. |
| Where | `migration/tools/perf-compare/stress.mjs` |
| Symptom | Every child session was reported with a revision that went back, so the tool's result said nothing about the daemon. |
| Cause | The check ran over all frames of a session as one sequence. A revision that was never stored is gone when a session is closed and reopened, in both daemons, so the first frames after a reopening carry lower revisions than the last before the close. The tool also had no run of the original to compare with. |
| Fix | `8b2cdc42` (unit PF3s). The check starts at each attach snapshot and requires every frame of that attachment to advance the revision by one, and the original runs the same script as the reference. |
| Held by | `migration/tools/perf-compare/stress.test.mjs`: a revision that goes back inside one attachment is reported, a reopening at a lower revision is not. |

### C-054 The later passes of the store check ran without the user's extension files

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The first full run of the later passes: the original rejected 2,617 of 3,170 attachments as `unavailable` within milliseconds, on its own store and on the Rust daemon's alike. `--rejection-sample`, added for this, gave the message: `ENOENT ... realpath` of an extension file of the user. |
| Where | `migration/tools/store-copy/container.mjs` |
| Symptom | The two passes of the original over an already opened store read 553 sessions each, so they did not show whether the original reads a store that the Rust daemon wrote. The Rust daemon read the same sessions, because it loads no user extension (I-002), which looked like a difference between the daemons. |
| Cause | The lists of the working directories and extension files that exist on the user's machine are in the volume of the unpacked copy. A later pass takes the store of an earlier pass as its base, and that volume did not have the lists: the pass created every working directory and no stand-in for an extension file. |
| Fix | In the commit of this entry: a pass that keeps its store copies the two lists beside it. |
| Held by | Nothing automatic: the synthetic store names no extension file. The report of a run says for each pass how many working directories were created and how many extension files replaced, and the later passes must say the same as the first. |

### C-055 Recorders refused to run under the verification script

| Field | Record |
| --- | --- |
| Found | 2026-12-12. The first verification after the recorded flows of `migration/session-cases` were added to its stage `extra`: `k37` failed with `The shared comparison runtime is still in use`. |
| Where | `migration/session-cases/k37`, `k40`, `k42`, `k45`, `k46` (`record.mjs`) |
| Symptom | Each of the five waits until no other comparison runs, and its list of comparisons names `migration/tools/verify/run.sh`. Started by that script, two failed after 45 and 90 s and two would have waited 20 minutes each. Until then the coordinating session had run them from its own scripts, after the verification. |
| Cause | The check left out the recorder's own process and nothing else. |
| Fix | In the commit before the one of this entry: `migration/session-cases/own-processes.mjs` gives the recorder's process and the processes that started it, and the five leave those out. |
| Held by | The stage `extra` of `migration/tools/verify/run.sh`, which runs all five on both daemons. |

The recorder of the host `k15` got the same check without the helper on 2026-12-13 (`381e1f2d`) and waited 20 minutes for each of its cases under the verification. Corrected the same day; a recorder that waits for the slot imports `ownProcesses`.

### C-056 The performance runner waited for the verification that had started it

| Field | Record |
| --- | --- |
| Found | 2026-12-12, in the whole verification before the second sync with main: `perf-compare exit 1`, and the report says `The machine did not become quiet within 20 minutes` at a load of 1.3. |
| Where | `migration/tools/perf-compare/run.mjs` (`slotHeld`) |
| Symptom | The stage `perf` of the verification recorded no daemon measurement. The runner waits while another comparison holds the shared slot, its list of comparisons names `migration/tools/verify/run.sh`, and that script is its own parent. Since the slot check was added (2026-12-11) the stage could not run inside the verification; the performance numbers of that time were taken by runs of their own. The verification still ended with exit code 0, because it printed each stage's exit code and did not add them up. |
| Cause | The same as C-055: the check left out the runner's own process and nothing else. |
| Fix | In the commit of this entry and the next: the runner leaves out its own process and the processes that started it (`migration/session-cases/own-processes.mjs`). The first fix was not enough when the verification runs under `caffeinate -i`, as long runs do: on macOS `caffeinate` replaces itself by the script and leaves a child that still shows the script's command line, and that child is no ancestor. The helper now counts a `caffeinate` kept by an ancestor as its own, for the runner and for the five recorders of C-055. `migration/tools/verify/run.sh` now remembers every check that fails, names them in its last line and ends with exit code 1. |
| Held by | The stage `perf` of the verification, whose failure now fails the run. |

### C-057 The package check formatted a file that had moved

| Field | Record |
| --- | --- |
| Found | 2026-12-12, in the same verification: `check exit 1` in the stage `package`, with `packaging/tls/src/main.rs does not exist`. |
| Where | `packaging/check.sh` |
| Symptom | `packaging/check.sh local` failed at its format check. Building, linking, packing and the offline install passed. |
| Cause | The commit that moved the TLS probe into `crates/felan-tls/examples/tls-probe.rs` (`21b3835d`, 2026-12-12) left the check pointing at the old place, and no gate between then and this one ran the stage `package`. |
| Fix | In the commit of this entry: the check formats the example where it is. |
| Held by | The stage `package`, whose failure now fails the run. |

### C-058 Launchers handed their whole environment to the daemon they started

| Field | Record |
| --- | --- |
| Found | 2026-12-12, by the unit S13, which listed where each launcher of a daemon or a client takes its environment from, before the references were recorded again from the merged original. |
| Where | `migration/tools/cli-compare/daemon-wrapper.mjs`, `migration/tools/acp-compare/daemon-host.mjs`, `migration/tools/tui-compare/rust-daemon/host.mjs`, `migration/session-cases/store-reopen/run.mjs`, `migration/cli-cases/restart/redirect.mjs`; and `migration/tools/session-compare/isolation.mjs` for a scenario without a tools map, which kept the caller's `PATH` |
| Symptom | None was observed. A daemon under comparison could see every variable of the shell that ran the tool, and a scenario without stub tools could find the programs installed on the machine. With the merged original that became dangerous: its packaged host installs add-ons when the daemon starts, and its Claude Code and Antigravity extensions run `claude` and `agy` from `PATH`, which this machine's user has, signed in. |
| Cause | The launchers were written when a daemon read a handful of variables and started no program by name. |
| Fix | In `455440da`: `migration/tools/offline-environment.mjs`. Every launcher sets `FELAN_DEPENDENCY_INSTALLS=deny`, puts stand-ins for `claude` and `agy` before the system path and after a scenario's own executables, and passes the fixture's variables and the ones its loader or tap needs. |
| Held by | The tests of the tools, which start each kind of launcher with fakes of both programs that write a marker file and with a fake installer endpoint, and require that neither ran. |

### C-059 The offline launchers dropped the isolation of a restarted daemon

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the whole verification after the second sync: `restart-cli-ts-daemon` and `restart-tui-ts-daemon` failed with `Daemon child exited before authenticated readiness (exit 1)`. Introduced by the unit S13 (`455440da`), 2026-12-12. |
| Where | `migration/cli-cases/restart/redirect.mjs`, `migration/cli-cases/restart/fixture.mjs` |
| Symptom | A restart of the original's daemon from the Rust client, in the comparison only: the replacement daemon exited with 1 before it was ready. The same cases on the Rust daemon passed. |
| Cause | S13 replaced "pass the whole environment" by a list of variables, and the list for the daemon that a restart starts lacked `NODE_OPTIONS`, which carries the fixture's preload. Without it the replacement checked the real account directory, was refused, and ended. |
| Fix | In the commit before the one of this entry: the variable is in the list, and the original client's socket hook stays out of the Rust client's environment. |
| Held by | The restart runs of the verification's stage `extra`, three times in a row. |

### C-060 The launch scenario waited for what main moved behind a login

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the same verification: `v12c-launch-history` timed out on the side of the original's client with the original's daemon. |
| Where | `migration/tools/tui-compare/scenarios/logs` |
| Symptom | The scenario waited for the notice of a deferred launch draft. Since `dab45794` the original opens the login first at a start without a provider and shows the draft after it. |
| Cause | A scenario written for the start of the build before the merge. |
| Fix | The scenario cancels the login, then checks that the launch message stays in the editor, can be recalled from the history, starts no model request, and that the client's log holds `connection.ready` only. The reference of the client log is recorded again. |
| Held by | The two log runs of the stage `extra`. |

### C-061 The llama.cpp fixture fixed the order of two probes that both builds send at once

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the Linux check of the same verification: no capture of the Rust daemon for `k16/llama-management-refused`, with `Could not reach llama.cpp server ...: client error (SendRequest)` in the dialog. Three of five passes in the container. |
| Where | `migration/tools/session-compare/llama-fixture.mjs` |
| Symptom | The fixture's router tore down the response to a request for the properties of the sleeping model when it arrived before the one for the loaded model. The daemon reported an unreachable server. |
| Cause | Pi 1.10.0 asks for both at once (`Promise.all`), and so does the port (`try_join_all`). The fixture answered from a queue in one order. On macOS and for the original in the container the order happened to be the expected one. |
| Fix | The fixture accepts either order for adjacent probes of different models, still checks every request and the order between groups, and records each group in script order, so no reference changed. |
| Held by | The Linux check of the hosts `k16` and `k12`, five passes on each daemon. |

### C-062 Two recordings of the host k8 held an order that depends on a margin of milliseconds

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the Linux check after K54 and K55: both daemons differed from the macOS recordings of `cbm-absent` and `markitdown-two-reads` at the same frame, and agreed with each other. The two cases were written on 2026-12-12 and 13. |
| Where | `migration/session-cases/scenarios-k8/cbm-absent.json`, `markitdown-two-reads.json` and their references |
| Symptom | The recording had `tool.updated` (running) at revision 16, the container gave `message.completed` there. |
| Cause | Each 25 ms flush publishes completed messages before pending tool updates, and a tool result that arrives before the first flush replaces the running update. The stub tools answered at once, so the order depended on the speed of the machine. |
| Fix | The stub tools wait 100 ms before they answer, and the replies of the turn boundaries wait 100 ms, as `migration/AGENTS.md` asks. Recorded again from the original. |
| Held by | The session comparison of the host `k8` on macOS, and the Linux check of that host. |

### C-063 The store check counted two declared differences and a generated identifier as differences

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the first run of the store check with both builds after the second sync: 4,538 of 38,916 views differed, 3,068 of them in one field of one tool. |
| Where | `migration/tools/store-copy/canonical.mjs`, `compare.mjs` |
| Symptom | Three texts that cannot be equal were compared as they are: the place of the codemode documentation in the tool's description (I-030; the session comparison holds `<codemode-docs>` there), the source of the llama.cpp command (ADR-037, declared as `llama-command-source`), and the run that a notice of the memory worker names, which each daemon generates. They hid every other difference of 2,309 views. |
| Cause | The tool had no rule for a declared difference. The codemode pointer was not seen before because the earlier runs compared against a pass of the original from before the merge. |
| Fix | `fff33c29`: a text that one of three rules brings to the same form on both sides is equal, and the report counts the views that differ only there. `--current-tool` applies a rule to the kept records of a finished run, `--show` prints one difference of each kind, and `--at` a whole value. |
| Held by | The test `an explained difference is not one, and nothing else in those texts is excused`. |

### C-064 The performance fixture charged a daemon for the first start of a new file

| Field | Record |
| --- | --- |
| Found | 2026-12-13, by the unit PF8, after the whole verification reported that creating a session on the packaged host had gone from 39 to 179 ms in the Rust daemon and from 93 to 259 ms in the original. |
| Where | `migration/tools/perf-compare/isolation.mjs` |
| Symptom | `packaged/sessions.create.wall` held about 130 ms that no daemon spends on a user's machine. |
| Cause | Since the second sync every fixture gets new stand-ins for `claude` and `agy`, and both builds start `claude --version` when a session starts. macOS examines an executable the first time it runs: the stand-in's first start took 127 ms in a trace and 3 ms after that, and its body under 0.2 ms. |
| Fix | `fc80a2f6`: the fixture runs each stand-in once before a daemon starts. With that the first session of a daemon takes 96 ms in the original and 40 ms in the Rust daemon, as before the merge, and a second one 50 and 23 to 27 ms. |
| Held by | `migration/tools/perf-compare/session-create.mjs`, which measures a first and a second session and reports a program that is started again. |

### C-065 The scoped file menu scenario waited for text that the previous menu also showed

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by two catalogs of the first host run at once on comparison slots: each passed 53 of 54 and failed `v13-at-files` at `scoped-menu`, where the original's client showed `→ comet.md` and the Rust client `→ deep/`. Each passed alone. |
| Where | `migration/tools/tui-compare/scenarios/v13.mjs` |
| Symptom | The checkpoint `scoped-menu` captured the menu of the previous step `@co`, with the draft `@field/` already typed. |
| Cause | The scenario waited for `field/deep/compass.md`, which the `@co` menu also lists, so on a busy machine the wait passed before the scoped menu was drawn. |
| Fix | In the commit of this entry: the scenario waits for the scoped menu's own entry `→ deep/`. No checkpoint, recording or rule changed. |
| Held by | `v13-at-files` in the tmux catalogs. Both catalogs of the first host then passed 54 of 54 at once. |

### C-066 The alternate screen replay test measured wheel events against a second clock

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the first `fast` run of the parallel verification: `alternate_screen_replays_every_write` failed at `crates/felan-tui-screen/tests/alternate.rs:429` with four viewport mismatches, such as 13 against 14 at step 9. It failed in about 7% of runs on a busy machine. |
| Where | `felan-tui-screen` (`tests/alternate.rs`) |
| Symptom | Wheel acceleration scrolled one line more or fewer than the recording at some steps. |
| Cause | The screen took its epoch with `Instant::now()` in `Tui::new_alternate`, and the test took its replay clock from a second `Instant::now()` after it. A preemption between the two shifted every event time and moved the acceleration across a threshold. An offset of 1,167 ns reproduced the failure. |
| Fix | `01d662ff`: `Tui::new_alternate_at` takes the epoch, and the test passes the start of its own clock. The client still calls `Tui::new_alternate`. |
| Held by | `alternate_screen_replays_every_write`. |

### C-067 A process list longer than 1 MiB stopped the recorders' waits and the session tool's cleanup

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the session comparison on comparison slots: the K15 case `codemode-nested-read` failed before its capture with `spawnSync /bin/ps ENOBUFS` while it waited for other comparisons. |
| Where | `migration/session-cases` (the recorders of `k10`, `k12`, `k14`, `k15`, `k19`, `k20`, `k37`, `k40`, `k42`, `k45` and `k46`, and `own-processes.mjs`), `migration/tools/session-compare/isolation.mjs`, `migration/tools/cli-compare/run.mjs`, `migration/tools/offline-probe.mjs` |
| Symptom | A recorder that looked for other comparisons failed. `killStrays` in the session tool catches the error, so it returned without ending stray processes. |
| Cause | `execFileSync` keeps at most 1 MiB of output unless `maxBuffer` is set. The output of `ps` with full command lines passed that once several comparisons ran at once. |
| Fix | In the commit of this entry: the 17 calls that read `ps` set `maxBuffer` to 64 MiB. |
| Held by | Nothing checks the limit. |

### C-068 The K45 recorder read a job file while the original rewrote it

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the K45 recorder on comparison slot 3: the original's case `restored-interrupted-detached-limit` failed with `SyntaxError: Unexpected end of JSON input` at `record.mjs:375` while it polled a job file. The whole recorder then passed 9 of 9, and the case alone 1 of 1. |
| Where | `migration/session-cases/k45/record.mjs` |
| Symptom | One poll of a job's `notice` threw and failed the case. |
| Cause | The original writes a job file in place (`writeJson` in `packages/ext-background-bash/src/job-store.ts:680`), so a poll can read it half written. The original's own reader treats JSON it cannot parse as absent (`readJson`, `:672`). |
| Fix | In the commit of this entry: the recorder treats a job file it cannot parse as not yet delivered, as the original does, and polls again. Other errors still fail the case. |
| Held by | Nothing reproduces the timing. |

### C-069 The client performance test's timeout was shorter than a start on a busy machine

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the first parallel full run, at a load average of up to 37: `the client perf prelaunch creates a packaged session without installers or inherited model CLIs` reached its 30 s timeout. Staging the clients and starting a daemon took 29 s at a load average of 16. |
| Where | `migration/tools/client-perf/client-perf.test.mjs` |
| Symptom | The test failed with a timeout and no other error. |
| Cause | The timeout is there to catch a hang, and it was sized for a quiet machine. |
| Fix | In the commit of this entry: 120 s. |
| Held by | The test itself. |

### C-070 The subagent steer scenario steered a child that had not started

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by a parallel full run at six comparisons at once: `k6-subagent-steer` differed at `steer-accepted`, where the original's client showed the child as `starting…` and the line `Session unavailable (running).` under `Message sent to general.` |
| Where | `migration/tools/tui-compare/scenarios/k6.mjs` |
| Symptom | The checkpoint depended on whether the child had sent its first request when the steer arrived. |
| Cause | The scenario steered as soon as the child's view opened. On a busy machine the child was still starting, and a steer that reaches a starting child takes another path. |
| Fix | In the commit of this entry: the scenario waits for `thinking…` in the child's view before it steers. It then passed 6 of 6 runs with each daemon. |
| Held by | `k6-subagent-steer` in the tmux catalogs. A steer to a starting child is not compared (row V18 of `MAP.md`). |

### C-071 The tmux fixture copied Node and the Rust client for every run, and each copy waited for the macOS executable scan

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by a parallel full run at six comparisons at once, at a load average of 12.8. In its first five minutes the first scenario of five tmux shards failed because its client did not attach within 12 s, three tests of `felan-ext-antigravity` that start stub scripts missed their limits (one took 8.019 s against 8 s), and one case of the K42 recorder on the original failed. The K42 failure was not examined on its own. A new copy of Node took 1.63 s on its first start and 0.02 s on its second, and six new copies started at once took 6.3 s. |
| Where | `migration/tools/tui-compare/fixture.mjs` |
| Symptom | Programs that started in the same minutes as the tmux runs missed their start limits, including the stubs of unrelated tests. |
| Cause | `stage()` cloned Node and the Rust client into each run's build directory. macOS scans an executable the first time it runs, a clone counts as new (1.76 s), and the scans run one after another, so every new program on the machine waited behind them. The unit PF8 found the same cost in the performance fixture (C-064). |
| Fix | In the commit of this entry: `stage()` hard-links Node and the Rust client when the build directory is on the same volume, and clones them otherwise. The first start of a hard link took 0.55 s, and six at once took 0.52 s. |
| Held by | Nothing checks it directly. The four full runs after it at six comparisons at once had none of these failures. |

### C-072 The dependency source test timed the first start of a new stub

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by a parallel full run: `setup_dependencies::tests::dependency_sources_match_original_probes` failed after 16.1 s. The RTK row was `available: false` with the reason `path: timed out or was terminated`, where the recording has `rtk 0.45.0` from `path`. |
| Where | `felan-daemon-bin` (tests in `src/setup_dependencies.rs`) |
| Symptom | One dependency row reported a stub as missing. |
| Cause | The test writes each stub just before it probes it. The probe allows 5 s for `--version` (`crates/felan-ext-rtk-optimizer/src/runtime.rs:43`), and on a busy machine the first start of a new script waited longer than that for the macOS executable scan. |
| Fix | `01d662ff`: the test runs each stub once before the probe. |
| Held by | `dependency_sources_match_original_probes`. |

### C-073 The exit key scenario compared the time tmux printed for a dead pane

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by a parallel full run: `m3-exit-keys` differed at `ctrl-d` only in `Pane is dead (status 0, Wed Dec 16 10:16:21 2026)` against `Pane is dead (status 0, Wed Dec 16 10:16:20 2026)`. |
| Where | `migration/tools/tui-compare/run.mjs` |
| Symptom | The checkpoint differed when the two clients exited on either side of a second boundary. |
| Cause | tmux's default `remain-on-exit-format` ends with the time of death, to the second. |
| Fix | In the commit of this entry: the runner sets a format with the exit status and signal and without the time. |
| Held by | `m3-exit-keys` in the tmux catalogs. |

### C-074 The Windows check copied a directory that no longer exists

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the unit that made the container checks read the original from `original/`. |
| Where | `migration/tools/windows-check/run.sh` |
| Symptom | The script selected the directory `rust` for its snapshot and ran `tools/windows-check/check.py`. Both paths are from before the Cargo workspace moved to the repository root (ADR-038), so the check could not run. |
| Cause | The script was not run after the move of 2026-12-05. No tier of the verification runs it. |
| Fix | `7a336242`: the snapshot takes the workspace at the root and the check's own path. The cross build and the run under Wine are still not verified, with the rest of Windows (unit W1). |
| Held by | nothing. The check is run by hand. |

### C-075 The Linux check and the package build ignored the caller's build directory and comparison slot

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the same unit, when its runs on slot 9 used the directories of the default slots. |
| Where | `migration/tools/linux-check/run.sh`, `packaging/build.sh` |
| Symptom | `linux-check/run.sh` built into `/tmp/felan-rust-target/l0` and compared on slots 1 and 2 whatever `CARGO_TARGET_DIR` and `FELAN_COMPARE_SLOT` said, and `packaging/build.sh` built into `/tmp/felan-rust-target/e1`. A unit that ran either beside a verification shared its directories. |
| Cause | Both scripts are older than the comparison slots of 2026-12-16 and had fixed values. |
| Fix | `7a336242`: both read `CARGO_TARGET_DIR` with their old value as the default, and the Linux check compares both daemons one after the other on the caller's slot when one is set. |
| Held by | The test of `linux-check/run.test.mjs` that runs the comparison on slot 9. |

### C-076 Three waits of the tmux and performance tools were shorter than a first start on a busy machine

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the unit that made these tools read the original from `original/`, at a load average of 8 to 12 with three other units running. |
| Where | `migration/tools/tui-compare/run.mjs`, `migration/tools/perf-compare/daemon.mjs`, `migration/tools/client-perf/fixture.mjs` |
| Symptom | The tmux comparison gave up on a daemon's readiness after 12 s, the performance fixture on the first run of its new Git stand-in after 5 s without saying why, and the client performance test on its warm daemon after 12 s. |
| Cause | macOS examines a new executable at its first start, one after the other for the whole machine (the trap in `migration/HANDOFF.md`), so a first start can take many seconds while other runs start theirs. None of the three limits measures the product. |
| Fix | `7a336242`: 60 s for the two readiness waits and for the Git warm-up, whose failure now reports the status and the error output. The test of the client performance tool passes its own limit. |
| Held by | `migration/tools/client-perf/client-perf.test.mjs`. |

### C-077 Six recorded cases let a reply start beside a pending flush

| Field | Record |
| --- | --- |
| Found | 2026-12-16, in the parallel verification runs: `k7/anthropic-messages` on a loaded slot, `k8/browser-setup-denied` and `k8/markitdown-read-setup-denied` in the Linux check, and the ACP cases `ask-user-decline`, `task-create` and `permission-allow` at load averages of 11 to 31 (the rows S18 and S19 of `MAP.md`). |
| Where | `migration/session-cases/scenarios-k7/anthropic-messages.json`, `scenarios-k8/browser-setup-denied.json`, `scenarios-k8/markitdown-read-setup-denied.json`, `migration/acp-cases/scenarios/catalog.mjs` |
| Symptom | On the original's daemon `tool.updated` came before `message.completed`, or the tool call's update with its title came where the reference has the completed result, in some runs under load. |
| Cause | The first scripted reply of each case could start within the 25 ms in which the daemon flushes the pending projection of the message before it, so which frame went out first depended on a margin of milliseconds. It is the order of C-062. |
| Fix | `0b66f3eb`: `startDelay: 100` on each reply that decides the order. The three session references were recorded again and the three ACP references did not change. |
| Held by | Runs under a load average above 8: each session case 9 of 9 on each daemon, `ask-user-decline` and `permission-allow` 9 of 9 with the original's client and 8 of 8 in each other pairing. Not held: `task-create` failed once in 9 on the original, because the editor's scripted permission answer can cross the same margin and the ACP driver has no delay for it (S19). |

### C-078 A test held the fixture root of the first host as a constant

| Field | Record |
| --- | --- |
| Found | 2026-12-16, after every reference was recorded again under comparison slots: `felan-engine::oracle reference_system_prompt` failed, and nothing in the engine had changed. |
| Where | `crates/felan-engine/tests/oracle.rs` |
| Symptom | The system prompt that the test builds had `/private/tmp/felan-session-compare-m1/work` as its working directory, and the recorded case `migration/session-cases/reference/s01` now names the root of the slot it was recorded under. |
| Cause | The comparison slots of 2026-12-16 give a recording its own fixture root, of the same length. The comparison reads the root from the case's `fixture.json`. This test did not. |
| Fix | `185e39ab`: the test reads the root from `fixture.json` of the case. |
| Held by | The test itself, against a case recorded under any slot. |

### C-079 The package store of the original kept a package of the commit before

| Field | Record |
| --- | --- |
| Found | 2026-12-16, after `migration/ORIGINAL` moved to `4706dedd`: the test `clipboard helper resolves the installed original` of the tmux comparison failed with `2 !== 1`. |
| Where | `migration/tools/original/setup.mjs`, `migration/tools/tui-compare/scenarios/v12a.mjs` |
| Symptom | `original/node_modules/.pnpm` held two copies of Pi's coding agent, one for each version of a peer package, and the helper that records clipboard cases looked for the package with a pattern and required exactly one. |
| Cause | The setup checked out the new commit and installed over the packages of the old one. The installer adds what is missing and does not remove what no manifest names any more. |
| Fix | In the commit after `185e39ab`: the setup removes the ignored files of the checkout when it moves to another commit, and the helper takes the copy that the original's client loads (`apps/felan/node_modules`). |
| Held by | The test of the tmux comparison named above. |

### C-080 The recordings of the Claude Code crate were older than the original they are compared with

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the unit that made the crates reach the original through `original/`: two recorders of the crate disagreed with their own recordings, and one imported a file that main had removed. |
| Where | `crates/felan-ext-claude-code/tests` |
| Symptom | `command-cases.json` held the description `Inspect or install the Claude Code model provider` of an older original, `provider-cases.json` another list of models, and `prompts.mjs` could not run. The tests passed, because they replay the recordings and not the original. |
| Cause | The second sync recorded the session references again and not the recordings inside this crate. Nothing runs a crate's recorders in check mode, so a stale recording is not noticed. |
| Fix | `b7f5f5bb`: every recording that a test replays is recorded again, and what no test used is deleted. |
| Held by | `crates/felan-ext-claude-code/tests/record-all.mjs` without `--write`, which fails on a difference. Not held for other crates: see the unit S21. |

### C-081 Seven cases and scenarios failed under load for seven reasons of timing

| Field | Record |
| --- | --- |
| Found | 2026-12-16, in the gate of the removal of the TypeScript workspace (three tmux scenarios at a load average of 7 to 14), in the recording of every reference (two session cases and a memory case), and in the runs of the unit S18 (the ACP case `task-create`). Each passed alone. |
| Where | `migration/tools/tui-compare/scenarios/k4.mjs`, `v13.mjs`, `m3.mjs`; the session scenarios `k4/progressive-context` and `k9/remote-prompt`; `migration/session-cases/k42`; `migration/acp-cases/scenarios/catalog.mjs` and `migration/tools/acp-compare/driver.mjs` |
| Symptom | `k4-prompt-history`: `3:08:12 PM` on one client and `3:08:11 PM` on the other. `v13-at-files`: an empty line where the menu's rule is. `m3-rtk-show`: both clients waited for `rtk=available` and neither showed it. The session cases: two frames in the other order. The memory case: one `Memory: processing · 5 pending` notification more or fewer. `task-create`: a `tool_call` where the reference has the task count. |
| Cause | A clock value on the screen; a screen taken before the menu was drawn; a first start of a new executable that macOS examines, which passed the probe's five seconds and was remembered as missing; a scripted reply or a scripted answer of the editor that could start within the 25 ms in which the daemon flushes a pending projection (the order of C-062 and C-077); and in the memory case two status refreshes of the original that overlap, which no script decides. |
| Fix | `daaf4bdc`: fixed dates, a wait for the finished menu, stand-ins that run once before they are probed, a delay or a gate on each reply that decided an order, a delay for a scripted answer of the editor in the ACP driver, and one named rule for the memory notification. |
| Held by | Runs at a load average of 8 to 19: 220 of 220 matched (each tmux scenario 10 of 10 in four pairings, each session case and the memory case 10 of 10 on each daemon, `task-create` 10 of 10 in four pairings). Four tests of the tools hold the fixed dates, the delay of the editor's answer and the narrowness of the memory rule. |

### C-082 A fixture imported a package by a path that held the version of the commit before

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the full verification after a clean install of the original: every case of the session host `k9` and `remote-proxy` of `k18` failed before it started, also in the Linux check. |
| Where | `migration/tools/session-compare/platform-fixture.mjs`, `crates/felan-remote/tests/generate.mjs`, `generate-gaps.mjs` |
| Symptom | `Cannot find module .../original/node_modules/.pnpm/ws@8.21.1/node_modules/ws/wrapper.mjs`. |
| Cause | The fixture of the remote platform needs a WebSocket server and took the package by its path in the package store, with the version in it. Main moved to another version. While the store still held the old copy (C-079) the import worked and nobody saw that it was the wrong one. |
| Fix | `46c6c5a0`: `migration/tools/original/packages.mjs` finds the package through the package of the original that depends on it. |
| Held by | The session hosts `k9` and `k18` on both daemons and in the Linux check. |

### C-083 The link check of the packaging did not know the frameworks of the voice helper

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the job `package` of the full verification: `Unexpected dynamic library: .../ApplicationServices.framework/...`. |
| Where | `packaging/links.sh` |
| Symptom | The package build failed its link check as soon as the `felan` executable linked the voice crates. |
| Cause | The check allows a list of system libraries, and the helper inside the executable uses six more: CoreAudio, AudioToolbox, CoreGraphics, ApplicationServices, Foundation and the Objective-C runtime. All are parts of macOS (ADR-051). |
| Fix | `46c6c5a0`: the six are in the list. Anything else still fails the check. |
| Held by | The job `package`. |

### C-084 A stand-in tool was probed at its first start, which a busy machine does not finish in five seconds

| Field | Record |
| --- | --- |
| Found | 2026-12-16, in the second full verification: the tmux scenario `k8-rtk-ansi` showed `Warning: RTK optimizer: rtk is unavailable` on the original's side, once. The scenario `m3-rtk-show` had shown the same cause (C-081). |
| Where | `migration/tools/session-compare/fixture-tools.mjs`, which every comparison uses to write its stand-in tools |
| Symptom | One side of a comparison remembered a tool as missing that the fixture provides. |
| Cause | macOS examines a new executable at its first start, one after the other for the whole machine. A daemon gives the probe of a tool five seconds and remembers a tool that did not answer. |
| Fix | `490d67a6`: a stand-in that only prints its version runs once when the fixture writes it. A stand-in with a script is not run, because it may count or record its calls. |
| Held by | `k8-rtk-ansi` and the other scenarios with a version-only stand-in, in the full verification under its own load. The session case `k8/browser-authorize` was recorded with the same warning once (one revision more at its attachment, unit S25): its scenario now expects an attachment without a presentation. |

### C-085 The stale-client runner could not make an old Rust client

| Field | Record |
| --- | --- |
| Found | 2026-12-16, by the unit V19A: the three tmux scenarios of the stale client ran on the original only. Fixed on 2026-12-17 by the unit V19B. |
| Where | `migration/tools/tui-compare/scenarios/v19.mjs` |
| Symptom | The runner wrote the previous patch version over the daemon version in a scratch copy of the optimized executable, and the copy still reported the same version, so the comparison of the Rust client could not start. |
| Cause | A version of six bytes is not kept as one text in optimized code. The check through the installed-build probe showed it. |
| Fix | In the commit of this entry: the runner changes a packaged provider identity (`felan-daemon-bin/platform/v1`) at the same length, which changes the provider digest that the decision compares and leaves a client and a daemon that run. No second build is needed. The runner also takes any comparison slot now, so the verification can schedule it. |
| Held by | `migration/tools/tui-compare/v19.test.mjs`, and the job `extra-stale-client` of the verification: four scenarios, each twice on the original and once on the Rust client. |

### C-086 The subagent steer scenario took its last screen of the child before the child was complete

| Field | Record |
| --- | --- |
| Found | 2026-12-17, by the unit V18: one of 30 runs of the `k6` scenarios differed at `steered-result`. |
| Where | `migration/tools/tui-compare/scenarios/k6.mjs` |
| Symptom | One client showed the child as running in the header and the other as completed, with the same text below. |
| Cause | The scenario waited for the child's last text and for the steering message. The original can draw that text before the child's completed state arrives. |
| Fix | In the commit of this entry: the scenario also waits for the header `Viewing general · ... · completed ·`. |
| Held by | The scenario itself: 6 of 6 by the unit and 4 of 4 by the coordinating session, on both daemons. |

### C-087 The daemon wrapper of the command-line comparison died where the daemon should report

| Field | Record |
| --- | --- |
| Found | 2026-12-16, when the original's client was run against the Rust daemon by hand: `daemon-foreground-invalid-host` printed a stack where the original prints `Felan daemon could not start. Inspect its private runtime diagnostics.` Fixed on 2026-12-17 by the unit K61. |
| Where | `migration/tools/cli-compare/daemon-wrapper.mjs` |
| Symptom | The case failed at `stderr:1:1` in that pairing only, and looked like a difference of the Rust daemon. Both daemons print the sentence when they are started directly. |
| Cause | The original's client does not pass the two digests that a native daemon takes, so the wrapper resolves the host configuration itself to add them. For an invalid host configuration the resolver threw, and the wrapper ended before it started the daemon. |
| Fix | In the commit of this entry: when the composition cannot be resolved, the wrapper starts the daemon with the arguments it was given, and the daemon reports the failure. |
| Held by | A test of the tool with a missing, a malformed and a valid host file, and the job `cli-ts-client-rust-daemon` of the verification, which runs the pairing: 155 of 155 cases, 5 skipped. |

### C-088 The tmux comparison took the frame of the working indicator's animation for a difference

| Field | Record |
| --- | --- |
| Found | 2026-12-17, in three runs of the whole verification: `mermaid` failed at the checkpoint `streaming` with ` ⠐◉  Working` against ` ⠈◉  Working`, on either daemon and on different hosts. The scenario `v13-ask-user-overlay` was held back from the catalogs for the same reason on 2026-12-10. Fixed by the unit V23. |
| Where | `migration/tools/tui-compare/normalize.mjs`, `run.mjs` |
| Symptom | A checkpoint that is taken while a reply streams or a question waits shows the indicator, which each client animates by its own clock. Under load the two screens are taken at different frames, and the scenario fails although everything else matches. |
| Cause | The comparison had no way to say that the phase of an animation is not part of what is compared. |
| Fix | In the commit of this entry: a scenario may set `workingIndicatorFrame`, and the comparison then replaces the six frames of the indicator by its dot, in the row directly above the editor's border only. The label, the colours and every other row still compare, and the captures are kept as taken. `mermaid` and `v13-ask-user-overlay` set it, and the second is in the catalogs now. |
| Held by | A test of the comparison over all 36 pairs of frames, which also shows that another label, another colour, another row and an unknown glyph still differ. `mermaid` 10 of 10 and 5 of 5 by the unit and 6 of 6 by the coordinating session; `v13-ask-user-overlay` 3 of 3 on each daemon on the first host and once on each daemon on the two larger hosts. |

### C-089 Recordings inside the crates were older than the original, and no check noticed

| Field | Record |
| --- | --- |
| Found | 2026-12-17, by the first run of `migration/tools/recorders/run.mjs` over all 176 recorders of the crates (units S21, S21b and S21c). |
| Where | The recorded files of `felan-catalog` (discovery), `felan-daemon` (the image provider), `felan-client` (reducer, helpers, frames), `felan-tui-agents`, `felan-tui-dialogs`, `felan-tui-panels` and `felan-tui-view` |
| Symptom | None. A test that replays a recording passes as long as the port matches the recording, whatever the original does now. The catalog's discovery still had the user agents of Pi 1.8 in 28 cases and 35 requests, the image provider an earlier first model and its metadata, the client a `remote-prompt` case with another working directory, and the four terminal crates the identifiers, paths and dates of session references that were recorded again since. |
| Cause | After a sync with main the recorders of the crates were run by hand (unit S24), once, and a recorder that takes its input from another recording was not run again when that recording changed. |
| Fix | In the commit of this entry: every one of them recorded again from the original at `migration/ORIGINAL`. The Rust tests that replay them pass unchanged, so the port had followed the original and only the proof was old. |
| Held by | `node migration/tools/recorders/run.mjs`, which runs every recorder in a scratch copy and fails when a checked-in file is not what the original writes: 171 reproduce and 5 differ only in declared values of the run, in three minutes. A script under `crates/` that the manifest does not name fails a test of the tool. Run it after every sync with main. |

### C-090 The recorder of the remote exchange could label a close frame with the next phase

| Field | Record |
| --- | --- |
| Found | 2026-12-17, by the unit S21c: `felan-remote/tests/generate` did not reproduce its file in every run. |
| Where | `crates/felan-remote/tests/generate.mjs` |
| Symptom | In some runs the close frame of the old WebSocket was recorded under the phase `restart`. |
| Cause | The recorder went on to the next phase while the old socket was still closing. |
| Fix | In the commit of this entry: the recorder waits until the old socket is closed. The recording is unchanged. |
| Held by | The recorder tool, which reports this recorder as `run-values` (a signature and a path differ) and would report the phase as a difference. |

### C-091 Four recorded cases held the outcome of a race

| Field | Record |
| --- | --- |
| Found | 2026-12-13 to 2026-12-17: `k7/google-generative-ai` differed once in the gate G5 on the original's daemon, `k8/codex-startup-memory-tool` and `k8/markitdown-read-setup-denied` once each under load, and `k8/browser-authorize-always` on the Rust daemon with four session threads. Fixed by the unit S26. |
| Where | The four scenarios under `migration/session-cases` and their references |
| Symptom | `tool.updated` where the reference has `message.completed`, or a status of one root session before the last message of another. |
| Cause | In the three tool cases the original writes the tool's result and refreshes its projection 25 ms later, and the reference expects the result first. Measured on the original without load, the two frames are 0.05 to 0.13 ms apart, with 8 to 20 ms of the timer left, so a stall of that length turns the order (the kind of C-077). In the browser case the status `Memory: 2 pending` of the first root follows the idle frame of the second root by 25 ms in the original and precedes it by 0.1 ms on a daemon with two threads: the protocol gives no order between two roots. |
| Fix | In the commit of this entry: the reply that decides the order of the three tool cases is held for 500 ms. The browser scenario detaches the second root after its tool result, releases its final answer and then waits for the first root's status, so both transcripts are still compared and the two roots no longer overlap. All four references are recorded again from the original, each confirmed by a second capture. |
| Held by | The cases themselves. By the unit: each tool case 10 of 10 on the original's daemon with four busy processes and 5 of 5 on the Rust daemon, the browser case 5 of 5 with four threads, 3 of 3 with one and 3 of 3 on the original. By the coordinating session: each of the four once on the original's daemon and on the Rust daemon with one thread and with four. |

### C-092 The tmux comparison could not declare an accepted difference, so one scenario was always red

| Field | Record |
| --- | --- |
| Found | 2026-12-16, in the gate G9: `m3-login-nav` fails on the packaged host with the Rust client on its own daemon, because the original lists `Google AI Ultra plan` and the Rust build does not offer that provider (I-041). On 2026-12-17 the coordinating session took the same failure for a new one and started a unit to find its cause (V22). Fixed by the unit V24. |
| Where | `migration/tools/tui-compare/normalize.mjs`, `run.mjs`, the scenario `m3-login-nav` |
| Symptom | The tier `full` never passed, and a new failure beside the known one was easy to miss. |
| Cause | The session comparison can declare an accepted difference by name (ADR-021), the tmux comparison could not. |
| Fix | In the commit of this entry: a scenario lists `declaredDifferences` with a name, a reason and the checkpoints. `ultra-setup-provider` accepts exactly the missing row of the provider list with the scrolling and the count that follow from it, text and colours, only for the Rust client on its own daemon. It is printed when it applies, and a declaration that does not apply fails the scenario. The scenario also runs on the two smaller hosts now and has a checkpoint for the row that the missing one moves into view. |
| Held by | Tests of the comparison: the declared row is accepted, a second differing row fails, the row on both sides or on neither fails, another text in its place fails. `m3-login-nav` on all three hosts with each daemon, by the unit and by the coordinating session. |

### C-093 The whole verification failed on the load it made itself

| Field | Record |
| --- | --- |
| Found | 2026-12-17: in a run of the tier `full` six jobs of tmux and of the command-line cases failed within eight minutes, most of them on the side of the original (`Daemon did not become ready before the deadline`, waits that ran out on both clients), and each passed alone afterwards. Fixed by the unit S28. |
| Where | `migration/tools/verify/run.mjs` |
| Symptom | A run of 25 minutes had to be repeated, and failures that were only load stood beside real ones. |
| Cause | The scheduler counted comparisons against `--jobs` and let the Rust test suite run beside them without counting it. For six minutes the suite, the Linux container and six comparisons ran together: the one-minute load was 36 at its start on 18 cores. |
| Fix | In the commit of this entry: the Rust test jobs take three units of the comparison budget, so at most three comparisons start beside them, and the budget is whole again when they end, also when they fail. |
| Held by | Tests of the scheduler: the limit while a test job runs, the return to six, the release after a failure, progress with a small budget, and unchanged order of starts and of the output. The next run of the tier took 24.0 minutes where the one before took 26.0, with two jobs failing where six had, neither of them on a deadline of a start. |

### C-094 A recorded case took the order in which two sockets were read for an order of the daemon

| Field | Record |
| --- | --- |
| Found | 2026-12-17, in a run of the whole verification: `k4/execution-cancel-tree` differed once on the Rust daemon with four session threads, at `server-frames.jsonl:29:16`, and matched in the run before and in 30 runs after. Fixed by the unit PF3p. |
| Where | `migration/session-cases/scenarios-k4/execution-cancel-tree.json` and its reference |
| Symptom | A frame of the child's connection, at the child's revision 17, where the reference has a frame of the parent's connection first, at the parent's revision 24. |
| Cause | Both daemons commit the two updates in the same order, the root's before the child's (`executions.rs`, `projection.rs`; `executions.ts`, `projection.ts` in the original). The frames then go to two sockets, and the recorder writes the frames of all connections in the order in which it reads them, which no daemon decides. |
| Fix | In the commit of this entry: the scenario detaches the root before the grandchild is created, follows the child's connection to its last branch frame, disconnects it and attaches the root again, so the two connections never receive at the same time. The reference is recorded again from the original, and so are the two recordings of the terminal crates that are made from it (`felan-tui-agents`, `felan-tui-view`), which the recorder tool named. |
| Held by | The case: 20 of 20 with four threads, 5 of 5 with one and 3 of 3 on the original's daemon by the unit; once on each by the coordinating session, twice with four threads. |

### C-095 A recorded case read the memory summary while the original was replacing it

| Field | Record |
| --- | --- |
| Found | 2026-12-17, in the Linux container: `k8/memory-dream` failed on the original's daemon with `ENOENT` for `current/summary.md`, so the pair had no capture. Not seen before or after. Fixed by the unit S30. |
| Where | `migration/session-cases/scenarios-k8/memory-dream.json` |
| Symptom | The case fails on the original's side before anything is compared. |
| Cause | The original publishes a memory by moving the directory `current` away and then putting the new one in its place (`packages/ext-memory/src/local/store.ts`), and marks the run `completed` only after that (`coordinator.ts`). The scenario read the summary first and waited for the completed run second, and the comparison's driver looks for the file and then opens it: between the two moves there is no file. |
| Fix | In the commit of this entry: the scenario waits for the completed run and then reads the summary. The reference is recorded again and is equal to the old one after normalization. |
| Held by | The case: 10 of 10 on the original's daemon under load and 3 of 3 on the Rust daemon by the unit, the host `k8` in the container 41 of 41 on each daemon; once on each daemon by the coordinating session. The failure itself was not reproduced: the cause is read from the log and from the original's source. |

### C-096 The ACP case `ask-user-decline` depended on a projection flush that could fall on either side of the answer

| Field | Record |
| --- | --- |
| Found | 2026-12-17, in the same run of the verification as R-183: the client asked for the history at revision 22 where the reference has 20, and one more update of the tool call preceded its completion. Not reproduced under load; the unit PF3q reproduced it on the original itself by holding the editor's answer for 150 ms. |
| Where | `migration/acp-cases/scenarios/catalog.mjs` and the reference of the case |
| Symptom | The case differs on either daemon when the answer is slow. |
| Cause | The running tool call is published by a projection flush 25 ms after the assistant's message. The scenario declined at once, so the decline could come before or after that update. |
| Fix | In the commit of this entry: the scenario waits for the update of the running tool call before it declines. The reference is recorded again from the original, confirmed by a second capture. |
| Held by | The case, 20 of 20 under load with four threads by the unit, and the whole ACP comparison 52 of 52 on each daemon. |

## What this ledger does not cover

This ledger excludes work after `2b7b0834`, features still waiting for their first port, lint and formatting changes, and accepted differences that were not fixes for bugs in the original. `migration/INCOMPATIBILITIES.md` and `migration/MAP.md` list those differences and the open work. It also excludes observations with no confirmed fix, such as the reported Codex prompt cache misses (`migration/MAP.md:241`) and the missing `providerThinkingLevel` in a draft child-close case (`47156f23`). T-008 records a copied original bug whose disposition is known, even though neither implementation fixed it in this range.

The evidence is commit messages, port documents, selected diffs and checks that the named cases exist. This ledger does not claim that every unnamed fix inside an implementation diff or every issue in a real deployment was found. The verification results in entries are historical. No benchmark, comparison, test, client or daemon was run to write this ledger.
