# Subagents

Load `felan_ext_subagents::SubagentsExtension` with `Runner::load` after binding `SESSIONS_SERVICE`. The crate exports the extension, not a second execution registry. The host admits children, enforces nesting and execution limits, delivers completions, and owns child lifetime. Reads only acknowledge a completion when the caller requests it. `list_subagents` reads every page before sorting and limiting the compact records. It never includes result bodies.

The extension registers `Agent`, `list_subagents`, `get_subagent_result`, `steer_subagent` and `cancel_subagent`. The `subagents` capability and `Agent` schema use the discovered catalog. Discovery reads `*.md` through `AgentRuntime`. Definitions override earlier entries without moving them. The lookup order is bundled definitions, the runtime user's `.agents/agents`, `agents` under the bound agent directory, then `.agents/agents` and `.felan/agents` in the workspace.

`Binding::automation.turn_classification` enables the optional shared discovery decision. Only interactive root sessions can add `subagent_routing` to the prompt. A separate classifier can select a spawn model tier if neither the definition nor the tool call specifies a model. `Binding::automation.savings` enables explore-child usage reporting. Watermarks and the parent model at admission live in session storage under `savings/explore-routing`. No tool runs a process or requires UI. This extension has no config schema, defaults, commands, shortcuts or status item.

## Verification

Run `node rust/crates/felan-ext-subagents/tests/generate.mjs` at the repository root. Use `node rust/crates/felan-ext-subagents/tests/savings.mjs` for explore savings. Add `--write` to update the fixtures from the built TypeScript package. The generator runs under disposable home and agent directories. Its runtime, model registry, classifier and execution service are fakes. The Rust suite loads the extension into a real `Runner`, replays the cases and checks serialized registrations, model prompts, service calls, results and routing decisions. The live check skips if Node or the built reference package is missing. Fixture replay does not require either.

From `rust/`, run `cargo-fmt fmt -p felan-ext-subagents`, `cargo-clippy clippy -p felan-ext-subagents --all-targets -- -D warnings` and `cargo test -p felan-ext-subagents`.

## Not ported

The npm export map, publication settings and JavaScript factory are not Cargo APIs. The original Pi integration test starts a full agent session. This crate tests the print-mode hook and absence of custom messages through the runner instead. The binary and real execution provider are integration work outside this crate. The shared turn classifier owns evidence redaction, request deduplication and cancellation. The tests exercise the extension's part of that contract, without implementing the host classifier.

## Differences

- `SessionsService` returns a typed `SessionError`. There is no JavaScript throw of an arbitrary value to translate to `internal_error`. Both implementations preserve the message and translate the service's known error codes. The Rust service takes `acknowledge: false` on post-steer and post-cancel reads, equivalent to omitting the option in TypeScript.
- Tier selection uses scoped models if present, otherwise the authenticated registry. If a Rust inventory read fails, an explicit tier selector returns the diagnostic through `unsupported_model`. A classifier-selected tier falls back to the parent. The Rust suite tests authenticated lookup and ranking but does not supply a scoped session adapter.
- If an agent file supplies a `max_turns` or `timeout_seconds` default larger than the service input type can represent, `Agent` returns `invalid_request` before admission. Values that fit still go through provider admission, including values above the provider's limit.
- Discovery rejects paths other than a single filename in a nonrecursive runtime listing. A faulty runtime cannot substitute an absolute path or a parent directory for a definition filename. A conforming runtime returns names in both implementations.
- Every Rust binding has a runtime and session storage handle. A missing savings reporter disables tracking. Dropping a pending Rust spawn future cancels that admission and releases its queue position. Dropping a JavaScript promise does not cancel it.
- List sorting uses ICU default collation for `createdAt`, as in the other Rust extensions. The reference host uses English collation. Normal ISO timestamps sort identically.

## TypeScript test map

The tables map each original test under `packages/ext-subagents/test` to its Rust counterpart. The tests compare the extension at its host boundary. A string probability cannot inhabit a Rust boolean classifier answer. A missing or wrongly typed answer and a number outside the unit interval exercise the invalid-answer path.

### `catalog.test.ts`

| Original test | Rust test |
| --- | --- |
| uses bundled model and thinking settings for explore and reviewer, leaving general unset | `definitions_and_registrations` |
| loads shared and Felan definitions with project, user, then bundled precedence | `definitions_and_registrations` |
| parses declarative Felan fields and ignores unsupported policy fields | `definitions_and_registrations` |
| rejects the unsupported minimal thinking value | `definitions_and_registrations` |

### `index.test.ts`

| Original test | Rust test |
| --- | --- |
| registers exactly the canonical tools with a descriptor-derived enum | `definitions_and_registrations` |
| forwards explicit completion acknowledgement without changing the default read | `recorded_tool_calls` |
| uses definition settings before parent fallbacks | `recorded_tool_calls` |
| uses definition model and thinking over tool arguments | `recorded_tool_calls` |
| preserves Pi max thinking in the request | `recorded_tool_calls` |
| normalizes an inherited Pi minimal thinking level to low | `recorded_tool_calls` |
| normalizes validation and host failures without throwing | `recorded_tool_calls` |
| reports parent_unavailable when $tool cannot use session services | `recorded_tool_calls` |
| accepts inheritance and exact provider/model selectors | `recorded_tool_calls`, `explicit_selectors_and_authenticated_inventory` |
| resolves model tiers with current-provider preference independently of thinking | `recorded_tool_calls`, `classifies_model_families_and_tiers`, `ranks_by_reference_provider_family_role_version_and_order` |
| resolves the exceptional xhigh tier to an authenticated model | `recorded_tool_calls` |
| reports an unavailable tier before calling the host | `recorded_tool_calls` |
| uses the classifier tier when the descriptor has no model | `recorded_tool_calls` |
| keeps the descriptor model ahead of the call model without classifying | `recorded_tool_calls` |
| uses explicit model %s without calling the classifier | `recorded_tool_calls` |
| reports an unavailable explicit tier without classifying or spawning | `recorded_tool_calls` |
| falls back to the parent model if the classified tier is unavailable | `recorded_tool_calls` |
| falls back to the parent model and logs a warn when the classifier fails | `recorded_tool_calls`, `classifier_requests_fallbacks_logs_and_cancellation` |
| falls back to the parent model when the classifier returns an invalid choice | `recorded_tool_calls` |
| maps list, result, steer, and cancel requests to the host | `recorded_tool_calls` |
| renders bounded list status without result bodies or errors | `recorded_tool_calls` |
| renders normalized terminal error codes without changing the tool surface | `recorded_tool_calls` |
| keeps the canonical surface available when no agent types are configured | `definitions_and_registrations` |

### `routing.test.ts`

| Original test | Rust test |
| --- | --- |
| always lists the catalog and describes when delegation pays off | `definitions_and_registrations` |
| ignores custom turns without consuming a routing decision | `recorded_routing_hooks` |
| uses static guidance without a registry, even with a direct classifier | `recorded_routing_hooks` |
| registers no contribution without an explore agent | `recorded_routing_hooks` |
| registers discovery at init and consumes a shared namespaced decision once | `recorded_routing_hooks` |
| uses the inclusive threshold for probability %s | `recorded_routing_hooks` |
| uses bounded sanitized shared evidence without scanning context during preparation or consumption | `recorded_routing_hooks` |
| does not require a direct runtime classifier when the registry is provided | `recorded_routing_hooks` |
| adds no section when the registry reports no decision or classification fails | `recorded_routing_hooks` |
| warns without injecting when result consumption fails | `recorded_routing_hooks` |
| rejects incomplete or invalid discovery answers: %j | `recorded_routing_hooks` |
| skips preparation and consumption for %s sessions | `recorded_routing_hooks` |
| routes a forked root session, which records its source in parentSession | `recorded_routing_hooks` |
| skips small repositories before listing children or classifying | `recorded_routing_hooks` |
| prepares at the repository limit and tolerates unavailable file listing | `recorded_routing_hooks` |
| does not classify when host listing fails | `recorded_routing_hooks` |
| awaits pending shared work and does not duplicate calls for a matching turn | `shared_decision_pending_or_finished` |
| does not start fallback work for missing, mismatched, or finished turns | `shared_decision_pending_or_finished` |
| respects cancellation during %s preparation | `recorded_routing_hooks` |
| leaves shutdown cancellation to the registry and does not inject stale guidance | `shared_decision_pending_or_finished` |

### `pi-integration.test.ts`

| Original test | Rust test |
| --- | --- |
| does not inject discovery guidance in a one-shot print run | `recorded_routing_hooks` |

### `service.test.ts`

| Original test | Rust test |
| --- | --- |
| requires only the core Sessions contract | `package_and_service_contract` |
| uses provider admission without scanning session history and retains definition restrictions | `recorded_tool_calls` |

### `view.test.ts`

| Original test | Rust test |
| --- | --- |
| exports no custom view or extension-specific service contract | `package_and_service_contract` |

### `package.test.ts`

| Original test | Rust test |
| --- | --- |
| has MIT, provenance, public export, and source attribution metadata | `package_and_service_contract` |

### `explore-savings.test.ts`

| Original test | Rust test |
| --- | --- |
| reports the exact cross-model measurement once for repeated completion events | `reports_exact_cross_model_measurement_once` |
| does not claim %s executions | `skips_disqualified_executions` |
| ignores missing child models, missing usage and zero-token deltas | `skips_disqualified_executions` |
| advances failed intervals before a successful continuation | `advances_failed_and_negative_intervals_without_claiming_them` |
| advances a negative %s delta without claiming it | `advances_failed_and_negative_intervals_without_claiming_them` |
| never claims unrecorded parent models, including later continuations | `restores_parent_and_terminal_watermark_across_reload` |
| restores the original parent model for a child completed while the extension was absent | `restores_parent_and_terminal_watermark_across_reload` |
| restores terminal watermarks without replaying usage | `restores_parent_and_terminal_watermark_across_reload` |
| paginates only direct children and keeps nested sessions separate in shared storage | `paginates_only_direct_children_in_shared_storage` |
| tolerates corrupt or unsupported storage: %s | `tolerates_bad_storage_and_encodes_execution_ids` |
| isolates storage, listing and reporter failures from listeners | `isolates_storage_listing_and_reporter_failures` |
| coalesces bursts of execution events into one pending reconcile | `coalesces_execution_bursts_into_one_pending_scan` |
| subscribes only when the session has explore children | `subscribes_lazily_and_ignores_history_events` |
| drains reports before shutdown completes and unsubscribes immediately | `unsubscribes_before_draining_pending_reports_at_shutdown` |
| does nothing without pi.%s | `does_not_register_without_a_savings_reporter`. Rust always has a runtime. |
| captures the spawn context model, not the routed model or a later parent model | `captures_the_spawn_model_and_ignores_failed_or_untracked_admissions`, `recorded_tool_calls` |
| records admission before queued events can watermark a fast completion | `serializes_fast_completion_after_recording_the_admission` |
| does not record a parent for %s | `captures_the_spawn_model_and_ignores_failed_or_untracked_admissions`, `recorded_tool_calls` |
