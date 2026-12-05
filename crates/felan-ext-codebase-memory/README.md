# Codebase Memory

`CodebaseMemoryExtension::default()` registers `@felan-ai/ext-codebase-memory`. It probes the managed binary first and then `codebase-memory-mcp` on `PATH`. Only version `0.11.0` enables the tools and the prompt contribution. A failed probe leaves `/codebase-memory` available. Loading the extension never installs the binary. An explicit `/codebase-memory install` asks the optional runtime dependencies service to install it. A successful install needs a new session to register the tools.

The `codebaseMemory` config selects `curated`, `direct` or `proxy`. The default registers `codebase_memory`, `read_symbol`, `search_and_read_symbols` and `search_code`. Direct mode registers 12 named commands as tools. Proxy mode exposes the same 12 commands through one tool. Raw commands validate their arguments before accessing the runtime and reject a different project on a project-scoped query.

`autoIndexPath` defaults to the empty string, which selects the Git root or the runtime working directory. Startup indexing refuses filesystem roots, system directories and common home directories. An explicit tool request can supply another path. A zero `maxCacheBytes` selects the runtime default, 2 GiB on a host or 500 MiB otherwise. Host clients use agent storage for the cache. Other clients use session storage. The optional runtime lifetime service drains index and setup work before disposal. The `telemetry` and `log` fields accept callbacks. Without overrides, non-host diagnostics go to the runtime logger.

## Verification

From the repository root:

```sh
node crates/felan-ext-codebase-memory/tests/generate.mjs
node crates/felan-ext-codebase-memory/tests/generate.mjs --write
cargo test -p felan-ext-codebase-memory
```

The generator loads the built TypeScript extension into a recording host. It checks all four registration states, the three enabled modes and the disabled state. It records capability text, full tool definitions, config, commands, hooks, tool results, UI output, install requests and process exchanges. `tests/parity.rs` loads the Rust extension through `Runner` and replays `tests/sessions.json`. Comparisons use `felan_json::to_string`. The fake runtime checks each executable, argument list, shell command, working directory, output bound and deadline. Concurrent cache accounting can finish independently of another query, so the fixture matches outstanding shell exchanges by command. For grep it checks that the remaining deadline is between 1 and 1,500 milliseconds rather than recording scheduler timing.

`tests/catalog.mjs` runs raw validator inputs through the TypeScript validator. The Rust validator replays all 84 rows without applying defaults. The live generator check skips if Node or the built workspace dependencies are absent. The checked-in replay still runs. Unix client tests start a local shell script that plays the MCP frontend. The install fixture supplies tampered bytes instead of contacting the installer URL. Neither suite downloads or starts the real binary.

## TypeScript test map

The original tests are in `packages/ext-codebase-memory/test`. `session` below means `replays_recorded_sessions`. It checks 59 operations in 15 fresh extension registrations. `catalog` means `validates_raw_catalog`.

| TypeScript file and case | Rust test or recorded case |
| --- | --- |
| `auto-index-paths`: accepts a project path, accepts deeper home paths, normalizes trailing slashes and backslashes | `normalizes_project_paths_on_posix_and_windows` |
| Rejects filesystem roots, system directories, home directories, built-in home directories and empty paths | `rejects_roots_and_exact_system_or_user_directories` |
| Accepts empty config and absolute paths, rejects unsafe or ambiguous configured roots | `distinguishes_empty_config_from_an_unsafe_configured_root`, `normalizes_project_paths_on_posix_and_windows` |
| `cache`: uses a numeric configuration sentinel without replacing runtime defaults | `config_and_package` checks eight recorded values. `session`, `remote-ready`, checks the default cache size in telemetry. |
| Evicts least recently used caches and emits telemetry, remeasures after each eviction, hashes upstream project names, drops malformed manifest entries | `evicts_oldest_cache_using_fresh_upstream_sizes_and_hashed_paths` |
| Evicts a single project when it exceeds the cap | `evicts_the_only_project_if_it_exceeds_the_cap` |
| `client`: reports pending calls until they settle on success or error | `cancels_pending_request_and_ignores_its_late_reply`, `reports_rpc_and_tool_errors_and_reopens_after_exit`, `session` case `drain` |
| Uses session-visible cache storage for one-shot cloud calls | `uses_session_cache_and_quotes_one_shot_arguments`, `session` case `remote-ready` |
| Reuses and closes a frontend, shares a frontend within one root | `negotiates_stdio_and_shares_only_the_same_root` |
| Waits for a closing frontend before reacquiring the root, closes a frontend that finishes starting during shutdown | `reacquisition_waits_for_shutdown_of_pending_startup` |
| `services`: deduplicates calls sharing one frontend, isolates requests in different root sessions | `deduplicates_only_the_same_frontend_and_root` |
| `recovery`: recognizes the bounded fatal signatures, rejects paths outside the cache log directory | `accepts_only_bounded_fatal_worker_logs` |
| Uses unique active and immutable completion records | `recovery_files_use_the_reference_names` |
| Expires active records and preserves successful completions | `completion_removes_active_record_and_expires`, `recovery_closes_frontend_before_stopping_and_reports_completion` |
| `runtime`: retains active indexing through the lifetime service and releases before shutdown | `session`, `drain`, with a gated index and multiple disposal calls |
| `raw-catalog`: exposes the exact allowlist with closed schemas, describes all required and optional fields | `session`, `direct` and `proxy`, compares every schema and the proxy description with the recording |
| Accepts minimal arguments unchanged, requires command-specific fields, rejects unknown fields and non-object input | `catalog`, each raw command, invalid required values and non-object inputs |
| Allows optional project strings on scoped commands, accepts only the indexing path, validates field constraints | `catalog`, scoped and global commands, indexing options, enums, numeric bounds, arrays and item limits |
| Names every accepted field on rejection, handles empty required lists, bounds unknown command diagnostics and does not leak argument values | `catalog` compares the complete error strings |
| `raw-dispatch`: injects active project and preserves arguments and transport limits, rejects another project | `session`, `direct` and `proxy` |
| Allows global lists under rejected roots, retains path rejection and explicit indexing with cache bookkeeping | `session`, `dispatch` and `refused`, plus the cache storage test |
| Rejects unsafe and invalid inputs before runtime I/O, does not start I/O on cancellation | `session`, `dispatch`, including all eight invalid inputs and the pre-cancelled call |
| `package`: publishes its intended identity and both upstream notices | `config_and_package` checks the extension name, releases and source commits in `NOTICE`. Cargo does not publish an npm manifest. |
| Exposes a renderer-free root, keeps clients and project/symbol services internal | `config_and_package` imports the public root. `client` and `services` are private Rust modules. |
| `real-binary.e2e`: indexes, reads, explicitly refreshes and gates a missing binary | The `curated`, `missing` and `refused` session cases use recorded responses. `closes_frontend_before_recovering_and_retries_index` exercises recovery with a fake frontend. See below for the part that requires the real indexer. |

Additional Rust tests cover compact graph rows, grouped symbols, missing versus explicit fields, snippet truncation, grep command parsing and focused versus truncated results. The session replay exercises all four curated tools and both grep-capable shell tool names. It includes a shell argument containing a single quote.

## Not ported

- No live `CBM_E2E_BINARY` test. Nested Git ignore rules, index freshness after editing real files and the real daemon marker belong to the external binary. The fake verifies what the extension sends and how it interprets replies, not the indexer's internals.
- There is no npm packaging or JS export-object identity test for a Rust crate. There is no Rust value corresponding to a JavaScript `undefined` argument; null covers the non-object validator branch.

## Differences from TypeScript

- Grep observes a single 1,500 ms deadline, including time spent waiting for an existing index. The typed tool-result hook has no top-level `truncated` field. The port recognizes `details.truncated` and truncated output text, as does the reference.
- Recovery ignores coordination records over 64 KiB. It stops a recovery command at its deadline rather than after the next stream read.
- Native errors are strings and Rust strings cannot contain a lone UTF-16 surrogate. Generated schemas, prompts and successful outputs use the Felan JSON writer. No test case rewrites a returned message or a schema to make the comparison pass.
- The client ignores late or duplicate replies for retired MCP request IDs. Cancelling one caller does not discard the shared frontend when its reply arrives. The internal call result contains the parsed payload rather than the payload and drained stderr. No registered tool exposes that stderr in TypeScript.
- Installer cleanup also runs if preparing the staging directories fails. Neither the command nor the fixture treats a failed install as success.
- The default logger writes non-host diagnostics through `AgentRuntime::logger` rather than the Node console. An injected log or telemetry callback receives the package events directly.
